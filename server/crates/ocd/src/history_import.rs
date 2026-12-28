//! History importer framework (docs/ROADMAP.md → 65.3, docs/HISTORY.md).
//!
//! A source declares its kind, metadata, request interval and one day at a
//! time. The framework skips days already in the store, paces requests per
//! source, writes each day as one immutable batch in 65.2's store, and appends
//! a JSON-lines import log with counts and the batch dataset hash. No real
//! vendor source lives here yet: Dukascopy waits for 65.4 and Databento is out
//! of plan. `FixtureSource` is the local fixture used by tests and dry runs.

use std::{
    fs,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
    time::{Duration, Instant},
};

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::history::{Bar, HistoryStore, NewBatch};

pub const IMPORT_LOG_FILE: &str = "import.log";

pub type SourceFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayPlan {
    pub day: NaiveDate,
    pub description: String,
    pub bytes: u64,
}

#[derive(Clone, Debug)]
pub struct DayDownload {
    pub bars: Vec<Bar>,
    pub bytes: u64,
}

/// One source of daily history. Real vendors implement this in 65.4+; the
/// framework knows nothing about their wire formats or credentials.
pub trait HistorySource: Send + Sync {
    fn kind(&self) -> &str;
    fn venue(&self) -> &str;
    fn symbol_in_source(&self, symbol: &str) -> String {
        symbol.to_owned()
    }
    fn price_side(&self) -> &str;
    fn timeframe(&self) -> &str {
        "1m"
    }
    /// Whether a real pull from this source costs money (65.3a). The fixture
    /// is free; no real vendor source lives here yet.
    fn costs_money(&self) -> bool {
        false
    }
    /// Minimum spacing between two requests to this source.
    fn request_interval(&self) -> Duration;
    /// Describe one day without downloading it; a dry run calls only this.
    fn plan_day(&self, symbol: &str, day: NaiveDate) -> Result<DayPlan, String>;
    fn fetch_day<'a>(&'a self, symbol: &'a str, day: NaiveDate) -> SourceFuture<'a, DayDownload>;
}

/// Local JSON fixture source for tests and offline dry runs. Not a vendor.
pub struct FixtureSource {
    root: PathBuf,
}

impl FixtureSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, symbol: &str, day: NaiveDate) -> Result<PathBuf, String> {
        if symbol.is_empty()
            || symbol.contains('/')
            || symbol.contains('\\')
            || symbol.contains("..")
        {
            return Err(format!("invalid fixture symbol `{symbol}`"));
        }
        Ok(self
            .root
            .join(symbol)
            .join(format!("{}.json", day.format("%Y-%m-%d"))))
    }
}

impl HistorySource for FixtureSource {
    fn kind(&self) -> &str {
        "fixture"
    }

    fn venue(&self) -> &str {
        "fixture"
    }

    fn price_side(&self) -> &str {
        "mid"
    }

    fn request_interval(&self) -> Duration {
        Duration::ZERO
    }

    fn plan_day(&self, symbol: &str, day: NaiveDate) -> Result<DayPlan, String> {
        let path = self.path(symbol, day)?;
        let bytes = fs::metadata(&path)
            .map_err(|error| format!("fixture day missing at {}: {error}", path.display()))?
            .len();
        Ok(DayPlan {
            day,
            description: format!("{symbol}/{}.json", day.format("%Y-%m-%d")),
            bytes,
        })
    }

    fn fetch_day<'a>(&'a self, symbol: &'a str, day: NaiveDate) -> SourceFuture<'a, DayDownload> {
        Box::pin(async move {
            let path = self.path(symbol, day)?;
            let bytes = fs::read(&path)
                .map_err(|error| format!("fixture day missing at {}: {error}", path.display()))?;
            let bars: Vec<Bar> = serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: invalid fixture bars: {error}", path.display()))?;
            Ok(DayDownload {
                bars,
                bytes: bytes.len() as u64,
            })
        })
    }
}

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub symbol: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct ImportedDay {
    pub day: NaiveDate,
    pub bars: u64,
    pub bytes: u64,
    pub dataset_hash: String,
}

#[derive(Clone, Debug)]
pub struct ImportSummary {
    pub source: String,
    pub symbol: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub dry_run: bool,
    pub days_planned: usize,
    pub days_imported: usize,
    pub days_skipped: usize,
    pub bars: u64,
    pub bytes: u64,
    pub dataset_hash: Option<String>,
    pub plans: Vec<DayPlan>,
    pub imported: Vec<ImportedDay>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLogEntry {
    /// `day` for a committed day, `run` for the end-of-run summary.
    pub entry: String,
    pub source: String,
    pub venue: String,
    pub symbol: String,
    pub day: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub days: u64,
    pub bars: u64,
    pub bytes: u64,
    pub dataset_hash: String,
    pub at: i64,
}

struct RateLimiter {
    interval: Duration,
    last_start: Option<Instant>,
}

impl RateLimiter {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_start: None,
        }
    }

    async fn wait(&mut self) {
        if let Some(last) = self.last_start {
            let next = last + self.interval;
            let now = Instant::now();
            if next > now {
                tokio::time::sleep(next - now).await;
            }
        }
        self.last_start = Some(Instant::now());
    }
}

