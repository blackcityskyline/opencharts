//! `backup restore` and `backup verify` (docs/ROADMAP.md → 53.3).
//!
//! A restore is deliberately boring: the snapshot's databases are copied into
//! an empty directory (or over one only when `force` says so), the sealed
//! master key is decrypted with the passphrase and written at mode 0600, every
//! database is opened read-only to run `PRAGMA integrity_check`, and the
//! counts are printed. Attachments come from the content-addressed store the
//! pull filled (53.2), each one re-hashed before it is written.
//!
//! `verify` does the same reading without writing anything: it is the check to
//! run before trusting a snapshot, and the one a restore does first.

use std::{
    fmt, fs,
    future::Future,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool as Pool};

use crate::{
    backup::{self, Manifest},
    key,
};

#[derive(Debug)]
pub enum RestoreError {
    Io(std::io::Error),
    Database(sqlx::Error),
    /// A manifest, a hash or an integrity check said no.
    Format(String),
    /// The destination holds files and `force` was not passed.
    NotEmpty(PathBuf),
    Key(key::PassphraseError),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestoreError::Io(error) => write!(f, "{error}"),
            RestoreError::Database(error) => write!(f, "the database: {error}"),
            RestoreError::Format(message) => f.write_str(message),
            RestoreError::NotEmpty(path) => write!(
                f,
                "{} is not empty; pass --force and type `restore` to overwrite it",
                path.display()
            ),
            RestoreError::Key(error) => write!(f, "the master key: {error}"),
        }
    }
}

impl std::error::Error for RestoreError {}

impl From<std::io::Error> for RestoreError {
    fn from(error: std::io::Error) -> Self {
        RestoreError::Io(error)
    }
}

impl From<sqlx::Error> for RestoreError {
    fn from(error: sqlx::Error) -> Self {
        RestoreError::Database(error)
    }
}

impl From<key::PassphraseError> for RestoreError {
    fn from(error: key::PassphraseError) -> Self {
        RestoreError::Key(error)
    }
}

/// The counts a restore prints, so the operator can compare them with the box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub trades: i64,
    pub notes: i64,
    pub attachments: i64,
    pub sources: i64,
}

#[derive(Debug)]
pub struct Report {
    /// One entry per database in the snapshot: its name and its counts.
    pub databases: Vec<(String, Counts)>,
    pub schema_version: i64,
    /// Database files copied.
    pub files: usize,
    /// Attachment files copied out of the store.
    pub attachments: usize,
    pub key_written: bool,
}

#[derive(Debug)]
pub struct VerifyReport {
    pub databases: Vec<(String, Counts)>,
    pub schema_version: i64,
    pub files: usize,
    /// `None` when no attachment store was given.
    pub attachments: Option<usize>,
}

pub struct Options {
    /// `<local>/<createdAt>/`, holding `manifest.json` and the databases.
    pub snapshot: PathBuf,
    /// The data directory to build: `<to>/ocd.sqlite`, `<to>/master.key`, …
    pub to: PathBuf,
    /// `<local>/attachments`, the content-addressed store the pull filled.
    pub store: PathBuf,
    /// The sealed key the pull wrote (`<local>/master.key.enc`).
    pub key_file: PathBuf,
    /// `Some` in a test or a timer; `None` prompts.
    pub passphrase: Option<String>,
    /// Copy over a non-empty destination. The CLI asks for a typed word
    /// before it sets this.
    pub force: bool,
}

