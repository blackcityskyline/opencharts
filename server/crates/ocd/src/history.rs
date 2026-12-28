//! Separate deep-history store (docs/ROADMAP.md → 65.2, docs/HISTORY.md).
//!
//! One SQLite file per instrument and UTC year under the history root
//! (`/data/history`). Bars carry their batch id and batches carry provenance;
//! triggers make both tables append-only, and a manifest at the root records
//! every file's SHA-256 and coverage. This is deliberately not the live
//! archive and uses no new database engine: SQLite files on disk only.

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{Datelike, NaiveDate};
pub use oc_core::history::{DatasetKind, ReadBar, Timeframe};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    SqlitePool,
};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_VERSION: u32 = 1;
pub const WRITE_LOCK_FILE: &str = ".history.lock";

/// `OCD_HISTORY_DIR`, or `/data/history` on the box.
pub fn root_from_env() -> PathBuf {
    std::env::var("OCD_HISTORY_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/history"))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Bar {
    pub ts: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
    pub n_ticks: i64,
}

/// Provenance of one immutable import batch.
#[derive(Clone, Debug)]
pub struct NewBatch<'a> {
    pub source: &'a str,
    pub venue: &'a str,
    pub symbol_in_source: &'a str,
    pub price_side: &'a str,
    pub tf: &'a str,
    pub batch_id: &'a str,
    pub imported_at: i64,
}

