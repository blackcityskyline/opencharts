//! User accounts (docs/design/ACCOUNTS.md, ROADMAP 69.1).
//!
//! One owner today, the schema ready for many: `users` holds exactly the row
//! made from `OCD_OWNER` at startup, and every owned row carries that user's
//! id. The assignment runs here rather than in the 0040 migration, because a
//! static migration cannot know the configured name; it is idempotent, so a
//! row written without a `user_id` before the scoping of 69.3 lands on the
//! owner at the next start instead of staying unowned.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, SaltString},
    Argon2, PasswordVerifier,
};
use sqlx::SqlitePool;

/// Tables whose rows belong to a user. A new table that is not listed here or
/// in [`SYSTEM_TABLES`] fails the schema test in `tests/users.rs`.
pub const OWNED_TABLES: &[&str] = &[
    "sessions",
    "kv",
    "settings",
    "alert_events",
    "alert_fired",
    "push_subscriptions",
    "paper_broker",
    "secrets",
    "accounts",
    "trading_state",
    "trading_kill_switches",
    "unlock_tokens",
    "audit",
    "api_tokens",
    "links",
    "trades",
    "trade_fills",
    "tags",
    "trade_tags",
    "notes",
    "attachments",
    "capture_requests",
    "trade_captures",
    "import_presets",
    "import_rows",
    "trade_manager",
    "sources",
    "lab_journal",
    "lab_equity",
    "named_metrics",
    "saved_queries",
    "agent_modes",
    "order_drafts",
    "agent_acceptances",
    "trading_pins",
    "proxies",
    "cost_profiles",
    "cost_rules",
    "scripts",
    "script_versions",
    "script_apply_requests",
    "script_alert_fired",
    "replay_sessions",
];

/// Tables that hold the feed's data, the server's own markers, or rows owned
/// through an account rather than a user: candles and their archive, the
/// economic calendar, venue spreads, and a reconciliation row, whose
/// `account_id` is an owned `accounts` row and whose every route authorises
/// through it.
pub const SYSTEM_TABLES: &[&str] = &[
    "candles",
    "archive_candles",
    "archive_ranges",
    "archive_counts",
    "meta",
    "calendar_events",
    "calendar_months",
    "spread_m1",
    "reconciliations",
    "broker_events",
    "broker_unknown_orders",
    "replay_session_trades",
];

/// The owner row for `name`, created on first start, with every pre-account
/// row assigned to him. The password hash stays empty until 69.2 binds login
/// to the user; nothing reads it before then.
///
/// Renaming the owner in `OCD_OWNER` must not mint a second user and strand
/// the rows on the old id: while the table holds exactly one row it *is* the
/// owner, under whatever name he now goes by.
pub async fn ensure_owner(pool: &SqlitePool, name: &str) -> Result<i64, sqlx::Error> {
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM users ORDER BY id")
        .fetch_all(pool)
        .await?;
    let id = match rows.iter().find(|(_, row_name)| row_name == name) {
        Some((id, _)) => *id,
        None if rows.len() == 1 => {
            let (id, _) = rows[0];
            sqlx::query("UPDATE users SET name = ? WHERE id = ?")
                .bind(name)
                .bind(id)
                .execute(pool)
                .await?;
            id
        }
        None => {
            let (id,): (i64,) = sqlx::query_as(
                "INSERT INTO users (name, password_hash, created_at, disabled) \
                 VALUES (?, '', ?, 0) RETURNING id",
            )
            .bind(name)
            .bind(crate::now_seconds())
            .fetch_one(pool)
            .await?;
            id
        }
    };
    for table in OWNED_TABLES {
        sqlx::query(&format!(
            "UPDATE {table} SET user_id = ? WHERE user_id IS NULL"
        ))
        .bind(id)
        .execute(pool)
        .await?;
    }
    rebuild_kv_if_needed(pool).await?;
    rebuild_named_if_needed(pool).await?;
    migrate_pin(pool).await?;
    migrate_kill_switch(pool).await?;
    Ok(id)
}

