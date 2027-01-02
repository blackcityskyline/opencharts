//! 73.16 — row counts on a copy of the backup before the real migration.
//!
//! A table-rebuild migration drops the old table; with foreign keys on, the
//! `ON DELETE CASCADE` children disappear with it. `db::migrate` turns foreign
//! keys off for that write connection, and this check proves the result on a
//! throwaway copy: the tracked tables must have the same counts before and
//! after the embedded migrations run.

use std::{
    fmt, fs,
    path::{Path, PathBuf},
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
    Invalid(String),
    LostRows(Vec<(&'static str, i64, i64)>),
}

impl fmt::Display for MigrationCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrationCheckError::Io(error) => write!(f, "{error}"),
            MigrationCheckError::Database(error) => write!(f, "{error}"),
            MigrationCheckError::Invalid(message) => f.write_str(message),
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
            MigrationCheckError::Invalid(_) | MigrationCheckError::LostRows(_) => None,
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

/// The newest migration embedded in this binary.
pub fn head_version() -> i64 {
    sqlx::migrate!("./migrations")
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
}

/// Whether the live database on disk is behind the image's embedded schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaStatus {
    pub exists: bool,
    pub current: i64,
    pub head: i64,
    pub pending: bool,
}

/// Read the applied versions without migrating: deploy.sh needs to know
/// whether a backup is required before the new container runs.
pub async fn schema_status(path: &Path) -> Result<SchemaStatus, MigrationCheckError> {
    let head = head_version();
    if !path.is_file() {
        return Ok(SchemaStatus {
            exists: false,
            current: 0,
            head,
            pending: false,
        });
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(false),
        )
        .await?;
    let has_table: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(&pool)
    .await?;
    let applied: Vec<i64> = if has_table.is_some() {
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations")
            .fetch_all(&pool)
            .await?
    } else {
        Vec::new()
    };
    pool.close().await;
    let embedded: Vec<i64> = sqlx::migrate!("./migrations")
        .iter()
        .map(|migration| migration.version)
        .collect();
    let pending = embedded.iter().any(|version| !applied.contains(version));
    Ok(SchemaStatus {
        exists: true,
        current: applied.into_iter().max().unwrap_or(0),
        head,
        pending,
    })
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
    let copy = create_copy(path)?;
    let result: Result<RowCounts, MigrationCheckError> = async {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&copy)
                    .create_if_missing(false),
            )
            .await?;
        let applied = match sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
        {
            Ok(applied) => applied,
            Err(error) => {
                pool.close().await;
                return Err(MigrationCheckError::Invalid(format!(
                    "not a migrated ocd database: {error}"
                )));
            }
        };
        if applied == 0 {
            pool.close().await;
            return Err(MigrationCheckError::Invalid(
                "not a migrated ocd database: _sqlx_migrations is empty".to_owned(),
            ));
        }
        let before = RowCounts::read(&pool).await?;
        crate::db::migrate(&pool).await?;
        let after = RowCounts::read(&pool).await?;
        pool.close().await;
        ensure_same_counts(before, after)?;
        Ok(after)
    }
    .await;
    let cleanup = remove_copy(&copy);
    match (result, cleanup) {
        (Ok(counts), Ok(())) => Ok(counts),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
    }
}

fn create_copy(path: &Path) -> Result<PathBuf, MigrationCheckError> {
    for _ in 0..64 {
        let copy = std::env::temp_dir().join(format!(
            "ocd-migration-check-{}-{}.sqlite",
            std::process::id(),
            NEXT_COPY.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&copy) {
            Ok(mut output) => {
                let copied = (|| -> Result<(), std::io::Error> {
                    let mut input = fs::File::open(path)?;
                    std::io::copy(&mut input, &mut output)?;
                    output.sync_all()
                })();
                if let Err(error) = copied {
                    let _ = remove_copy(&copy);
                    return Err(error.into());
                }
                return Ok(copy);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(std::io::Error::other("could not create a unique migration-check copy").into())
}

fn remove_copy(path: &Path) -> Result<(), std::io::Error> {
    for suffix in ["", "-wal", "-shm"] {
        match fs::remove_file(format!("{}{suffix}", path.display())) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
