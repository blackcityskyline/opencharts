//! Accounts schema (docs/design/ACCOUNTS.md tests 2, ROADMAP 69.1): a
//! populated pre-account database gets exactly one owner and every row
//! carries his id; every table is classified owned or system, and an owned
//! table without `user_id` fails here.

use ocd::db::{open, open_memory};
use ocd::users::{ensure_owner, OWNED_TABLES, SYSTEM_TABLES};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

async fn pre_account_rows(pool: &SqlitePool) {
    // One row in each of a representative set of owned tables, written the
    // pre-account way: no `user_id` at all.
    sqlx::query(
        "INSERT INTO kv (key, value, rev, updated_at) VALUES ('oc_drawings_EURUSD', '[]', 1, 1)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO sessions (token, created_at, expires_at) VALUES ('s1', 1, 2)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO secrets (id, nonce, ciphertext, created_at) VALUES ('sec1', x'00', x'01', 1)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO accounts (id, label, platform, mode, created_at) VALUES ('acc1', 'Paper', 'paper', 'demo', 1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at) VALUES ('tok1', 'agent', 'ocd_', 'h1', '[\"read\"]', 1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, entry_avg, source, created_at, updated_at) \
         VALUES ('tr1', 'EURUSD', 'buy', 1, 'open', '0.00001', 0.1, 110000, 'manual', 1, 1)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots) VALUES ('tr1', 1, 'entry', 'buy', 110000, 0.1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO notes (id, trade_id, ts, body_md) VALUES ('n1', 'tr1', 1, 'plan')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sources (id, kind, label, created_at, updated_at) VALUES ('src1', 'oanda', 'Practice', 1, 1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO alert_events (drawing_id, symbol, kind, price, ts, message) VALUES ('d1', 'EURUSD', 'cross', 1.1, 1, 'hit')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO audit (ts, actor, action, result) VALUES (1, 'owner', 'login', 'ok')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO saved_queries (name, description, query, created_at, updated_at) VALUES ('q1', '', '{}', 1, 1)")
        .execute(pool)
        .await
        .unwrap();
}

async fn unowned(pool: &SqlitePool, table: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as(&format!(
        "SELECT COUNT(*) FROM {table} WHERE user_id IS NULL"
    ))
    .fetch_one(pool)
    .await
    .unwrap();
    n
}

async fn total(pool: &SqlitePool, table: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap();
    n
}

#[tokio::test]
async fn populated_database_gets_one_owner_and_every_row_his_id() {
    let pool = open_memory().await.unwrap();
    pre_account_rows(&pool).await;

    let before: Vec<i64> = {
        let mut counts = Vec::new();
        for table in OWNED_TABLES {
            counts.push(total(&pool, table).await);
        }
        counts
    };

    let owner_id = ensure_owner(&pool, "owner").await.unwrap();

    let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(users, 1);
    let (name,): (String,) = sqlx::query_as("SELECT name FROM users WHERE id = ?")
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(name, "owner");

    // No row anywhere is left unowned or owned by anyone else, and none was
    // lost or duplicated.
    for (index, table) in OWNED_TABLES.iter().enumerate() {
        assert_eq!(unowned(&pool, table).await, 0, "{table} has unowned rows");
        let (foreign,): (i64,) =
            sqlx::query_as(&format!("SELECT COUNT(*) FROM {table} WHERE user_id != ?"))
                .bind(owner_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(foreign, 0, "{table} has rows owned by another user");
        assert_eq!(
            total(&pool, table).await,
            before[index],
            "{table} row count changed"
        );
    }

    // Idempotent: a second start finds the same owner and changes nothing.
    let again = ensure_owner(&pool, "owner").await.unwrap();
    assert_eq!(again, owner_id);
    let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(users, 1);
}

/// The upgrade path itself: a database migrated only to 0039 and filled with
/// rows, opened through `db::open`, must come out with migration 0040 applied
/// and one owner behind every row — so deleting the `ensure_owner` wiring in
/// `db::open` fails this test.
#[tokio::test]
async fn pre_account_database_upgrades_to_one_owner_through_open() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("ocd-users-upgrade-{}.sqlite", std::process::id()));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }

    // Migrate only to 0039, the way the box's database stood before 69.1.
    let pre = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    // The embedded migrator stopped at 39, with versions and checksums
    // recorded the way `db::open` will expect them. (sqlx 0.8 has no
    // run-until, so the pre-0040 set is filtered out of the full one.)
    let full = sqlx::migrate!("./migrations");
    let pre_migrations: Vec<sqlx::migrate::Migration> =
        full.iter().filter(|m| m.version < 40).cloned().collect();
    assert!(
        pre_migrations.iter().any(|m| m.version == 39),
        "pre-0040 migration set is incomplete"
    );
    let migrator = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(pre_migrations),
        ignore_missing: false,
        locking: false,
        no_tx: false,
    };
    migrator.run(&pre).await.unwrap();
    pre_account_rows(&pre).await;
    let before: Vec<i64> = {
        let mut counts = Vec::new();
        for table in OWNED_TABLES {
            // Tables born after 0039 (settings, 0041) do not exist yet here.
            counts.push(
                sqlx::query_as::<_, (i64,)>(&format!("SELECT COUNT(*) FROM {table}"))
                    .fetch_optional(&pre)
                    .await
                    .ok()
                    .flatten()
                    .map(|(n,)| n)
                    .unwrap_or(0),
            );
        }
        counts
    };
    pre.close().await;

    let pools = open(&path).await.unwrap();
    let pool = &pools.write;

    let (owner_id, name): (i64, String) = sqlx::query_as("SELECT id, name FROM users")
        .fetch_one(pool)
        .await
        .unwrap();
    let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(users, 1, "exactly one owner row");
    assert!(!name.is_empty());
    for (index, table) in OWNED_TABLES.iter().enumerate() {
        let (foreign,): (i64,) = sqlx::query_as(&format!(
            "SELECT COUNT(*) FROM {table} WHERE user_id IS NULL OR user_id != ?"
        ))
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(foreign, 0, "{table} has rows not owned by the owner");
        assert_eq!(
            total(pool, table).await,
            before[index],
            "{table} row count changed"
        );
    }

    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn every_table_is_classified_and_owned_tables_carry_user_id() {
    let pool = open_memory().await.unwrap();
    let tables: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (name,) in &tables {
        assert!(
            OWNED_TABLES.contains(&name.as_str())
                || SYSTEM_TABLES.contains(&name.as_str())
                || name == "users"
                || name == "_sqlx_migrations",
            "table {name} is in neither OWNED_TABLES nor SYSTEM_TABLES"
        );
    }
    for table in OWNED_TABLES {
        let rows: Vec<(i64, String, String, i64, Option<String>, i64)> =
            sqlx::query_as(&format!("PRAGMA table_info({table})"))
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(
            rows.iter().any(|row| row.1 == "user_id"),
            "owned table {table} has no user_id column"
        );
    }
}