#[derive(Clone, Debug)]
pub struct WrittenBatch {
    pub path: PathBuf,
    pub batch_id: String,
    pub dataset_hash: String,
    pub bars: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub bars: u64,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    pub path: String,
    pub symbol: String,
    pub year: i32,
    pub sha256: String,
    pub bytes: u64,
    pub coverage: Coverage,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u32,
    pub files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SeriesInfo {
    pub symbol: String,
    pub kind: DatasetKind,
    pub sources: Vec<String>,
}

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS meta (
       source           TEXT NOT NULL,
       venue            TEXT NOT NULL,
       symbol_in_source TEXT NOT NULL,
       price_side       TEXT NOT NULL,
       tf               TEXT NOT NULL,
       kind             TEXT NOT NULL DEFAULT 'live_extendable',
       batch_id         TEXT PRIMARY KEY,
       imported_at      INTEGER NOT NULL,
       dataset_hash     TEXT NOT NULL
     )",
    "CREATE TABLE IF NOT EXISTS bars (
       ts       INTEGER NOT NULL,
       o        REAL NOT NULL,
       h        REAL NOT NULL,
       l        REAL NOT NULL,
       c        REAL NOT NULL,
       v        REAL NOT NULL,
       n_ticks  INTEGER NOT NULL,
       batch_id TEXT NOT NULL REFERENCES meta(batch_id)
                  DEFERRABLE INITIALLY DEFERRED,
       PRIMARY KEY (batch_id, ts)
     )",
    "CREATE TRIGGER IF NOT EXISTS bars_immutable_update
       BEFORE UPDATE ON bars BEGIN
         SELECT RAISE(ABORT, 'history bars are immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS bars_immutable_delete
       BEFORE DELETE ON bars BEGIN
         SELECT RAISE(ABORT, 'history bars are immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS bars_closed_batch
       BEFORE INSERT ON bars
       WHEN EXISTS (SELECT 1 FROM meta WHERE batch_id = NEW.batch_id)
       BEGIN
         SELECT RAISE(ABORT, 'history batch is immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS meta_immutable_update
       BEFORE UPDATE ON meta BEGIN
         SELECT RAISE(ABORT, 'history batches are immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS meta_immutable_delete
       BEFORE DELETE ON meta BEGIN
         SELECT RAISE(ABORT, 'history batches are immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS meta_immutable_insert
       BEFORE INSERT ON meta
       WHEN EXISTS (SELECT 1 FROM meta WHERE batch_id = NEW.batch_id)
       BEGIN
         SELECT RAISE(ABORT, 'history batch is immutable');
       END",
    "CREATE TRIGGER IF NOT EXISTS meta_requires_bars
       AFTER INSERT ON meta
       WHEN NOT EXISTS (SELECT 1 FROM bars WHERE batch_id = NEW.batch_id)
       BEGIN
         SELECT RAISE(ABORT, 'history batch is empty');
       END",
];

#[derive(Clone, Debug)]
pub struct HistoryStore {
    root: PathBuf,
}

impl HistoryStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(root_from_env())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join(MANIFEST_FILE)
    }

    /// One file per symbol and year: `<percent-encoded symbol>-<year>.sqlite`.
    pub fn file_path(&self, symbol: &str, year: i32) -> PathBuf {
        self.root
            .join(format!("{}-{}.sqlite", encode_symbol(symbol), year))
    }

    /// UTC days of one source that already have bars in this store, limited
    /// to the closed range. Missing files are simply not imported.
    pub async fn imported_days(
        &self,
        symbol: &str,
        source: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<BTreeSet<NaiveDate>, String> {
        let mut imported = BTreeSet::new();
        if from > to {
            return Ok(imported);
        }
        let start = from
            .and_hms_opt(0, 0, 0)
            .map(|midnight| midnight.and_utc().timestamp())
            .ok_or_else(|| format!("history date {from} is out of range"))?;
        let end = to
            .succ_opt()
            .and_then(|next| next.and_hms_opt(0, 0, 0))
            .map(|midnight| midnight.and_utc().timestamp())
            .ok_or_else(|| format!("history date {to} is out of range"))?;
        for year in from.year()..=to.year() {
            let path = self.file_path(symbol, year);
            if !path.is_file() {
                continue;
            }
            let pool = open_read(&path).await?;
            let dates: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT date(b.ts, 'unixepoch')
                 FROM bars b JOIN meta m ON m.batch_id = b.batch_id
                 WHERE m.source = ? AND b.ts >= ? AND b.ts < ?
                 ORDER BY 1",
            )
            .bind(source)
            .bind(start)
            .bind(end)
            .fetch_all(&pool)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
            pool.close().await;
            for value in dates {
                let day = NaiveDate::parse_from_str(&value, "%Y-%m-%d")
                    .map_err(|_| format!("{}: invalid day `{value}`", path.display()))?;
                imported.insert(day);
            }
        }
        Ok(imported)
    }

    /// Append one immutable batch and update the root manifest.
    ///
    /// Bars are inserted before their `meta` row so the closed-batch trigger
    /// allows the first write and rejects any later extension; the deferred
    /// foreign key is checked at commit.
    pub async fn write_batch(
        &self,
        symbol: &str,
        year: i32,
        batch: &NewBatch<'_>,
        bars: &[Bar],
    ) -> Result<WrittenBatch, String> {
        self.write_batch_with_kind(symbol, year, batch, bars, DatasetKind::LiveExtendable)
            .await
    }

    pub async fn write_batch_with_kind(
        &self,
        symbol: &str,
        year: i32,
        batch: &NewBatch<'_>,
        bars: &[Bar],
        kind: DatasetKind,
    ) -> Result<WrittenBatch, String> {
        self.write_batch_inner(symbol, year, batch, bars, kind, None)
            .await
    }

    /// Same write under the same 65.2 root lock, refusing before writing when
    /// the planned/conservative bytes would cross `budget`. The check and the
    /// write share one lock, so a concurrent importer cannot slip in between.
    pub async fn write_batch_with_budget(
        &self,
        symbol: &str,
        year: i32,
        batch: &NewBatch<'_>,
        bars: &[Bar],
        kind: DatasetKind,
        budget: u64,
        planned: u64,
    ) -> Result<WrittenBatch, String> {
        self.write_batch_inner(symbol, year, batch, bars, kind, Some((budget, planned)))
            .await
    }

    async fn write_batch_inner(
        &self,
        symbol: &str,
        year: i32,
        batch: &NewBatch<'_>,
        bars: &[Bar],
        kind: DatasetKind,
        budget: Option<(u64, u64)>,
    ) -> Result<WrittenBatch, String> {
        validate_batch(symbol, year, batch, bars)?;
        let lock = self.lock_writes().await?;
        let path = self.file_path(symbol, year);
        let hash = dataset_hash(symbol, year, batch, bars, kind);
        self.recover_partials(&lock).await?;
        if let Some(existing) = existing_batch_hash(&path, batch.batch_id).await? {
            if existing != hash && existing != legacy_dataset_hash(symbol, year, batch, bars) {
                return Err(format!(
                    "history batch `{}` already exists with a different dataset",
                    batch.batch_id
                ));
            }
            // A previous call may have committed the batch and then failed to
            // refresh the manifest. Same batch + same hash is an idempotent
            // retry, not a second write.
            self.reconcile_manifest_locked(&lock).await?;
            return Ok(WrittenBatch {
                path,
                batch_id: batch.batch_id.to_owned(),
                dataset_hash: hash,
                bars: bars.len(),
            });
        }
        if let Some((budget, planned)) = budget {
            let used = root_bytes(&self.root);
            // A plan may understate what SQLite actually writes; keep a
            // conservative floor for the file page overhead and per-bar row.
            let estimate = planned.max(bars.len() as u64 * 256 + 32_768);
            if used.saturating_add(estimate) > budget {
                return Err(format!(
                    "disk budget exceeded: {used} bytes used + {estimate} bytes needed > {budget} byte budget"
                ));
            }
        }
        let existed = path.is_file();
        // A new file is built under `.partial` and renamed only after commit:
        // a cancel or crash while creating it never leaves a half-written
        // database at the final `.sqlite` path.
        let write_path = if existed {
            path.clone()
        } else {
            sibling_with_suffix(&path, ".partial")
        };
        let mut cleanup = NewFileGuard::new(&write_path);
        let pool = open_write(&write_path).await?;
        let written = async {
            let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
            for statement in SCHEMA {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(|error| format!("history schema: {error}"))?;
            }
            let has_kind: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pragma_table_info('meta') WHERE name = 'kind'",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("history schema: {error}"))?;
            if has_kind == 0 {
                sqlx::query(
                    "ALTER TABLE meta ADD COLUMN kind TEXT NOT NULL DEFAULT 'live_extendable'",
                )
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("history schema migration: {error}"))?;
            }
            for bar in bars {
                sqlx::query(
                    "INSERT INTO bars (ts, o, h, l, c, v, n_ticks, batch_id)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(bar.ts)
                .bind(bar.o)
                .bind(bar.h)
                .bind(bar.l)
                .bind(bar.c)
                .bind(bar.v)
                .bind(bar.n_ticks)
                .bind(batch.batch_id)
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("history bars: {error}"))?;
            }
            sqlx::query(
                "INSERT INTO meta (source, venue, symbol_in_source, price_side, tf,
                                   kind, batch_id, imported_at, dataset_hash)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(batch.source)
            .bind(batch.venue)
            .bind(batch.symbol_in_source)
            .bind(batch.price_side)
            .bind(batch.tf)
            .bind(kind.as_str())
            .bind(batch.batch_id)
            .bind(batch.imported_at)
            .bind(&hash)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("history meta: {error}"))?;
            tx.commit().await.map_err(|error| error.to_string())?;
            // No await between a successful commit and disarming: cancelling
            // during `pool.close()` must not delete the committed file.
            cleanup.disarm();
            if !existed {
                fs::rename(&write_path, &path).map_err(|error| {
                    format!(
                        "cannot rename committed history file {} to {}: {error}",
                        write_path.display(),
                        path.display()
                    )
                })?;
            }
            Ok::<(), String>(())
        }
        .await;
        pool.close().await;
        written?;
        self.reconcile_manifest_locked(&lock).await?;
        Ok(WrittenBatch {
            path,
            batch_id: batch.batch_id.to_owned(),
            dataset_hash: hash,
            bars: bars.len(),
        })
    }

    /// Advisory root write lock: all mutations and partial recovery take it;
    /// readers do not. `File::lock` is std, no extra crate.
    async fn lock_writes(&self) -> Result<HistoryWriteLock, String> {
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        let path = self.root.join(WRITE_LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(HistoryWriteLock { file }),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(TryLockError::Error(error)) => {
                    return Err(format!("history write lock {}: {error}", path.display()));
                }
            }
        }
    }

    /// Every series on disk with its sources and declared kind. A symbol
    /// with any backtest_only batch is reported as backtest_only.
    pub async fn list_series(&self) -> Result<Vec<SeriesInfo>, String> {
        let mut map: std::collections::BTreeMap<String, (BTreeSet<String>, bool)> =
            std::collections::BTreeMap::new();
        for name in self.sqlite_files()? {
            let (symbol, _) = parse_file_name(&name)?;
            let path = self.root.join(&name);
            let pool = open_read(&path).await?;
            let has_kind = meta_has_kind(&pool, &path).await?;
            let rows: Vec<(String, String)> = if has_kind {
                sqlx::query_as("SELECT DISTINCT source, kind FROM meta ORDER BY source")
                    .fetch_all(&pool)
                    .await
                    .map_err(|error| format!("{}: {error}", path.display()))?
            } else {
                sqlx::query_as(
                    "SELECT DISTINCT source, 'live_extendable' FROM meta ORDER BY source",
                )
                .fetch_all(&pool)
                .await
                .map_err(|error| format!("{}: {error}", path.display()))?
            };
            pool.close().await;
            let entry = map.entry(symbol).or_default();
            for (source, kind) in rows {
                entry.0.insert(source);
                match DatasetKind::parse(&kind) {
                    Ok(DatasetKind::BacktestOnly) => entry.1 = true,
                    Ok(DatasetKind::LiveExtendable) => {}
                    Err(error) => return Err(format!("{}: {error}", path.display())),
                }
            }
        }
        Ok(map
            .into_iter()
            .map(|(symbol, (sources, backtest_only))| SeriesInfo {
                symbol,
                kind: if backtest_only {
                    DatasetKind::BacktestOnly
                } else {
                    DatasetKind::LiveExtendable
                },
                sources: sources.into_iter().collect(),
            })
            .collect())
    }

    pub async fn source_kind(
        &self,
        symbol: &str,
        source: &str,
    ) -> Result<Option<DatasetKind>, String> {
        let mut found = false;
        let mut backtest_only = false;
        for name in self.sqlite_files()? {
            let (file_symbol, _) = parse_file_name(&name)?;
            if file_symbol != symbol {
                continue;
            }
            let path = self.root.join(&name);
            let pool = open_read(&path).await?;
            let has_kind = meta_has_kind(&pool, &path).await?;
            let kinds: Vec<String> = if has_kind {
                sqlx::query_scalar("SELECT DISTINCT kind FROM meta WHERE source = ? ORDER BY kind")
                    .bind(source)
                    .fetch_all(&pool)
                    .await
                    .map_err(|error| format!("{}: {error}", path.display()))?
            } else {
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta WHERE source = ?")
                    .bind(source)
                    .fetch_one(&pool)
                    .await
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                if count > 0 {
                    vec!["live_extendable".to_owned()]
                } else {
                    Vec::new()
                }
            };
            pool.close().await;
            for kind in kinds {
                found = true;
                match DatasetKind::parse(&kind) {
                    Ok(DatasetKind::BacktestOnly) => backtest_only = true,
                    Ok(DatasetKind::LiveExtendable) => {}
                    Err(error) => return Err(format!("{}: {error}", path.display())),
                }
            }
        }
        Ok(found.then_some(if backtest_only {
            DatasetKind::BacktestOnly
        } else {
            DatasetKind::LiveExtendable
        }))
    }

    /// M1 bars of one source in `[from, to)`. If the source was imported more
    /// than once under different batch ids, the newest batch (by `imported_at`,
    /// then batch id) wins for each minute; the source is never double-counted.
    pub async fn read_m1(
        &self,
        symbol: &str,
        source: &str,
        from: i64,
        to: i64,
    ) -> Result<Vec<Bar>, String> {
        if to <= from {
            return Ok(Vec::new());
        }
        let from_year = timestamp_year(from.max(0))?;
        let to_year = timestamp_year((to - 1).max(0))?;
        let mut bars = Vec::new();
        for year in from_year..=to_year {
            let path = self.file_path(symbol, year);
            if !path.is_file() {
                continue;
            }
            let pool = open_read(&path).await?;
            let rows: Vec<(i64, f64, f64, f64, f64, f64, i64)> = sqlx::query_as(
                "SELECT ts, o, h, l, c, v, n_ticks FROM (
                   SELECT b.ts, b.o, b.h, b.l, b.c, b.v, b.n_ticks,
                          ROW_NUMBER() OVER (
                            PARTITION BY b.ts
                            ORDER BY m.imported_at DESC, m.batch_id DESC, b.rowid DESC
                          ) AS rn
                   FROM bars b JOIN meta m ON m.batch_id = b.batch_id
                   WHERE m.source = ? AND m.tf = '1m' AND b.ts >= ? AND b.ts < ?
                 ) WHERE rn = 1 ORDER BY ts",
            )
            .bind(source)
            .bind(from)
            .bind(to)
            .fetch_all(&pool)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
            pool.close().await;
            bars.extend(rows.into_iter().map(|(ts, o, h, l, c, v, n_ticks)| Bar {
                ts,
                o,
                h,
                l,
                c,
                v,
                n_ticks,
            }));
        }
        bars.sort_by_key(|bar| bar.ts);
        bars.dedup_by_key(|bar| bar.ts);
        Ok(bars)
    }

    /// Newest M1 bar of one source strictly before `before`, using the same
    /// latest-batch rule as [`HistoryStore::read_m1`].
    pub async fn read_previous_m1(
        &self,
        symbol: &str,
        source: &str,
        before: i64,
    ) -> Result<Option<Bar>, String> {
        let mut years = Vec::new();
        for name in self.sqlite_files()? {
            let (file_symbol, year) = parse_file_name(&name)?;
            if file_symbol == symbol && year_start(year)? < before {
                years.push((year, name));
            }
        }
        years.sort_by_key(|(year, _)| std::cmp::Reverse(*year));
        for (_, name) in years {
            let path = self.root.join(&name);
            let pool = open_read(&path).await?;
            let row: Option<(i64, f64, f64, f64, f64, f64, i64)> = sqlx::query_as(
                "SELECT ts, o, h, l, c, v, n_ticks FROM (
                   SELECT b.ts, b.o, b.h, b.l, b.c, b.v, b.n_ticks,
                          ROW_NUMBER() OVER (
                            PARTITION BY b.ts
                            ORDER BY m.imported_at DESC, m.batch_id DESC, b.rowid DESC
                          ) AS rn
                   FROM bars b JOIN meta m ON m.batch_id = b.batch_id
                   WHERE m.source = ? AND m.tf = '1m' AND b.ts < ?
                 ) WHERE rn = 1 ORDER BY ts DESC LIMIT 1",
            )
            .bind(source)
            .bind(before)
            .fetch_optional(&pool)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
            pool.close().await;
            if let Some((ts, o, h, l, c, v, n_ticks)) = row {
                return Ok(Some(Bar {
                    ts,
                    o,
                    h,
                    l,
                    c,
                    v,
                    n_ticks,
                }));
            }
        }
        Ok(None)
    }

    /// First and last M1 timestamp of one source in the store.
    pub async fn bounds(&self, symbol: &str, source: &str) -> Result<Option<(i64, i64)>, String> {
        let mut bounds: Option<(i64, i64)> = None;
        for name in self.sqlite_files()? {
            let (file_symbol, _) = parse_file_name(&name)?;
            if file_symbol != symbol {
                continue;
            }
            let path = self.root.join(&name);
            let pool = open_read(&path).await?;
            let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
                "SELECT MIN(b.ts), MAX(b.ts) FROM bars b JOIN meta m ON m.batch_id = b.batch_id
                 WHERE m.source = ? AND m.tf = '1m'",
            )
            .bind(source)
            .fetch_optional(&pool)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
            pool.close().await;
            if let Some((Some(from), Some(to))) = row {
                bounds = Some(match bounds {
                    Some((old_from, old_to)) => (old_from.min(from), old_to.max(to)),
                    None => (from, to),
                });
            }
        }
        Ok(bounds)
    }

    fn sqlite_files(&self) -> Result<Vec<String>, String> {
        if !self.root.is_dir() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "history file name is not UTF-8".to_owned())?;
            if name.ends_with(".sqlite") {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Scan the files on disk without writing anything.
    async fn scan_manifest(&self) -> Result<Manifest, String> {
        let mut names = Vec::new();
        if self.root.is_dir() {
            for entry in fs::read_dir(&self.root).map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| "history file name is not UTF-8".to_owned())?;
                if !name.ends_with(".sqlite") {
                    continue;
                }
                let metadata =
                    fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
                if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
                    return Err(format!("history entry `{name}` is not a regular file"));
                }
                names.push(name);
            }
        }
        names.sort();
        let mut files = Vec::with_capacity(names.len());
        for name in names {
            let path = self.root.join(&name);
            let (symbol, year) = parse_file_name(&name)?;
            let pool = open_read(&path).await?;
            let scanned = async {
                let orphans: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM bars b LEFT JOIN meta m ON m.batch_id = b.batch_id
                     WHERE m.batch_id IS NULL",
                )
                .fetch_one(&pool)
                .await
                .map_err(|error| format!("{}: {error}", path.display()))?;
                if orphans != 0 {
                    return Err(format!(
                        "{} has {orphans} bar(s) without meta provenance",
                        path.display()
                    ));
                }
                let empty: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM meta m LEFT JOIN bars b ON b.batch_id = m.batch_id
                     WHERE b.batch_id IS NULL",
                )
                .fetch_one(&pool)
                .await
                .map_err(|error| format!("{}: {error}", path.display()))?;
                if empty != 0 {
                    return Err(format!("{} has {empty} empty batch(es)", path.display()));
                }
                let coverage: (Option<i64>, Option<i64>, i64) =
                    sqlx::query_as("SELECT MIN(ts), MAX(ts), COUNT(*) FROM bars")
                        .fetch_one(&pool)
                        .await
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                let sources: Vec<String> =
                    sqlx::query_scalar("SELECT DISTINCT source FROM meta ORDER BY source")
                        .fetch_all(&pool)
                        .await
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                Ok::<_, String>((coverage, sources))
            }
            .await;
            pool.close().await;
            let (coverage, sources) = scanned?;
            let bytes = fs::metadata(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?
                .len();
            let sha256 = sha256_file(&path)?;
            files.push(ManifestFile {
                path: name,
                symbol,
                year,
                sha256,
                bytes,
                coverage: Coverage {
                    from: coverage.0,
                    to: coverage.1,
                    bars: coverage.2.max(0) as u64,
                    sources,
                },
            });
        }
        Ok(Manifest {
            version: MANIFEST_VERSION,
            files,
        })
    }

    /// Rewrite `manifest.json` atomically from the scanned files.
    fn write_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        let mut bytes = serde_json::to_vec_pretty(manifest).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let staging = self.root.join("manifest.json.tmp");
        fs::write(&staging, bytes).map_err(|error| error.to_string())?;
        fs::rename(&staging, self.manifest_path()).map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Scan the files on disk and rewrite `manifest.json`.
    pub async fn rebuild_manifest(&self) -> Result<Manifest, String> {
        let lock = self.lock_writes().await?;
        self.recover_partials(&lock).await?;
        let manifest = self.scan_manifest().await?;
        self.write_manifest(&manifest)?;
        Ok(manifest)
    }

    /// Compare `manifest.json` with the files on disk without changing either.
    pub async fn verify_manifest(&self) -> Result<Manifest, String> {
        let actual = self.scan_manifest().await?;
        let bytes = fs::read(self.manifest_path())
            .map_err(|error| format!("history manifest is missing or unreadable: {error}"))?;
        let on_disk: Manifest = serde_json::from_slice(&bytes)
            .map_err(|error| format!("history manifest is invalid JSON: {error}"))?;
        if on_disk != actual {
            return Err(format!(
                "history manifest mismatch: manifest lists {} file(s), files on disk require {} file(s) or differ by hash/coverage",
                on_disk.files.len(),
                actual.files.len()
            ));
        }
        Ok(actual)
    }

    /// Recover abandoned staging files and make `manifest.json` match the
    /// files on disk. A valid manifest is left untouched.
    pub async fn reconcile_manifest(&self) -> Result<Manifest, String> {
        let lock = self.lock_writes().await?;
        self.reconcile_manifest_locked(&lock).await
    }

    async fn reconcile_manifest_locked(&self, lock: &HistoryWriteLock) -> Result<Manifest, String> {
        self.recover_partials(lock).await?;
        let manifest = self.scan_manifest().await?;
        let current = fs::read(self.manifest_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
        let should_write = current.as_ref() != Some(&manifest)
            && (self.root.is_dir() || !manifest.files.is_empty());
        if should_write {
            self.write_manifest(&manifest)?;
        }
        Ok(manifest)
    }

    /// A process killed after creating a new SQLite file under `.partial` but
    /// before its final rename leaves either an uncommitted partial (removed)
    /// or a valid committed database (renamed back to its final name).
    async fn recover_partials(&self, _lock: &HistoryWriteLock) -> Result<(), String> {
        let staging_manifest = self.root.join("manifest.json.tmp");
        match fs::symlink_metadata(&staging_manifest) {
            Ok(metadata) if metadata.file_type().is_file() => {
                fs::remove_file(&staging_manifest).map_err(|error| error.to_string())?;
            }
            Ok(_) => {
                return Err(format!(
                    "{} is not a regular staging file",
                    staging_manifest.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if !self.root.is_dir() {
            return Ok(());
        }
        let mut partials = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "history file name is not UTF-8".to_owned())?;
            if !name.ends_with(".sqlite.partial") {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
            if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
                return Err(format!("history partial `{name}` is not a regular file"));
            }
            partials.push(name);
        }
        partials.sort();
        for name in partials {
            let partial = self.root.join(&name);
            let final_name = name
                .strip_suffix(".partial")
                .ok_or_else(|| format!("invalid history partial `{name}`"))?
                .to_owned();
            parse_file_name(&final_name)?;
            let final_path = self.root.join(&final_name);
            if final_path.exists() {
                remove_with_sidecars(&partial)?;
                continue;
            }
            if sibling_with_suffix(&partial, "-journal").exists() {
                // A journal sidecar means the transaction never committed.
                remove_with_sidecars(&partial)?;
                continue;
            }
            if validate_history_file(&partial).await.is_ok() {
                fs::rename(&partial, &final_path).map_err(|error| {
                    format!(
                        "cannot recover committed history file {} to {}: {error}",
                        partial.display(),
                        final_path.display()
                    )
                })?;
                for suffix in ["-wal", "-shm"] {
                    let sidecar = sibling_with_suffix(&partial, suffix);
                    let _ = fs::remove_file(sidecar);
                }
            } else {
                remove_with_sidecars(&partial)?;
            }
        }
        Ok(())
    }
}

async fn meta_has_kind(pool: &SqlitePool, path: &Path) -> Result<bool, String> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_table_info('meta') WHERE name = 'kind'")
            .fetch_one(pool)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(count > 0)
}

fn validate_batch(
    symbol: &str,
    year: i32,
    batch: &NewBatch<'_>,
    bars: &[Bar],
) -> Result<(), String> {
    if symbol.trim().is_empty() {
        return Err("a history symbol is required".to_owned());
    }
    if !(1900..=9999).contains(&year) {
        return Err(format!("history year {year} is out of range"));
    }
    for (name, value) in [
        ("source", batch.source),
        ("venue", batch.venue),
        ("symbol_in_source", batch.symbol_in_source),
        ("price_side", batch.price_side),
        ("tf", batch.tf),
        ("batch_id", batch.batch_id),
    ] {
        if value.trim().is_empty() {
            return Err(format!("history batch needs a non-empty `{name}`"));
        }
    }
    if bars.is_empty() {
        return Err("a history batch needs at least one bar".to_owned());
    }
    let start = year_start(year)?;
    let end = year_start(year + 1)?;
    let mut previous = None;
    for (index, bar) in bars.iter().enumerate() {
        if ![bar.o, bar.h, bar.l, bar.c, bar.v]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(format!("history bar {index} has a non-finite value"));
        }
        if bar.ts <= 0 {
            return Err(format!("history bar {index} has a non-positive timestamp"));
        }
        if bar.ts < start || bar.ts >= end {
            return Err(format!(
                "history bar {index} timestamp {} is outside year {year}",
                bar.ts
            ));
        }
        if previous.is_some_and(|ts| bar.ts <= ts) {
            return Err("history bars must be strictly ascending by timestamp".to_owned());
        }
        if bar.h < bar.l || bar.h < bar.o || bar.h < bar.c || bar.l > bar.o || bar.l > bar.c {
            return Err(format!("history bar {index} has invalid OHLC bounds"));
        }
        if bar.v < 0.0 || bar.n_ticks < 0 {
            return Err(format!(
                "history bar {index} has a negative volume or tick count"
            ));
        }
        previous = Some(bar.ts);
    }
    Ok(())
}