/// Restore `snapshot` into `to`. Every file is verified before it is written,
/// and the manifest is trusted for nothing: its names are validated like a
/// pull validates them.
pub fn restore(options: &Options) -> Result<Report, RestoreError> {
    let manifest = manifest_at(&options.snapshot)?;
    if overlapping(&options.snapshot, &options.to) {
        return Err(RestoreError::Format(
            "the destination and the snapshot overlap".to_owned(),
        ));
    }
    // Every source is checked before the destination is touched, including
    // the lab archive and the attachment store.
    verify_sources(&manifest, &options.snapshot, Some(&options.store))?;
    if let Some(entry) = manifest.lab.first() {
        validate_tar(&options.snapshot.join(&entry.name))?;
    }

    // The passphrase is asked and the key decrypted before the first write:
    // a mistyped passphrase must not leave a forced-over destination with new
    // databases under the old key.
    let blob = fs::read(&options.key_file).map_err(|error| {
        RestoreError::Format(format!(
            "cannot read the sealed key {}: {error}",
            options.key_file.display()
        ))
    })?;
    let passphrase = match &options.passphrase {
        Some(passphrase) => passphrase.clone(),
        None => backup::ask_passphrase()?,
    };
    let master = key::open(&passphrase, &blob)?;

    prepare_destination(&options.to, options.force)?;

    let mut files = 0;
    for file in &manifest.files {
        let from = options.snapshot.join(&file.name);
        let to = options.to.join(&file.name);
        copy_verified(&from, &to, &file.sha256, &file.name)?;
        // A stale `-wal` beside a replaced database is replayed into the fresh
        // copy by SQLite. Only after the new file is verified and in place:
        // a corrupt snapshot must leave the old database and its WAL alone.
        if options.force {
            for suffix in ["-wal", "-shm"] {
                let _ = fs::remove_file(to.with_file_name(format!("{}{suffix}", file.name)));
            }
        }
        files += 1;
    }

    // The experiment repository is one tar (56.8). Unpack it to a staging
    // directory and move it into place, so a failed extraction never leaves a
    // half repository that git would trust.
    if let Some(entry) = manifest.lab.first() {
        let archive = options.snapshot.join(&entry.name);
        validate_tar(&archive)?;
        let staging = options.to.join("lab.partial");
        remove_existing(&staging)?;
        fs::create_dir_all(&staging)?;
        let extracted = (|| -> Result<(), RestoreError> {
            let status = std::process::Command::new("tar")
                .arg("-xf")
                .arg(&archive)
                .arg("-C")
                .arg(&staging)
                .status()
                .map_err(|failure| {
                    RestoreError::Format(format!("tar is not runnable: {failure}"))
                })?;
            if !status.success() {
                return Err(RestoreError::Format(
                    "tar failed on the experiment repository".to_owned(),
                ));
            }
            let packed = staging.join("lab");
            if !packed.is_dir() {
                return Err(RestoreError::Format(
                    "the lab archive has no `lab/`".to_owned(),
                ));
            }
            let target = options.to.join("lab");
            remove_existing(&target)?;
            fs::rename(&packed, &target)?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(&staging);
        extracted?;
    }

    let mut attachments = 0;
    for attachment in &manifest.attachments {
        let sealed = options.store.join(&attachment.sha256);
        let to = options.to.join(&attachment.name);
        copy_verified(&sealed, &to, &attachment.sha256, &attachment.name)?;
        attachments += 1;
    }

    backup::write_private(&options.to.join("master.key"), &master)?;

    let databases = inspect(&options.to, &manifest)?;
    Ok(Report {
        databases,
        schema_version: manifest.schema_version,
        files,
        attachments,
        key_written: true,
    })
}

/// Read the snapshot and the store without writing anything.
pub fn verify(snapshot: &Path, store: Option<&Path>) -> Result<VerifyReport, RestoreError> {
    let manifest = manifest_at(snapshot)?;
    let attachments = verify_sources(&manifest, snapshot, store)?;
    let databases = inspect(snapshot, &manifest)?;
    Ok(VerifyReport {
        databases,
        schema_version: manifest.schema_version,
        files: manifest.files.len(),
        attachments,
    })
}

fn manifest_at(snapshot: &Path) -> Result<Manifest, RestoreError> {
    let path = snapshot.join("manifest.json");
    let bytes = fs::read(&path)
        .map_err(|error| RestoreError::Format(format!("{}: {error}", path.display())))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| RestoreError::Format(format!("{}: {error}", path.display())))?;
    if !backup::valid_stamp(&manifest.created_at) {
        return Err(RestoreError::Format(format!(
            "`{}` is not a snapshot name",
            manifest.created_at
        )));
    }
    if manifest.files.is_empty() {
        return Err(RestoreError::Format(
            "the manifest lists no database".to_owned(),
        ));
    }
    if manifest.lab.len() > 1 {
        return Err(RestoreError::Format(
            "the manifest lists more than one lab archive".to_owned(),
        ));
    }
    for file in manifest
        .files
        .iter()
        .chain(manifest.attachments.iter())
        .chain(manifest.lab.iter())
    {
        if !backup::valid_entry(&file.name, &file.sha256) {
            return Err(RestoreError::Format(format!(
                "`{}` is not a file a restore writes",
                file.name
            )));
        }
    }
    Ok(manifest)
}

/// Hash every source file (streamed) before any destination write.
fn verify_sources(
    manifest: &Manifest,
    snapshot: &Path,
    store: Option<&Path>,
) -> Result<Option<usize>, RestoreError> {
    for file in manifest.files.iter().chain(manifest.lab.iter()) {
        let path = snapshot.join(&file.name);
        let found = backup::hash(&path)
            .map_err(|error| RestoreError::Format(format!("{}: {error}", path.display())))?;
        if found != file.sha256 {
            return Err(RestoreError::Format(format!(
                "{} does not match its manifest hash (expected {}, got {found})",
                file.name, file.sha256
            )));
        }
    }
    match store {
        Some(store) => {
            for attachment in &manifest.attachments {
                let path = store.join(&attachment.sha256);
                let found = backup::hash(&path).map_err(|error| {
                    RestoreError::Format(format!(
                        "{} has no attachment {}: {error}",
                        attachment.sha256, attachment.name
                    ))
                })?;
                if found != attachment.sha256 {
                    return Err(RestoreError::Format(format!(
                        "attachment {} does not match its hash",
                        attachment.name
                    )));
                }
            }
            Ok(Some(manifest.attachments.len()))
        }
        None => Ok(None),
    }
}

/// The snapshot and destination are the same directory or one contains the
/// other: restoring would read and overwrite the same tree (especially with
/// `force`, which clears the destination).
fn overlapping(snapshot: &Path, destination: &Path) -> bool {
    let resolved = |path: &Path| -> Option<PathBuf> {
        if let Ok(path) = fs::canonicalize(path) {
            return Some(path);
        }
        let parent = path.parent()?;
        let name = path.file_name()?;
        fs::canonicalize(parent)
            .ok()
            .map(|parent| parent.join(name))
    };
    match (resolved(snapshot), resolved(destination)) {
        (Some(left), Some(right)) => {
            left == right || left.starts_with(&right) || right.starts_with(&left)
        }
        _ => false,
    }
}

/// An empty destination, or one replaced wholesale when `force` is set.
fn prepare_destination(to: &Path, force: bool) -> Result<(), RestoreError> {
    match fs::read_dir(to) {
        Ok(entries) => {
            let paths: Vec<PathBuf> = entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .collect();
            if !paths.is_empty() {
                if !force {
                    return Err(RestoreError::NotEmpty(to.to_owned()));
                }
                for path in paths {
                    remove_existing(&path)?;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(RestoreError::Io(error)),
    }
    fs::create_dir_all(to)?;
    Ok(())
}

fn remove_existing(path: &Path) -> Result<(), RestoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            fs::remove_dir_all(path)?;
        }
        Ok(_) => {
            fs::remove_file(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(RestoreError::Io(error)),
    }
    Ok(())
}

/// Reject absolute names and parent components before `tar` sees the archive.
fn validate_tar(archive: &Path) -> Result<(), RestoreError> {
    let output = std::process::Command::new("tar")
        .arg("-tf")
        .arg(archive)
        .output()
        .map_err(|failure| RestoreError::Format(format!("tar is not runnable: {failure}")))?;
    if !output.status.success() {
        return Err(RestoreError::Format(
            "tar cannot list the experiment repository".to_owned(),
        ));
    }
    let listing = String::from_utf8_lossy(&output.stdout);
    for line in listing.lines() {
        let trimmed = line.trim_end_matches('/');
        if trimmed.is_empty() || trimmed.starts_with('/') {
            return Err(RestoreError::Format(format!(
                "the lab archive has an unsafe path `{line}`"
            )));
        }
        let mut parts = trimmed.split('/');
        if parts.next() != Some("lab")
            || parts.any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(RestoreError::Format(format!(
                "the lab archive has an unsafe path `{line}`"
            )));
        }
    }
    Ok(())
}

/// Hash the source first, then write it beside its target name and rename:
/// a failed or interrupted copy never leaves a file that looks restored.
fn copy_verified(from: &Path, to: &Path, expected: &str, name: &str) -> Result<(), RestoreError> {
    use std::io::{Read, Write};
    let partial = to.with_file_name(format!(
        "{}.partial",
        to.file_name()
            .and_then(|file| file.to_str())
            .unwrap_or("file")
    ));
    remove_partial(&partial)?;
    let result = (|| -> Result<(), RestoreError> {
        let mut input = fs::File::open(from)
            .map_err(|error| RestoreError::Format(format!("{name}: {error}")))?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let read = input
                .read(&mut buffer)
                .map_err(|error| RestoreError::Format(format!("{name}: {error}")))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            output.write_all(&buffer[..read])?;
        }
        output.sync_all()?;
        drop(output);
        let digest = hasher.finalize();
        let found: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        if found != expected {
            return Err(RestoreError::Format(format!(
                "{name} does not match its manifest hash (expected {expected}, got {found})"
            )));
        }
        fs::rename(&partial, to)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn remove_partial(partial: &Path) -> Result<(), RestoreError> {
    match fs::symlink_metadata(partial) {
        Ok(metadata) if metadata.file_type().is_dir() => Err(RestoreError::Format(format!(
            "{} is a directory",
            partial.display()
        ))),
        Ok(_) => {
            fs::remove_file(partial)?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RestoreError::Io(error)),
    }
}

/// Open every database find its integrity and count its rows.
fn inspect(dir: &Path, manifest: &Manifest) -> Result<Vec<(String, Counts)>, RestoreError> {
    block_on(async {
        let mut databases = Vec::new();
        for file in &manifest.files {
            let pool = open_read(&dir.join(&file.name)).await?;
            let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
                .fetch_one(&pool)
                .await?;
            if integrity != "ok" {
                pool.close().await;
                return Err(RestoreError::Format(format!(
                    "{} failed integrity_check: {integrity}",
                    file.name
                )));
            }
            let counts = Counts {
                trades: count(&pool, "trades").await?,
                notes: count(&pool, "notes").await?,
                attachments: count(&pool, "attachments").await?,
                sources: count(&pool, "sources").await?,
            };
            pool.close().await;
            databases.push((file.name.clone(), counts));
        }
        Ok(databases)
    })
}

async fn open_read(path: &Path) -> Result<Pool, RestoreError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .immutable(true);
    Ok(sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?)
}

async fn count(pool: &Pool, table: &'static str) -> Result<i64, RestoreError> {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    Ok(sqlx::query_scalar(&sql).fetch_one(pool).await?)
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(future)
}
