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
use oc_core::history::{compose_history, fold_m1, SeamOptions};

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
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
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
    let history_m1 = store
        .read_m1(&symbol, &source, request.from, request.to)
        .await
        .map_err(|error| ReadError::code("internal", error))?;
    let history_bars = convert(history_m1);
    let mut sources = vec![source.clone()];

    if request.mode == ReadMode::Composite {
        let archive = archive.ok_or_else(|| {
            ReadError::code(
                "live_unavailable",
                "composite mode needs the live archive; none is configured",
            )
        })?;
        let (live_source, live_symbol) = {
            let (source, symbol) = crate::archive::split_id(&symbol);
            (source.to_owned(), symbol.to_owned())
        };
        let live_candles = archive
            .read(
                &live_source,
                &live_symbol,
                request.from,
                request.to,
                crate::archive::Timeframe::M1,
            )
            .await
            .map_err(|error| ReadError::code("internal", error.to_string()))?;
        if live_candles.is_empty() {
            return Err(ReadError::code(
                "live_unavailable",
                format!("the live archive has no bars for {symbol}"),
            ));
        }
        let live_bars: Vec<ReadBar> = live_candles
            .into_iter()
            .map(|bar| ReadBar {
                time: bar.time,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
            })
            .collect();
        let ranges = archive
            .ranges(&live_source, &live_symbol)
            .await
            .map_err(|error| ReadError::code("internal", error.to_string()))?;
        let seam_time = ranges
            .iter()
            .filter(|(start, end)| *end > request.from && *start < request.to)
            .max_by_key(|(_, end)| *end)
            .map(|(start, _)| (*start).max(request.from))
            .unwrap_or_else(|| live_bars[0].time);
        let composed = compose_history(
            &history_bars,
            &live_bars,
            seam_time,
            request.adjust,
            &SeamOptions::default(),
        );
        let seam = Some(SeamInfo {
            time: composed.measurement.seam_time,
            median_offset: composed.measurement.median_offset,
            p95_offset: composed.measurement.p95_offset,
            overlap_seconds: composed.measurement.overlap_seconds,
            samples: composed.measurement.samples,
            adjusted: composed.measurement.adjusted,
            warning: composed.measurement.warning,
        });
        if !sources.contains(&live_source) {
            sources.push(live_source);
        }
        let bars = fold_m1(composed.bars, timeframe.seconds());
        let dataset_hash = result_hash(
            &symbol,
            timeframe.name(),
            request.mode,
            kind,
            &sources,
            &seam,
            &bars,
        );
        return Ok(HistoryReadResult {
            symbol,
            tf: timeframe.name().to_owned(),
            mode: request.mode,
            kind,
            sources,
            bars,
            seam,
            dataset_hash,
        });
    }

    let bars = fold_m1(history_bars, timeframe.seconds());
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