/// Content identity of one batch: source fields, symbol/year and bars, not the
/// import timestamp or batch id.
fn dataset_hash(
    symbol: &str,
    year: i32,
    batch: &NewBatch<'_>,
    bars: &[Bar],
    kind: DatasetKind,
) -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"oc-history-v2");
    for text in [
        symbol,
        batch.source,
        batch.venue,
        batch.symbol_in_source,
        batch.price_side,
        batch.tf,
        kind.as_str(),
    ] {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    }
    bytes.extend_from_slice(&year.to_le_bytes());
    bytes.extend_from_slice(&(bars.len() as u64).to_le_bytes());
    for bar in bars {
        bytes.extend_from_slice(&bar.ts.to_le_bytes());
        for value in [bar.o, bar.h, bar.l, bar.c, bar.v] {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        bytes.extend_from_slice(&bar.n_ticks.to_le_bytes());
    }
    hex(&Sha256::digest(bytes))
}

fn legacy_dataset_hash(symbol: &str, year: i32, batch: &NewBatch<'_>, bars: &[Bar]) -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"oc-history-v1");
    for text in [
        symbol,
        batch.source,
        batch.venue,
        batch.symbol_in_source,
        batch.price_side,
        batch.tf,
    ] {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    }
    bytes.extend_from_slice(&year.to_le_bytes());
    bytes.extend_from_slice(&(bars.len() as u64).to_le_bytes());
    for bar in bars {
        bytes.extend_from_slice(&bar.ts.to_le_bytes());
        for value in [bar.o, bar.h, bar.l, bar.c, bar.v] {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        bytes.extend_from_slice(&bar.n_ticks.to_le_bytes());
    }
    hex(&Sha256::digest(bytes))
}

fn encode_symbol(symbol: &str) -> String {
    let mut out = String::with_capacity(symbol.len());
    for byte in symbol.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode_symbol(encoded: &str) -> Result<String, String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(format!(
                    "invalid percent escape in history file name `{encoded}`"
                ));
            }
            let pair = std::str::from_utf8(&bytes[index + 1..index + 3])
                .map_err(|_| format!("invalid percent escape in `{encoded}`"))?;
            let byte = u8::from_str_radix(pair, 16)
                .map_err(|_| format!("invalid percent escape in `{encoded}`"))?;
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("history file name `{encoded}` is not UTF-8"))
}

