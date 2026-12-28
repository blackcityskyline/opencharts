//! 73.16 — row counts on a copy of the backup before the real migration.
//!
//! A table-rebuild migration drops the old table; with foreign keys on, the
//! `ON DELETE CASCADE` children disappear with it. `db::migrate` turns foreign
//! keys off for that write connection, and this check proves the result on a
//! throwaway copy: the tracked tables must have the same counts before and
//! after the embedded migrations run.

use std::{
    fmt, fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use sqlx::sqlite::SqlitePoolOptions;
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

const TRACKED: [&str; 6] = [
    "trades",
    "trade_fills",
    "trade_tags",
    "notes",
    "attachments",
    "links",
];

/// Row counts of the journal and link tables a rebuild must never lose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowCounts {
    pub trades: i64,
    pub trade_fills: i64,
    pub trade_tags: i64,
    pub notes: i64,
    pub attachments: i64,
    pub links: i64,
}

impl RowCounts {
    pub async fn read(pool: &SqlitePool) -> Result<Self, sqlx::Error> {
        Ok(Self {
            trades: table_count(pool, "trades").await?,
            trade_fills: table_count(pool, "trade_fills").await?,
            trade_tags: table_count(pool, "trade_tags").await?,
            notes: table_count(pool, "notes").await?,
            attachments: table_count(pool, "attachments").await?,
            links: table_count(pool, "links").await?,
        })
    }

    fn values(&self) -> [i64; 6] {
        [
            self.trades,
            self.trade_fills,
            self.trade_tags,
            self.notes,
            self.attachments,
            self.links,
        ]
    }
}

async fn table_count(pool: &SqlitePool, table: &str) -> Result<i64, sqlx::Error> {
    let exists: Option<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table)
            .fetch_optional(pool)
            .await?;
    if exists.is_none() {
        return Ok(0);
    }
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(pool)
        .await
}

#[derive(Debug)]
pub enum MigrationCheckError {
    Io(std::io::Error),
    Database(sqlx::Error),
    LostRows(Vec<(&'static str, i64, i64)>),
}

impl fmt::Display for MigrationCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrationCheckError::Io(error) => write!(f, "{error}"),
            MigrationCheckError::Database(error) => write!(f, "{error}"),
            MigrationCheckError::LostRows(changes) => {
                write!(f, "migration changed row counts: ")?;
                for (index, (table, before, after)) in changes.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{table} {before} -> {after}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for MigrationCheckError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MigrationCheckError::Io(error) => Some(error),
            MigrationCheckError::Database(error) => Some(error),
            MigrationCheckError::LostRows(_) => None,
        }
    }
}

impl From<std::io::Error> for MigrationCheckError {
    fn from(error: std::io::Error) -> Self {
        MigrationCheckError::Io(error)
    }
}

impl From<sqlx::Error> for MigrationCheckError {
    fn from(error: sqlx::Error) -> Self {
        MigrationCheckError::Database(error)
    }
}

/// Fail when any tracked table changed its row count during the migration.
pub fn ensure_same_counts(before: RowCounts, after: RowCounts) -> Result<(), MigrationCheckError> {
    let changes: Vec<(&'static str, i64, i64)> = TRACKED
        .iter()
        .zip(before.values().into_iter().zip(after.values()))
        .filter_map(|(table, (before, after))| (before != after).then_some((*table, before, after)))
        .collect();
    if changes.is_empty() {
        Ok(())
    } else {
        Err(MigrationCheckError::LostRows(changes))
    }
}

static NEXT_COPY: AtomicU64 = AtomicU64::new(0);

/// Migrate a throwaway copy of `path` to the embedded head and compare counts.
/// The backup file itself is only read.
pub async fn check_copy(path: &Path) -> Result<RowCounts, MigrationCheckError> {
    if !path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no backup database at {}", path.display()),
        )
        .into());
    }
    let copy = std::env::temp_dir().join(format!(
        "ocd-migration-check-{}-{}.sqlite",
        std::process::id(),
        NEXT_COPY.fetch_add(1, Ordering::Relaxed)
    ));
    remove_copy(&copy);
    let result: Result<RowCounts, MigrationCheckError> = async {
        fs::copy(path, &copy)?;
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&copy)
                    .create_if_missing(false),
            )
            .await?;
        let before = RowCounts::read(&pool).await?;
        crate::db::migrate(&pool).await?;
        let after = RowCounts::read(&pool).await?;
        pool.close().await;
        ensure_same_counts(before, after)?;
        Ok(after)
    }
    .await;
    remove_copy(&copy);
    result
}

fn remove_copy(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
