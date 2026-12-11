//! Consistent backup snapshots (docs/ROADMAP.md → 53.1).
//!
//! The box writes a snapshot; the laptop pulls it (53.2). `VACUUM INTO` is
//! SQLite's own online copy: it holds a read transaction for its duration, so
//! the file it writes carries every row committed before it started, has no
//! `-wal` beside it, and the live writer keeps going behind it. A file copy of
//! a live WAL database would not: it can capture a torn page.
//!
//! The snapshot is the database(s) plus `manifest.json`. Attachments are not
//! copied — the manifest lists them by sha256 and the pull fetches only the
//! files it does not have (53.2). `master.key` is outside both and never
//! enters a snapshot: a backup that carried the key would carry the secrets
//! it protects. The candle archive is excluded by default because it can be
//! fetched again, and included with `--with-archive`.

use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool as Pool};

use crate::{auth::ApiError, AppState};

/// Snapshots kept on the box: older than this is removed by `create`.
pub const KEEP: usize = 3;

#[derive(Debug)]
pub struct BackupError(pub String);

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackupError {}

impl From<std::io::Error> for BackupError {
    fn from(error: std::io::Error) -> Self {
        BackupError(error.to_string())
    }
}

impl From<sqlx::Error> for BackupError {
    fn from(error: sqlx::Error) -> Self {
        BackupError(error.to_string())
    }
}

fn error(message: impl Into<String>) -> BackupError {
    BackupError(message.into())
}

/// One file in the snapshot or in the attachment index.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    /// The file name inside the snapshot, or the attachment's data-dir path.
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// The snapshot's own timestamp, `2026-12-11T08-00-00Z`.
    pub created_at: String,
    /// The newest applied migration, from the copy itself.
    pub schema_version: i64,
    pub ocd_version: String,
    pub with_archive: bool,
    pub files: Vec<FileEntry>,
    /// `attachments/yyyy/mm/<id>.<ext>` and its hash; not copied here.
    pub attachments: Vec<FileEntry>,
    /// The databases only; attachments count toward the pull, not the box.
    pub bytes: u64,
}

#[derive(Debug)]
pub struct Snapshot {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Take one snapshot of `db` into `out/<timestamp>/`, prune `out` to the last
/// [`KEEP`], and return it. A failure leaves no half snapshot behind.
pub async fn create(
    db: &Path,
    data_dir: &Path,
    out: &Path,
    with_archive: bool,
) -> Result<Snapshot, BackupError> {
    if !db.is_file() {
        return Err(error(format!(
            "no database at {}: nothing to snapshot",
            db.display()
        )));
    }
    fs::create_dir_all(out)?;
    let stamp = stamp_of(crate::now_seconds());
    let dir = claim_dir(out, &stamp)?;
    // The directory is the snapshot: anything after this point that fails
    // removes it, so the pull never sees a timestamp with a short manifest.
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&stamp)
        .to_owned();
    let written = write(db, data_dir, &dir, with_archive, &name).await;
    let manifest = match written {
        Ok(manifest) => manifest,
        Err(error) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
    };
    prune(out, &dir)?;
    Ok(Snapshot { dir, manifest })
}

async fn write(
    db: &Path,
    data_dir: &Path,
    dir: &Path,
    with_archive: bool,
    stamp: &str,
) -> Result<Manifest, BackupError> {
    let name = db
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ocd.sqlite");
    let copy = dir.join(name);

    {
        let pool = connect(db).await?;
        // VACUUM INTO writes a compact, consistent database; a table filter is
        // done on the copy, where the writer cannot see it.
        sqlx::query("VACUUM INTO ?")
            .bind(copy.to_str().expect("a UTF-8 path"))
            .execute(&pool)
            .await?;
        pool.close().await;
    }

    let pool = connect(&copy).await?;
    if !with_archive {
        sqlx::query("DELETE FROM archive_candles")
            .execute(&pool)
            .await?;
        // Reclaim the pages the deleted candles held: a snapshot of the
        // journal should not be as large as the archive it excludes.
        sqlx::query("VACUUM").execute(&pool).await?;
    }
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await?;
    if integrity != "ok" {
        return Err(error(format!(
            "the snapshot failed integrity_check: {integrity}"
        )));
    }
    let schema_version: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await?;
    let attachments: Vec<(String, i64)> =
        sqlx::query_as("SELECT path, bytes FROM attachments ORDER BY path")
            .fetch_all(&pool)
            .await?;
    pool.close().await;

    let bytes = fs::metadata(&copy)?.len();
    let files = vec![FileEntry {
        name: name.to_owned(),
        bytes,
        sha256: hash(&copy)?,
    }];
    let attachments = attachments
        .into_iter()
        .filter_map(|(path, recorded)| match hash(&data_dir.join(&path)) {
            Ok(sha256) => Some(FileEntry {
                name: path,
                bytes: recorded.max(0) as u64,
                sha256,
            }),
            Err(_) => {
                // The row outlived its file (42.6 evicts by hand too): the
                // index lists what the pull can actually copy.
                tracing::warn!(path, "an attachment file is missing from the store");
                None
            }
        })
        .collect();
    let manifest = Manifest {
        created_at: stamp.to_owned(),
        schema_version,
        ocd_version: env!("CARGO_PKG_VERSION").to_owned(),
        with_archive,
        bytes,
        files,
        attachments,
    };
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).expect("the manifest serialises"),
    )?;
    Ok(manifest)
}