pub async fn import(
    store: &HistoryStore,
    source: &dyn HistorySource,
    options: &ImportOptions,
) -> Result<ImportSummary, String> {
    if options.from > options.to {
        return Err("`--from` must not be after `--to`".to_owned());
    }
    if options.symbol.trim().is_empty() {
        return Err("`--symbol` is required".to_owned());
    }
    let days = date_range(options.from, options.to)?;
    if !options.dry_run {
        // A process killed after a SQLite commit but before the manifest write
        // leaves a stale or missing manifest; every real import start heals it
        // from the files without touching data. Dry runs still touch nothing.
        store.reconcile_manifest().await?;
    }
    let already = store
        .imported_days(&options.symbol, source.kind(), options.from, options.to)
        .await?;
    let mut summary = ImportSummary {
        source: source.kind().to_owned(),
        symbol: options.symbol.clone(),
        from: options.from,
        to: options.to,
        dry_run: options.dry_run,
        days_planned: 0,
        days_imported: 0,
        days_skipped: 0,
        bars: 0,
        bytes: 0,
        dataset_hash: None,
        plans: Vec::new(),
        imported: Vec::new(),
    };

    if options.dry_run {
        for day in days {
            if already.contains(&day) {
                summary.days_skipped += 1;
                continue;
            }
            let plan = source.plan_day(&options.symbol, day)?;
            summary.bytes += plan.bytes;
            summary.plans.push(plan);
        }
        summary.days_planned = summary.plans.len();
        return Ok(summary);
    }

    let mut limiter = RateLimiter::new(source.request_interval());
    let imported_at = crate::now_seconds();
    let mut day_hashes = Vec::new();
    for day in days {
        if already.contains(&day) {
            summary.days_skipped += 1;
            continue;
        }
        limiter.wait().await;
        let Some(imported) =
            write_day(store, source, &options.symbol, day, imported_at, None).await?
        else {
            summary.days_skipped += 1;
            continue;
        };
        summary.days_imported += 1;
        summary.bars += imported.bars;
        summary.bytes += imported.bytes;
        day_hashes.push((day, imported.dataset_hash.clone()));
        summary.imported.push(imported);
    }

    if !summary.imported.is_empty() {
        let hash = aggregate_hash(&day_hashes);
        append_log(
            store.root(),
            &ImportLogEntry {
                entry: "run".to_owned(),
                source: source.kind().to_owned(),
                venue: source.venue().to_owned(),
                symbol: options.symbol.clone(),
                day: None,
                from: Some(options.from.format("%Y-%m-%d").to_string()),
                to: Some(options.to.format("%Y-%m-%d").to_string()),
                days: (summary.days_imported + summary.days_skipped) as u64,
                bars: summary.bars,
                bytes: summary.bytes,
                dataset_hash: hash.clone(),
                at: imported_at,
            },
        )?;
        summary.dataset_hash = Some(hash);
    }
    summary.days_planned = summary.days_imported;
    Ok(summary)
}

/// Fetch, write and log one day. The caller owns rate limiting and already-day
/// skipping; this is shared by the CLI importer and the 65.3a server jobs so
/// there is one writer path.
pub(crate) async fn write_day(
    store: &HistoryStore,
    source: &dyn HistorySource,
    symbol: &str,
    day: NaiveDate,
    imported_at: i64,
    budget: Option<(u64, u64)>,
) -> Result<Option<ImportedDay>, String> {
    let download = source.fetch_day(symbol, day).await?;
    if download.bars.is_empty() {
        return Ok(None);
    }
    let symbol_in_source = source.symbol_in_source(symbol);
    let batch_id = format!("{}:{}:{}", source.kind(), symbol, day.format("%Y-%m-%d"));
    let batch = NewBatch {
        source: source.kind(),
        venue: source.venue(),
        symbol_in_source: &symbol_in_source,
        price_side: source.price_side(),
        tf: source.timeframe(),
        batch_id: &batch_id,
        imported_at,
    };
    let written = match budget {
        Some((budget, planned)) => {
            store
                .write_batch_with_budget(
                    symbol,
                    day.year(),
                    &batch,
                    &download.bars,
                    oc_core::history::DatasetKind::LiveExtendable,
                    budget,
                    planned,
                )
                .await?
        }
        None => {
            store
                .write_batch(symbol, day.year(), &batch, &download.bars)
                .await?
        }
    };
    let bars = download.bars.len() as u64;
    append_log(
        store.root(),
        &ImportLogEntry {
            entry: "day".to_owned(),
            source: source.kind().to_owned(),
            venue: source.venue().to_owned(),
            symbol: symbol.to_owned(),
            day: Some(day.format("%Y-%m-%d").to_string()),
            from: None,
            to: None,
            days: 1,
            bars,
            bytes: download.bytes,
            dataset_hash: written.dataset_hash.clone(),
            at: imported_at,
        },
    )?;
    Ok(Some(ImportedDay {
        day,
        bars,
        bytes: download.bytes,
        dataset_hash: written.dataset_hash,
    }))
}

pub(crate) fn date_range(from: NaiveDate, to: NaiveDate) -> Result<Vec<NaiveDate>, String> {
    let mut days = Vec::new();
    let mut day = from;
    loop {
        days.push(day);
        if day == to {
            break;
        }
        day = day
            .succ_opt()
            .ok_or_else(|| format!("history date {day} has no next day"))?;
    }
    Ok(days)
}

fn aggregate_hash(day_hashes: &[(NaiveDate, String)]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"oc-history-import-v1");
    for (day, hash) in day_hashes {
        hasher.update(day.format("%Y-%m-%d").to_string().as_bytes());
        hasher.update(hash.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn append_log(root: &Path, entry: &ImportLogEntry) -> Result<(), String> {
    let path = root.join(IMPORT_LOG_FILE);
    let mut line = serde_json::to_vec(entry).map_err(|error| error.to_string())?;
    line.push(b'\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(&line)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    file.flush()
        .map_err(|error| format!("{}: {error}", path.display()))
}
