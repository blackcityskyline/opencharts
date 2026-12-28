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
    #[serde(default)]
    pub attachments: Vec<FileEntry>,
    /// `lab.tar`: the experiment repository, history included (56.8). Empty
    /// when the box never ran a backtest.
    #[serde(default)]
    pub lab: Vec<FileEntry>,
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
    let stamp = stamp_of(crate::now_seconds())?;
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
    if let Err(prune_error) = prune(out, &dir) {
        tracing::warn!(%prune_error, "pruning old snapshots failed");
    }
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

    // One file for the whole repository: a pull copies one file per ssh
    // command, and a git repo is many loose objects.
    let lab = pack_lab(data_dir, dir)?;
    let db_bytes = fs::metadata(&copy)?.len();
    let bytes = db_bytes + lab.iter().map(|entry| entry.bytes).sum::<u64>();
    let files = vec![FileEntry {
        name: name.to_owned(),
        bytes: db_bytes,
        sha256: hash(&copy)?,
    }];
    let attachments = attachments
        .into_iter()
        .filter_map(|(path, _recorded)| {
            let full = data_dir.join(&path);
            match fs::metadata(&full) {
                Ok(metadata) => match hash(&full) {
                    Ok(sha256) => Some(FileEntry {
                        name: path,
                        bytes: metadata.len(),
                        sha256,
                    }),
                    Err(error) => {
                        tracing::warn!(path, %error, "an attachment file cannot be read");
                        None
                    }
                },
                Err(error) => {
                    // The row outlived its file (42.6 evicts by hand too): the
                    // index lists what the pull can actually copy.
                    tracing::warn!(path, %error, "an attachment file is missing from the store");
                    None
                }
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
        lab,
    };
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).expect("the manifest serialises"),
    )?;
    Ok(manifest)
}

/// Packs `lab/` into the snapshot as one tar, or nothing when there is no
/// repository yet.
fn pack_lab(data_dir: &Path, dir: &Path) -> Result<Vec<FileEntry>, BackupError> {
    let lab = data_dir.join("lab");
    if !lab.is_dir() {
        return Ok(Vec::new());
    }
    let archive = dir.join("lab.tar");
    let status = std::process::Command::new("tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(data_dir)
        .arg("lab")
        .status()
        .map_err(|failure| error(format!("tar is not runnable: {failure}")))?;
    if !status.success() {
        return Err(error("tar failed on the experiment repository"));
    }
    Ok(vec![FileEntry {
        bytes: fs::metadata(&archive)?.len(),
        sha256: hash(&archive)?,
        name: "lab.tar".to_owned(),
    }])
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
fn stamp_of(seconds: i64) -> Result<String, BackupError> {
    DateTime::from_timestamp(seconds, 0)
        .map(|moment| moment.format("%Y-%m-%dT%H-%M-%SZ").to_string())
        .ok_or_else(|| {
            error(format!(
                "the clock returned an out-of-range timestamp: {seconds}"
            ))
        })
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
        .is_some_and(valid_stamp)
}

/// `2026-12-11T08-00-00Z`, optionally `-2`, `-3`, ... for a second snapshot in
/// the same second. Anything else is a foreign directory, never pruned or shown.
pub fn valid_stamp(name: &str) -> bool {
    if !name.is_ascii() || name.len() < 20 {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes[19] != b'Z' {
        return false;
    }
    let base = &name[..19];
    if !base.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 | 13 | 16 => byte == b'-',
        10 => byte == b'T',
        _ => byte.is_ascii_digit(),
    }) {
        return false;
    }
    if chrono::NaiveDateTime::parse_from_str(base, "%Y-%m-%dT%H-%M-%S").is_err() {
        return false;
    }
    let rest = &name[20..];
    if rest.is_empty() {
        return true;
    }
    let Some(suffix) = rest.strip_prefix('-') else {
        return false;
    };
    !suffix.is_empty()
        && !suffix.starts_with('0')
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
        && suffix.parse::<u64>().is_ok_and(|round| round >= 2)
}

/// The answer both the route and the CLI print: where the snapshot is and
/// what its manifest says.
pub fn answer(snapshot: &Snapshot) -> serde_json::Value {
    serde_json::json!({
        "dir": snapshot.dir.display().to_string(),
        "manifest": snapshot.manifest,
    })
}

/// A backup older than this is red in Settings (docs/ROADMAP.md → 53.4).
pub const STALE_AFTER_SECONDS: i64 = 3 * 86_400;

/// Only the fields the status line needs: a manifest written by a later
/// version must not make the endpoint fail.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusManifest {
    created_at: String,
    bytes: u64,
}