/// 70.24 (3): the raised box-wide switch on `trading_state` id 1 moves to
/// every existing user once, and the legacy column is cleared so a later
/// unlock is not resurrected. Idempotent: an empty legacy flag is a no-op.
async fn migrate_kill_switch(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let raised: Option<i64> =
        sqlx::query_scalar("SELECT kill_switch FROM trading_state WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    if raised.unwrap_or(0) == 0 {
        return Ok(());
    }
    let now = crate::now_seconds();
    sqlx::query(
        "INSERT INTO trading_kill_switches (user_id, kill_switch, updated_at) \
         SELECT id, 1, ? FROM users WHERE true \
         ON CONFLICT(user_id) DO UPDATE SET kill_switch = 1, updated_at = excluded.updated_at",
    )
    .bind(now)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE trading_state SET kill_switch = 0, updated_at = ? WHERE id = 1")
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// 69.11: the PIN was one row of `trading_state`; move it to the owner's
/// user row and empty the singleton. `INSERT OR IGNORE` keeps a PIN already
/// set per user — the old column is a leftover, never a second source.
async fn migrate_pin(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let copied = sqlx::query(
        "INSERT OR IGNORE INTO trading_pins (user_id, pin_hash, updated_at) \
         SELECT user_id, pin_hash, updated_at FROM trading_state \
         WHERE id = 1 AND pin_hash <> '' AND user_id IS NOT NULL",
    )
    .execute(pool)
    .await?;
    // Only the copy may clear the old column: if the row was skipped (no owner
    // id yet, or the owner already set a PIN) the hash stays where it is.
    if copied.rows_affected() > 0 {
        sqlx::query("UPDATE trading_state SET pin_hash = '' WHERE id = 1")
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Tables whose whole-row key is the *name* (`named_metrics`, `saved_queries`,
/// `import_presets` by shape, `tags` by name): a second user could neither
/// hold his own row under the first's name nor be refused cleanly. Rebuilt
/// once, after the backfill, with the key scoped per user — the same story as
/// `kv` above. Idempotent: a no-op once the composite key is in place.
async fn rebuild_named_if_needed(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let specs: &[(&str, &str, &str)] = &[
        (
            "named_metrics",
            "user_id INTEGER NOT NULL REFERENCES users(id), name TEXT NOT NULL, description TEXT NOT NULL, \
             metric TEXT NOT NULL, unit TEXT NOT NULL, aggregates TEXT NOT NULL, \
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, \
             PRIMARY KEY (user_id, name)",
            "user_id, name, description, metric, unit, aggregates, created_at, updated_at",
        ),
        (
            "saved_queries",
            "user_id INTEGER NOT NULL REFERENCES users(id), name TEXT NOT NULL, description TEXT NOT NULL, \
             query TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, \
             PRIMARY KEY (user_id, name)",
            "user_id, name, description, query, created_at, updated_at",
        ),
        (
            "import_presets",
            "user_id INTEGER NOT NULL REFERENCES users(id), shape TEXT NOT NULL, mapping TEXT NOT NULL, \
             updated_at INTEGER NOT NULL, PRIMARY KEY (user_id, shape)",
            "user_id, shape, mapping, updated_at",
        ),
        (
            "tags",
            "id TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id), name TEXT NOT NULL, \
             color TEXT, UNIQUE (user_id, name)",
            "id, user_id, name, color",
        ),
        (
            "alert_fired",
            "drawing_id TEXT NOT NULL, fired_at INTEGER NOT NULL, \
             user_id INTEGER NOT NULL REFERENCES users(id), \
             PRIMARY KEY (user_id, drawing_id)",
            "drawing_id, fired_at, user_id",
        ),
        (
            "capture_requests",
            "id TEXT PRIMARY KEY, symbol TEXT NOT NULL, tf TEXT NOT NULL, event TEXT NOT NULL, \
             event_at INTEGER NOT NULL, view_state TEXT NOT NULL, \
             status TEXT NOT NULL DEFAULT 'pending', reason TEXT, \
             attempts INTEGER NOT NULL DEFAULT 0, attachment_id TEXT, \
             created_at INTEGER NOT NULL, served_at INTEGER, \
             user_id INTEGER NOT NULL REFERENCES users(id), \
             UNIQUE (user_id, symbol, tf, event_at)",
            "id, symbol, tf, event, event_at, view_state, status, reason, attempts, \
             attachment_id, created_at, served_at, user_id",
        ),
    ];
    for (table, schema, columns) in specs {
        let pk: Vec<(String, i64)> =
            sqlx::query_as("SELECT name, \"pk\" FROM pragma_table_info(?)")
                .bind(table)
                .fetch_all(pool)
                .await?;
        // `tags` keeps `id` as its key and scopes by a UNIQUE(user_id, name)
        // instead; its rebuilt DDL is the marker that it is done.
        let ddl: Option<(String,)> =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?")
                .bind(table)
                .fetch_optional(pool)
                .await?;
        let scoped = pk.iter().any(|(name, pk)| name == "user_id" && *pk > 0)
            || ddl.is_some_and(|(sql,)| sql.contains("UNIQUE (user_id,"));
        if scoped || pk.is_empty() {
            continue;
        }
        let staging = format!("{table}_scoped");
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(pool)
            .await?;
        let rebuilt = rebuild_one_named(pool, &staging, table, schema, columns).await;
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(pool)
            .await?;
        rebuilt?;
    }
    Ok(())
}

async fn rebuild_one_named(
    pool: &SqlitePool,
    staging: &str,
    table: &str,
    schema: &str,
    columns: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(&format!("CREATE TABLE {staging} ({schema})"))
        .execute(&mut *tx)
        .await?;
    sqlx::query(&format!(
        "INSERT INTO {staging} ({columns}) SELECT {columns} FROM {table}"
    ))
    .execute(&mut *tx)
    .await?;
    sqlx::query(&format!("DROP TABLE {table}"))
        .execute(&mut *tx)
        .await?;
    sqlx::query(&format!("ALTER TABLE {staging} RENAME TO {table}"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// `kv.key` was the whole primary key, so every user would share one row per
/// key and a second user's write would overwrite the first's (69.3). Rebuild
/// it once, after the backfill above has given every row an owner, with the
/// key scoped per user. A no-op once the composite key is in place.
async fn rebuild_kv_if_needed(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let columns: Vec<(String, i64)> =
        sqlx::query_as("SELECT name, \"pk\" FROM pragma_table_info('kv')")
            .fetch_all(pool)
            .await?;
    let scoped = columns
        .iter()
        .any(|(name, pk)| name == "user_id" && *pk > 0)
        && columns.iter().any(|(name, pk)| name == "key" && *pk > 0);
    if scoped {
        return Ok(());
    }
    // FK off around the swap: DROP TABLE would otherwise cascade into tables
    // referencing the rebuilt one and take their rows with it.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(pool)
        .await?;
    let rebuilt = rebuild_kv_inner(pool, &columns).await;
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(pool)
        .await?;
    rebuilt
}

async fn rebuild_kv_inner(pool: &SqlitePool, columns: &[(String, i64)]) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "CREATE TABLE kv_scoped (
            user_id INTEGER NOT NULL REFERENCES users(id),
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            rev INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (user_id, key)
        )",
    )
    .execute(&mut *tx)
    .await?;
    if columns.iter().any(|(name, _)| name == "key") {
        sqlx::query(
            "INSERT INTO kv_scoped (user_id, key, value, rev, updated_at, deleted) \
             SELECT user_id, key, value, rev, updated_at, deleted FROM kv",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("DROP TABLE kv").execute(&mut *tx).await?;
    }
    sqlx::query("ALTER TABLE kv_scoped RENAME TO kv")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS kv_user_key ON kv (user_id, key)")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// A user's name by id: the TEXT `owner` columns on `sources`, `proxies` and
/// `cost_profiles` are written alongside `user_id` and read by nothing new;
/// 69.7 left them in place (a table rewrite for no behaviour).
pub async fn name_of(pool: &SqlitePool, id: i64) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT name FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(name,)| name))
}

/// The configured owner's id, looked up without creating him (the feed
/// wiring reads sources for whoever the rows belong to; no row, no feeds).
pub async fn resolve_owner_id(pool: &SqlitePool) -> Option<i64> {
    owner_id_by_name(pool, &crate::sources::owner())
        .await
        .ok()
        .flatten()
}

/// The owner's id by configured name, if his row exists and is enabled.
pub async fn owner_id_by_name(pool: &SqlitePool, name: &str) -> Result<Option<i64>, sqlx::Error> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM users WHERE name = ? AND disabled = 0")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(id,)| id))
}

/// Argon2id is deliberately expensive; keep it off the async workers (the
/// same pattern as the trading PIN in `trading.rs`).
pub(crate) async fn hash_password(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn verify_password(password: String, hash: String) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .map_err(|error| error.to_string())
}

/// Remove a non-owner user and every row that belongs to it. Used by the
/// deploy smoke run's temporary account; foreign keys are deferred so rows can
/// be deleted in one transaction regardless of table order.
pub async fn delete_user(pool: &SqlitePool, name: &str) -> Result<u64, String> {
    if name == crate::sources::owner() {
        return Err("refusing to delete the owner".to_owned());
    }
    let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(|error| error.to_string())?;
    let Some((id,)) = row else {
        return Err(format!("no user `{name}`"));
    };
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    sqlx::query("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    let accounts: Vec<String> = sqlx::query_scalar("SELECT id FROM accounts WHERE user_id = ?")
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    for table in ["reconciliations", "broker_events", "broker_unknown_orders"] {
        for account in &accounts {
            sqlx::query(&format!("DELETE FROM {table} WHERE account_id = ?"))
                .bind(account)
                .execute(&mut *tx)
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    let mut removed = 0u64;
    for table in OWNED_TABLES {
        let result = sqlx::query(&format!("DELETE FROM {table} WHERE user_id = ?"))
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
        removed += result.rows_affected();
    }
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(removed)
}

/// Create a user with an argon2id password hash: the second account, and
/// the only way one comes to exist until 69.10 opens self-service creation.
pub async fn create_user(pool: &SqlitePool, name: &str, password: &str) -> Result<i64, String> {
    let hash = hash_password(password.to_owned()).await?;
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO users (name, password_hash, created_at, disabled) \
         VALUES (?, ?, ?, 0) RETURNING id",
    )
    .bind(name)
    .bind(hash)
    .bind(crate::now_seconds())
    .fetch_one(pool)
    .await
    .map_err(|error| error.to_string())?;
    Ok(id)
}

/// Make the configured password the owner's, once (69.2): the existing
/// `OCD_PASSWORD` becomes his argon2id hash. A hash already stored is never
/// overwritten, so rotating the env value later does not silently rotate the
/// login. Returns the owner's id; called at startup, and lazily by
/// [`authenticate`] for a database that predates the binding.
pub async fn bind_owner_password(
    pool: &SqlitePool,
    name: &str,
    password: &str,
) -> Result<i64, String> {
    let id = ensure_owner(pool, name)
        .await
        .map_err(|error| error.to_string())?;
    let current: Option<(String,)> = sqlx::query_as("SELECT password_hash FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(|error| error.to_string())?;
    if current.is_some_and(|(hash,)| hash.is_empty()) {
        let hash = hash_password(password.to_owned()).await?;
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ? AND password_hash = ''")
            .bind(hash)
            .bind(id)
            .execute(pool)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(id)
}

/// Whether `name` + `password` logs in, and as whom (69.2).
///
/// A stored hash is authoritative. Until the owner's is bound, the configured
/// password (`fallback_password`, the `OCD_PASSWORD` the process started
/// with) still proves him, and that first success binds the hash — the
/// migration path for a database written before 69.2. An unknown or disabled
/// name spends the same argon2 work as a real check, so timing does not say
/// whether the name exists; the caller answers every failure the same way.
pub async fn authenticate(
    pool: &SqlitePool,
    name: &str,
    password: &str,
    fallback_password: &str,
) -> Result<Option<i64>, String> {
    let row: Option<(i64, String, i64)> =
        sqlx::query_as("SELECT id, password_hash, disabled FROM users WHERE name = ?")
            .bind(name)
            .fetch_optional(pool)
            .await
            .map_err(|error| error.to_string())?;
    // The fallback proves only the owner, and only once: `OCD_PASSWORD` is
    // his password until its hash is bound. An empty fallback proves nobody
    // (production config already rejects an empty one).
    let fallback = !fallback_password.is_empty()
        && crate::auth::constant_time_eq(password.as_bytes(), fallback_password.as_bytes());
    let owner = name == crate::sources::owner();
    match row {
        Some((id, hash, disabled)) if disabled == 0 && !hash.is_empty() => {
            Ok(if verify_password(password.to_owned(), hash).await? {
                Some(id)
            } else {
                None
            })
        }
        Some((id, _, disabled)) if disabled == 0 && owner && fallback => {
            // First proof binds the hash; a bind failure is warned, not
            // fatal — the password was just proven against the process secret.
            if let Err(error) = bind_owner_password(pool, name, password).await {
                tracing::warn!("binding the owner password failed: {error}");
            }
            Ok(Some(id))
        }
        None if owner && fallback => {
            // One password, one owner: before `ensure_owner` has run (a bare
            // test pool), the configured pair still proves the owner. The
            // bind must have landed on *this* password — if the sole row was
            // renamed to the owner name carrying a different hash, the stored
            // hash stays authoritative and this login proves nothing.
            let id = bind_owner_password(pool, name, password).await?;
            let stored: Option<(String,)> =
                sqlx::query_as("SELECT password_hash FROM users WHERE id = ?")
                    .bind(id)
                    .fetch_optional(pool)
                    .await
                    .map_err(|error| error.to_string())?;
            let stored_hash = stored.map(|(hash,)| hash).unwrap_or_default();
            let bound = !stored_hash.is_empty()
                && verify_password(password.to_owned(), stored_hash).await?;
            Ok(bound.then_some(id))
        }
        _ => {
            let computed = hash_password(password.to_owned()).await?;
            // A real hash is never empty: the work is the point, not the answer.
            let _ = computed.is_empty();
            Ok(None)
        }
    }
}