fn parse_file_name(name: &str) -> Result<(String, i32), String> {
    let stem = name
        .strip_suffix(".sqlite")
        .ok_or_else(|| format!("not a history file: `{name}`"))?;
    let (encoded, year) = stem
        .rsplit_once('-')
        .ok_or_else(|| format!("history file `{name}` does not end in -<year>.sqlite"))?;
    let year = year
        .parse::<i32>()
        .map_err(|_| format!("history file `{name}` has an invalid year"))?;
    if !(1900..=9999).contains(&year) {
        return Err(format!("history file `{name}` has an out-of-range year"));
    }
    Ok((decode_symbol(encoded)?, year))
}

fn timestamp_year(ts: i64) -> Result<i32, String> {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|moment| moment.date_naive().year())
        .ok_or_else(|| format!("history timestamp {ts} is out of range"))
}

fn year_start(year: i32) -> Result<i64, String> {
    NaiveDate::from_ymd_opt(year, 1, 1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc().timestamp())
        .ok_or_else(|| format!("history year {year} is out of range"))
}

async fn existing_batch_hash(path: &Path, batch_id: &str) -> Result<Option<String>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let pool = open_read(path).await?;
    let hash = sqlx::query_scalar::<_, String>("SELECT dataset_hash FROM meta WHERE batch_id = ?")
        .bind(batch_id)
        .fetch_optional(&pool)
        .await
        .map_err(|error| format!("{}: {error}", path.display()));
    pool.close().await;
    hash
}