/// `GET /api/admin/backup/status`: the newest completed snapshot on this box.
/// A directory without a manifest is a half snapshot (53.1 removes those on
/// failure) and is not counted, so "last backup" never names a broken one.
pub fn status_of(data_dir: &Path) -> Result<serde_json::Value, BackupError> {
    let out = data_dir.join("backups");
    let mut newest: Option<(String, PathBuf, StatusManifest)> = None;
    if let Ok(entries) = fs::read_dir(&out) {
        for path in entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
        {
            if !path.is_dir() || !is_stamp(&path) {
                continue;
            }
            let manifest = match fs::read(path.join("manifest.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<StatusManifest>(&bytes).ok())
            {
                Some(manifest) => manifest,
                None => continue,
            };
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned();
            if manifest.created_at != name {
                continue;
            }
            let replace = newest
                .as_ref()
                .is_none_or(|(_, kept, _)| order_of(&path) > order_of(kept));
            if replace {
                newest = Some((name, path.clone(), manifest));
            }
        }
    }
    let now = crate::now_seconds();
    let status = match newest {
        Some((name, _, manifest)) => {
            let age = age_seconds(&manifest.created_at, now);
            serde_json::json!({
                "last": {
                    "name": name,
                    "createdAt": manifest.created_at,
                    "bytes": manifest.bytes,
                },
                "ageSeconds": age,
                "staleAfterSeconds": STALE_AFTER_SECONDS,
                "stale": age > STALE_AFTER_SECONDS,
            })
        }
        None => serde_json::json!({
            "last": serde_json::Value::Null,
            "ageSeconds": serde_json::Value::Null,
            "staleAfterSeconds": STALE_AFTER_SECONDS,
            "stale": true,
        }),
    };
    Ok(status)
}

/// The newest completed snapshot's database file. Uses the same snapshot
/// ordering and validation as [`status_of`], then reads the file name from
/// the manifest instead of assuming `ocd.sqlite`.
pub fn latest_database(data_dir: &Path) -> Result<PathBuf, BackupError> {
    let status = status_of(data_dir)?;
    let name = status
        .pointer("/last/name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            error(format!(
                "no backup snapshot under {}",
                data_dir.join("backups").display()
            ))
        })?;
    let dir = data_dir.join("backups").join(name);
    let manifest: SnapshotFiles = fs::read(dir.join("manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| error(format!("cannot read the manifest of snapshot {name}")))?;
    let file = manifest
        .files
        .first()
        .ok_or_else(|| error(format!("snapshot {name} lists no database")))?;
    let db = dir.join(&file.name);
    if !db.is_file() {
        return Err(error(format!(
            "snapshot {name} has no database file {}",
            file.name
        )));
    }
    Ok(db)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotFiles {
    files: Vec<FileEntry>,
}

/// `2026-12-11T08-00-00Z` (or `…-2`, a second snapshot that second) → seconds.
/// An unreadable stamp is as old as time: the line must not claim freshness.
fn age_seconds(stamp: &str, now: i64) -> i64 {
    let base = stamp.get(..19).unwrap_or(stamp);
    match chrono::NaiveDateTime::parse_from_str(base, "%Y-%m-%dT%H-%M-%S") {
        Ok(moment) => (now - moment.and_utc().timestamp()).max(0),
        Err(_) => i64::MAX,
    }
}

/// `GET /api/admin/backup/status` (docs/ROADMAP.md → 53.4).
pub async fn status_route(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    let status = status_of(&state.data_dir()).map_err(|error| ApiError::internal(error.0))?;
    Ok(axum::Json(status))
}

/// The running pool's own database file, not a process-wide `OCD_DB` that a
/// test or a restart may have changed.
async fn database_path(pool: &Pool) -> Result<PathBuf, BackupError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as("PRAGMA database_list")
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .find_map(|(_, name, file)| {
            (name == "main" && !file.is_empty()).then(|| PathBuf::from(file))
        })
        .ok_or_else(|| error("the running database has no file on disk"))
}

/// `POST /api/admin/backup?withArchive=true`: a snapshot from the running
/// server.
pub async fn route(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::extract::Query(query): axum::extract::Query<BackupQuery>,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    let db = database_path(&state.pool)
        .await
        .map_err(|error| ApiError::internal(error.0))?;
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
