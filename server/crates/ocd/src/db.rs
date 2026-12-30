//! SQLite pools and the migrations embedded in the binary.
//!
//! Two pools (docs/ROADMAP.md → 49.1): one writer and four readers. In WAL
//! mode a reader holds a snapshot without blocking the writer, so a statistics
//! scan of a year no longer queues every kv write, journal insert and alert
//! behind it — the single-connection pool did exactly that and timed a journal
//! insert out at nginx's 60 s (48.4).
//!
//! The readers connect with `query_only=ON`: a write attempted through the
//! read pool fails instead of quietly working and holding the write path open.

use std::{path::Path, time::Duration};

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

/// The box has 1.6 GB shared with other services: 2 MB of page cache per
/// connection, no memory map. A large mmap would be counted against RSS.
const CACHE_KB: &str = "-2000";

const READERS: u32 = 4;

pub struct Pools {
    /// One connection, every write.
    pub write: SqlitePool,
    /// Four connections, `query_only=ON`.
    pub read: SqlitePool,
}

fn write_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .pragma("cache_size", CACHE_KB)
        .pragma("mmap_size", "0")
}

fn read_options(path: &Path) -> SqliteConnectOptions {
    // Not `read_only(true)`: SQLite needs to write the `-shm` index of a WAL
    // database, and a read-only handle would fail to open one. `query_only`
    // is enforced by SQLite itself, so a write still fails.
    write_options(path).pragma("query_only", "ON")
}

/// Open (and migrate) the database: a writer plus the read pool.
pub async fn open(path: &Path) -> Result<Pools, sqlx::Error> {
    let write = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(write_options(path))
        .await?;
    migrate(&write).await?;
    // The owner from `OCD_OWNER` and the assignment of pre-account rows
    // (69.1): a static migration cannot know the configured name.
    let owner = crate::users::ensure_owner(&write, &crate::sources::owner()).await?;
    crate::links::backfill_run_trades(&write, owner).await?;
    let read = SqlitePoolOptions::new()
        .max_connections(READERS)
        .connect_with(read_options(path))
        .await?;
    Ok(Pools { write, read })
}

/// One connection, so every query sees the same throwaway database. For tests.
/// A test that needs the two pools apart opens a file with [`open`].
pub async fn open_memory() -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    migrate(&pool).await?;
    Ok(pool)
}

pub(crate) async fn migrate(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    // A table rebuild migration (0055 trades source CHECK) drops the old
    // table; foreign keys must be off on this one connection while SQLx runs
    // the migrations, then back on for every query after it.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(pool)
        .await?;
    let result = sqlx::migrate!("./migrations").run(pool).await;
    let _ = sqlx::query("PRAGMA foreign_keys = ON").execute(pool).await;
    result?;
    crate::accounts::migrate_login_tags(pool).await?;
    Ok(())
}
