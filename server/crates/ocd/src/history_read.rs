//! One reader for the history store and the live archive (docs/ROADMAP.md →
//! 65.7a, 65.7, 65.11). Dataset kinds, folding and seam arithmetic live in
//! `oc_core::history`; this module reads SQLite files and the live archive and
//! wires the result.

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

fn live_bars(candles: Vec<crate::archive::Candle>) -> Vec<ReadBar> {
    candles
        .into_iter()
        .map(|bar| ReadBar {
            time: bar.time,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume: bar.volume,
        })
        .collect()
}

async fn read_single_range(
    store: &HistoryStore,
    archive: Option<&Archive>,
    symbol: &str,
    requested_source: Option<&str>,
    from: i64,
    to: i64,
) -> Result<(String, DatasetKind, Vec<ReadBar>, bool), ReadError> {
    let series = store
        .list_series()
        .await
        .map_err(|error| ReadError::code("internal", error))?;
    if let Some(series) = series
        .into_iter()
        .find(|series| series.symbol.eq_ignore_ascii_case(symbol))
    {
        let source =
            match requested_source {
                Some(source) => {
                    if !series.sources.iter().any(|known| known == source) {
                        return Err(ReadError::bad(format!(
                            "history source {source:?} has no data for {}",
                            series.symbol
                        )));
                    }
                    source.to_owned()
                }
                None => series.sources.first().cloned().ok_or_else(|| {
                    ReadError::bad(format!("history series {symbol} has no sources"))
                })?,
            };
        let source_kind = store
            .source_kind(&series.symbol, &source)
            .await
            .map_err(|error| ReadError::code("internal", error))?
            .unwrap_or(series.kind);
        let kind = if series.kind == DatasetKind::BacktestOnly
            || source_kind == DatasetKind::BacktestOnly
        {
            DatasetKind::BacktestOnly
        } else {
            DatasetKind::LiveExtendable
        };
        let m1 = store
            .read_m1(&series.symbol, &source, from, to)
            .await
            .map_err(|error| ReadError::code("internal", error))?;
        return Ok((source, kind, convert(m1), true));
    }
    let Some(archive) = archive else {
        return Err(ReadError::code(
            "unknown_symbol",
            format!("no history series for {symbol:?}"),
        ));
    };
    let (source, native) = crate::archive::split_id(symbol);
    let (source, native) = (source.to_owned(), native.to_owned());
    let candles = archive
        .read(&source, &native, from, to, crate::archive::Timeframe::M1)
        .await
        .map_err(|error| ReadError::code("internal", error.to_string()))?;
    Ok((
        source,
        DatasetKind::LiveExtendable,
        live_bars(candles),
        false,
    ))
}

/// M1 bars of one window used by statistics: through the same single-source
/// history_read selection, with the optional bar immediately before the
/// window for true-range continuity.
pub async fn read_m1_window(
    store: &HistoryStore,
    archive: Option<&Archive>,
    symbol: &str,
    from: i64,
    to: i64,
    with_previous: bool,
) -> Result<Vec<ReadBar>, ReadError> {
    let (source, _kind, mut bars, from_history) =
        read_single_range(store, archive, symbol, None, from, to).await?;
    if with_previous {
        let previous = if from_history {
            store
                .read_previous_m1(symbol, &source, from)
                .await
                .map_err(|error| ReadError::code("internal", error))?
                .map(|bar| ReadBar {
                    time: bar.ts,
                    open: bar.o,
                    high: bar.h,
                    low: bar.l,
                    close: bar.c,
                    volume: bar.v,
                })
        } else if let Some(archive) = archive {
            let (live_source, native) = crate::archive::split_id(symbol);
            let tick_size = archive
                .tick_size(live_source, native)
                .await
                .map_err(|error| ReadError::code("internal", error.to_string()))?;
            let raw = archive
                .read_tick_before(live_source, native, from)
                .await
                .map_err(|error| ReadError::code("internal", error.to_string()))?;
            raw.map(|row| {
                let scale = 10_f64.powi(tick_decimals(&tick_size) as i32);
                ReadBar {
                    time: row.ts,
                    open: row.open as f64 / scale,
                    high: row.high as f64 / scale,
                    low: row.low as f64 / scale,
                    close: row.close as f64 / scale,
                    volume: row.volume,
                }
            })
        } else {
            None
        };
        if let Some(previous) = previous {
            bars.insert(0, previous);
        }
    }
    Ok(bars)
}

