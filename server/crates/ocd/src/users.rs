//! User accounts (docs/design/ACCOUNTS.md, ROADMAP 69.1).
//!
//! One owner today, the schema ready for many: `users` holds exactly the row
//! made from `OCD_OWNER` at startup, and every owned row carries that user's
//! id. The assignment runs here rather than in the 0040 migration, because a
//! static migration cannot know the configured name; it is idempotent, so a
//! row written without a `user_id` before the scoping of 69.3 lands on the
//! owner at the next start instead of staying unowned.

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
