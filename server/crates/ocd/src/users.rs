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
    "alert_events",
    "alert_fired",
    "push_subscriptions",
    "paper_broker",
    "secrets",
    "accounts",
    "trading_state",
    "unlock_tokens",
    "audit",
    "api_tokens",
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
    "proxies",
    "cost_profiles",
    "cost_rules",
];

/// Tables that hold the feed's data or the server's own markers, never a
/// user's: candles and their archive, the economic calendar, venue spreads.
pub const SYSTEM_TABLES: &[&str] = &[
    "candles",
    "archive_candles",
    "archive_ranges",
    "archive_counts",
    "meta",
    "calendar_events",
    "calendar_months",
    "spread_m1",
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
    Ok(id)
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
async fn hash_password(password: String) -> Result<String, String> {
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
