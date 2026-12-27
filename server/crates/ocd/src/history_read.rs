//! One reader for the history store and the live archive (docs/ROADMAP.md →
//! 65.7a, 65.7). Dataset kinds and timeframe folding live in `oc_core::history`;
//! this module reads SQLite files and the live archive and wires the result.

use serde::Serialize;
use serde_json::json;

use crate::{
    archive::Archive,
    experiments::sha256_hex,
    history::{Bar, DatasetKind, HistoryStore, ReadBar, Timeframe},
};
use oc_core::history::fold_m1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadMode {
    Single,
    Composite,
}

impl ReadMode {
    pub fn parse(value: Option<&str>) -> Result<Self, ReadError> {
        match value
            .unwrap_or("single")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "single" => Ok(Self::Single),
            "composite" => Ok(Self::Composite),
            other => Err(ReadError::bad(format!(
                "unknown history mode {other:?}; expected single or composite"
            ))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReadRequest {
    pub symbol: String,
    pub timeframe: String,
    pub from: i64,
    pub to: i64,
    pub mode: ReadMode,
    pub adjust: bool,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SeamInfo {
    pub time: i64,
    pub median_offset: f64,
    pub p95_offset: f64,
    pub overlap_seconds: i64,
    pub samples: usize,
    pub adjusted: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HistoryReadResult {
    pub symbol: String,
    pub tf: String,
    pub mode: ReadMode,
    pub kind: DatasetKind,
    pub sources: Vec<String>,
    pub bars: Vec<ReadBar>,
    pub seam: Option<SeamInfo>,
    pub dataset_hash: String,
}

#[derive(Clone, Debug)]
pub struct ReadError {
    pub code: &'static str,
    pub message: String,
}

impl ReadError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self {
            code: "bad_request",
            message: message.into(),
        }
    }
    pub fn code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn convert(bars: Vec<Bar>) -> Vec<ReadBar> {
    bars.into_iter()
        .map(|bar| ReadBar {
            time: bar.ts,
            open: bar.o,
            high: bar.h,
            low: bar.l,
            close: bar.c,
            volume: bar.v,
        })
        .collect()
}

fn result_hash(
    symbol: &str,
    tf: &str,
    mode: ReadMode,
    kind: DatasetKind,
    sources: &[String],
    seam: &Option<SeamInfo>,
    bars: &[ReadBar],
) -> String {
    let value = json!({
        "version": 1,
        "symbol": symbol,
        "tf": tf,
        "mode": mode,
        "kind": kind.as_str(),
        "sources": sources,
        "seam": seam,
        "bars": bars,
    });
    sha256_hex(&serde_json::to_vec(&value).unwrap_or_default())
}

pub async fn history_read(
    store: &HistoryStore,
    archive: Option<&Archive>,
    request: &ReadRequest,
) -> Result<HistoryReadResult, ReadError> {
    let timeframe = Timeframe::parse(&request.timeframe).map_err(ReadError::bad)?;
    if request.to <= request.from {
        return Err(ReadError::bad("`to` must be after `from`"));
    }
    let series = store
        .list_series()
        .await
        .map_err(|error| ReadError::code("internal", error))?;
    let series = series
        .into_iter()
        .find(|series| series.symbol.eq_ignore_ascii_case(&request.symbol))
        .ok_or_else(|| {
            ReadError::code(
                "unknown_symbol",
                format!("no history series for {:?}", request.symbol),
            )
        })?;
    let symbol = series.symbol.clone();
    let source = match request.source.as_deref() {
        Some(source) => {
            if !series.sources.iter().any(|known| known == source) {
                return Err(ReadError::bad(format!(
                    "history source {source:?} has no data for {symbol}"
                )));
            }
            source.to_owned()
        }
        None => series
            .sources
            .first()
            .cloned()
            .ok_or_else(|| ReadError::bad(format!("history series {symbol} has no sources")))?,
    };
    let kind = store
        .source_kind(&symbol, &source)
        .await
        .map_err(|error| ReadError::code("internal", error))?
        .unwrap_or(series.kind);
    if request.mode == ReadMode::Composite && kind == DatasetKind::BacktestOnly {
        return Err(ReadError::code(
            "backtest_only",
            "composite mode is not available for a backtest_only history series; use single mode",
        ));
    }
    if request.mode == ReadMode::Composite {
        let _ = archive;
        return Err(ReadError::code(
            "composite_unavailable",
            "composite mode requires the live archive seam",
        ));
    }

    let m1 = store
        .read_m1(&symbol, &source, request.from, request.to)
        .await
        .map_err(|error| ReadError::code("internal", error))?;
    let bars = fold_m1(convert(m1), timeframe.seconds());
    let sources = vec![source];
    let seam = None;
    let dataset_hash = result_hash(
        &symbol,
        timeframe.name(),
        request.mode,
        kind,
        &sources,
        &seam,
        &bars,
    );
    Ok(HistoryReadResult {
        symbol,
        tf: timeframe.name().to_owned(),
        mode: request.mode,
        kind,
        sources,
        bars,
        seam,
        dataset_hash,
    })
}