fn tick_decimals(tick_size: &str) -> u32 {
    if let Some(exponent) = tick_size
        .split_once(['e', 'E'])
        .and_then(|(_, tail)| tail.parse::<i32>().ok())
    {
        return if exponent < 0 { (-exponent) as u32 } else { 0 };
    }
    let Some((_, fraction)) = tick_size.split_once('.') else {
        return 0;
    };
    fraction.trim_end_matches('0').len() as u32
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
    let (source, kind, history_bars, from_history) = read_single_range(
        store,
        archive,
        &request.symbol,
        request.source.as_deref(),
        request.from,
        request.to,
    )
    .await?;
    let symbol = request.symbol.clone();
    if request.mode == ReadMode::Composite && kind == DatasetKind::BacktestOnly {
        return Err(ReadError::code(
            "backtest_only",
            "composite mode is not available for a backtest_only history series; use single mode",
        ));
    }
    let mut sources = vec![source.clone()];

    if request.mode == ReadMode::Composite {
        if !from_history {
            return Err(ReadError::code(
                "unknown_symbol",
                format!("composite mode needs a history series for {symbol}"),
            ));
        }
        let archive = archive.ok_or_else(|| {
            ReadError::code(
                "live_unavailable",
                "composite mode needs the live archive; none is configured",
            )
        })?;
        let (live_source, live_symbol) = {
            let (source, live_symbol) = crate::archive::split_id(&symbol);
            (source.to_owned(), live_symbol.to_owned())
        };
        let ranges = archive
            .ranges(&live_source, &live_symbol)
            .await
            .map_err(|error| ReadError::code("internal", error.to_string()))?;
        let Some(primary) = ranges
            .iter()
            .copied()
            .max_by_key(|(start, end)| (*end, *start))
        else {
            return Err(ReadError::code(
                "live_incomplete",
                format!("the live archive has no complete range for {symbol}"),
            ));
        };
        let seam_time = primary.0;
        let options = SeamOptions::default();
        let overlap_end = seam_time
            .saturating_add(options.max_overlap_seconds)
            .min(primary.1);
        let overlap_history = if overlap_end > seam_time {
            store
                .read_m1(&symbol, &source, seam_time, overlap_end)
                .await
                .map_err(|error| ReadError::code("internal", error))?
        } else {
            Vec::new()
        };
        let overlap_live = if overlap_end > seam_time {
            let candles = archive
                .read(
                    &live_source,
                    &live_symbol,
                    seam_time,
                    overlap_end,
                    crate::archive::Timeframe::M1,
                )
                .await
                .map_err(|error| ReadError::code("internal", error.to_string()))?;
            live_bars(candles)
        } else {
            Vec::new()
        };
        let measurement = compose_history(
            &convert(overlap_history),
            &overlap_live,
            seam_time,
            request.adjust,
            &options,
        )
        .measurement;
        let mut bars = Vec::new();
        if request.from < seam_time {
            let end = request.to.min(seam_time);
            if end > request.from {
                let mut older = convert(
                    store
                        .read_m1(&symbol, &source, request.from, end)
                        .await
                        .map_err(|error| ReadError::code("internal", error))?,
                );
                if measurement.adjusted {
                    let delta = -measurement.median_offset;
                    for bar in &mut older {
                        bar.open += delta;
                        bar.high += delta;
                        bar.low += delta;
                        bar.close += delta;
                    }
                }
                bars.extend(older);
            }
        }
        let live_from = request.from.max(seam_time);
        if live_from < request.to {
            for (start, end) in &ranges {
                let from = live_from.max(*start);
                let to = request.to.min(*end);
                if from < to {
                    let candles = archive
                        .read(
                            &live_source,
                            &live_symbol,
                            from,
                            to,
                            crate::archive::Timeframe::M1,
                        )
                        .await
                        .map_err(|error| ReadError::code("internal", error.to_string()))?;
                    bars.extend(live_bars(candles));
                }
            }
        }
        bars.sort_by_key(|bar| bar.time);
        bars.dedup_by_key(|bar| bar.time);
        let mut warning = measurement.warning;
        if warning.is_none() && request.to > primary.1 {
            warning = Some(format!(
                "the live archive is complete only through {} s; newer live bars may be missing",
                primary.1
            ));
        }
        let seam = Some(SeamInfo {
            time: measurement.seam_time,
            median_offset: measurement.median_offset,
            p95_offset: measurement.p95_offset,
            overlap_seconds: measurement.overlap_seconds,
            samples: measurement.samples,
            adjusted: measurement.adjusted,
            warning,
        });
        if !sources.contains(&live_source) {
            sources.push(live_source);
        }
        let bars = fold_m1(bars, timeframe.seconds());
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

    if !from_history && history_bars.is_empty() {
        return Err(ReadError::code(
            "unknown_symbol",
            format!("no history or live archive bars for {symbol:?}"),
        ));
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