async fn validate_history_file(path: &Path) -> Result<(), String> {
    let pool = open_read(path).await?;
    let checked = async {
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&pool)
            .await
            .map_err(|error| error.to_string())?;
        if integrity != "ok" {
            return Err(format!("integrity_check failed: {integrity}"));
        }
        let metas: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
            .fetch_one(&pool)
            .await
            .map_err(|error| error.to_string())?;
        let bars: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bars")
            .fetch_one(&pool)
            .await
            .map_err(|error| error.to_string())?;
        let orphans: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM bars b LEFT JOIN meta m ON m.batch_id = b.batch_id
             WHERE m.batch_id IS NULL",
        )
        .fetch_one(&pool)
        .await
        .map_err(|error| error.to_string())?;
        let empty: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM meta m LEFT JOIN bars b ON b.batch_id = m.batch_id
             WHERE b.batch_id IS NULL",
        )
        .fetch_one(&pool)
        .await
        .map_err(|error| error.to_string())?;
        if metas == 0 || bars == 0 || orphans != 0 || empty != 0 {
            return Err("history file is not a complete batch store".to_owned());
        }
        Ok::<(), String>(())
    }
    .await;
    pool.close().await;
    checked
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn root_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            total += root_bytes(&path);
        } else {
            total += meta.len();
        }
    }
    total
}

fn remove_with_sidecars(path: &Path) -> Result<(), String> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let target = if suffix.is_empty() {
            path.to_path_buf()
        } else {
            sibling_with_suffix(path, suffix)
        };
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", target.display())),
        }
    }
    Ok(())
}

struct HistoryWriteLock {
    file: File,
}

impl Drop for HistoryWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Removes a newly created history file when the first batch fails or is
/// cancelled before commit; an existing file is never touched.
struct NewFileGuard {
    path: PathBuf,
    armed: bool,
}

impl NewFileGuard {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            armed: !path.exists(),
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for NewFileGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let path = if suffix.is_empty() {
                self.path.clone()
            } else {
                sibling_with_suffix(&self.path, suffix)
            };
            let _ = fs::remove_file(path);
        }
    }
}

async fn open_write(path: &Path) -> Result<SqlitePool, String> {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Delete)
                .synchronous(SqliteSynchronous::Full)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .map_err(|error| format!("{}: {error}", path.display()))
}

async fn open_read(path: &Path) -> Result<SqlitePool, String> {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(false)
                .read_only(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}