/// One connection to an existing file: `create_if_missing` stays off, so a
/// typo'd path is an error and never a new empty database.
async fn connect(path: &Path) -> Result<Pool, BackupError> {
    Ok(sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path))
        .await?)
}

fn hash(path: &Path) -> Result<String, BackupError> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// `2026-12-11T08-00-00Z`: fixed width and UTC, so names sort as time.
fn stamp_of(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .map(|moment| moment.format("%Y-%m-%dT%H-%M-%SZ").to_string())
        .unwrap_or_else(|| format!("{seconds}"))
}

/// Two snapshots in one second get `<stamp>-2`, `-3`, …: one directory per
/// snapshot, never a merge. `create_dir` is the claim — two requests that
/// read the same name cannot both win it, which an `exists()` check would let
/// them do.
fn claim_dir(out: &Path, stamp: &str) -> Result<PathBuf, BackupError> {
    for round in 1..100 {
        let name = if round == 1 {
            stamp.to_owned()
        } else {
            format!("{stamp}-{round}")
        };
        let candidate = out.join(name);
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(error(
        "a hundred snapshots in one second; the clock is broken",
    ))
}

/// Keep the newest [`KEEP`] snapshots and remove the rest. Only names that
/// look like ours are touched: `/data/backups` holds nothing else.
fn prune(out: &Path, keep: &Path) -> Result<(), BackupError> {
    let mut others: Vec<PathBuf> = fs::read_dir(out)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && is_stamp(path) && path != keep)
        .collect();
    others.sort_by_key(|path| order_of(path));
    while others.len() >= KEEP {
        fs::remove_dir_all(others.remove(0))?;
    }
    Ok(())
}

/// `(stamp, suffix)`: the directory name sorts as SQLite would not — `-10`
/// comes before `-2` as text but after it as a number.
fn order_of(path: &Path) -> (String, i64) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    match name.split_once('Z') {
        Some((base, "")) => (format!("{base}Z"), 1),
        Some((base, tail)) => (
            format!("{base}Z"),
            tail.trim_start_matches('-').parse().unwrap_or(0),
        ),
        None => (name.to_owned(), 0),
    }
}

fn is_stamp(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let bytes = name.as_bytes();
            name.ends_with('Z')
                && bytes.len() >= 20
                && bytes[4] == b'-'
                && bytes[7] == b'-'
                && bytes[10] == b'T'
                && bytes[13] == b'-'
        })
}

/// The answer both the route and the CLI print: where the snapshot is and
/// what its manifest says.
pub fn answer(snapshot: &Snapshot) -> serde_json::Value {
    serde_json::json!({
        "dir": snapshot.dir.display().to_string(),
        "manifest": snapshot.manifest,
    })
}

/// `POST /api/admin/backup?withArchive=true`: a snapshot from the running
/// server. The path comes from the environment at call time, like every other
/// setting, so a test can point it at a temp directory.
pub async fn route(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::extract::Query(query): axum::extract::Query<BackupQuery>,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    let db = PathBuf::from(
        std::env::var("OCD_DB")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/data/ocd.sqlite".to_owned()),
    );
    let data_dir = state.data_dir();
    let snapshot = create(
        &db,
        &data_dir,
        &data_dir.join("backups"),
        query.with_archive,
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(axum::Json(answer(&snapshot)))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupQuery {
    #[serde(default)]
    pub with_archive: bool,
}
