//! A deterministic market feed for the browser end-to-end run (docs/ROADMAP.md
//! → 54.2). It exists so CI can drive the real terminal against a real `ocd`
//! with no network: fixed bars, a sawtooth tick stream around 1.1000 and two
//! symbols. Off unless `OCD_FIXTURE_FEED=1`, and never on the box — the split
//! `index.html` check and the `fixture` kind both read the environment.

use chrono::Utc;

use crate::{
    oanda::{from_instrument, Candle, CandleRequest, Instrument, Symbol},
    pricing::{BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId},
};

/// `(venue name, display, display precision, tick size)`.
const INSTRUMENTS: &[(&str, &str, u32, f64)] = &[
    ("EUR_USD", "EUR/USD", 5, 0.000_01),
    ("GBP_USD", "GBP/USD", 5, 0.000_01),
];

/// Read at call time, so a test can stub it and the box can never list it by
/// accident.
pub fn enabled() -> bool {
    std::env::var("OCD_FIXTURE_FEED").is_ok_and(|value| value == "1")
}

fn instruments() -> Vec<Instrument> {
    INSTRUMENTS
        .iter()
        .map(|(name, display, precision, _tick)| Instrument {
            market_hours: None,
            name: (*name).to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: (*display).to_owned(),
            display_precision: *precision,
            quote_currency: String::new(),
            margin_rate: 0.02,
        })
        .collect()
}

/// One bar's close, deterministic in the bar's own index: a slow wave worth a
/// few pips, so a chart has shape and a horizontal alert can be crossed.
fn close_at(instrument: &str, bar: i64) -> f64 {
    let base = if instrument.starts_with("GBP") {
        1.270_0
    } else {
        1.100_0
    };
    base + 0.002_0 * (bar as f64 / 7.0).sin()
}

fn seconds(granularity: &str) -> i64 {
    match granularity {
        "S5" => 5,
        "S10" => 10,
        "S15" => 15,
        "S30" => 30,
        "M1" => 60,
        "M5" => 300,
        "M15" => 900,
        "M30" => 1_800,
        "H1" => 3_600,
        "H2" => 7_200,
        "H3" => 10_800,
        "H4" => 14_400,
        "H8" => 28_800,
        "D" => 86_400,
        "W" => 604_800,
        "M" => 2_592_000,
        _ => 60,
    }
}

/// Bars in `[from, to]`, aligned to the timeframe, oldest first. With no
/// bounds it ends now; a page backwards asks for both, and the count caps at
/// what the real adapter allows.
fn bars(request: &CandleRequest) -> Vec<Candle> {
    let Some(granularity) = crate::oanda::granularity(&request.timeframe) else {
        return Vec::new();
    };
    let step = seconds(granularity);
    let now = Utc::now().timestamp();
    let to = request
        .to_ms
        .map(|ms| ms.div_euclid(1_000))
        .unwrap_or(now)
        .div_euclid(step)
        * step;
    let limit = request.limit.unwrap_or(500).clamp(1, 5_000) as i64;
    let from = match request.from_ms {
        Some(ms) => ms.div_euclid(1_000).div_euclid(step) * step,
        None => to - (limit - 1) * step,
    };
    let first = from.max(to - (limit - 1) * step);
    let mut out = Vec::new();
    let mut previous = close_at(&request.instrument, first / step - 1);
    for bar in (first..=to).step_by(step as usize) {
        let close = close_at(&request.instrument, bar / step);
        let open = previous;
        out.push(Candle {
            time: bar,
            open,
            high: open.max(close) + 0.000_2,
            low: open.min(close) - 0.000_2,
            close,
            volume: 1,
        });
        previous = close;
    }
    out
}

/// The fixture: REST bars and a tick stream from the same object.
pub struct FixtureSource;

impl FixtureSource {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FixtureSource {
    fn default() -> Self {
        Self::new()
    }
}

impl MarketSource for FixtureSource {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }

    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
        Box::pin(async { Ok(instruments()) })
    }

    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
        instruments
            .iter()
            .map(|instrument| Symbol {
                id: from_instrument(&instrument.name),
                name: instrument.name.clone(),
                display_name: Some(instrument.display_name.clone()),
                category: "FOREX".to_owned(),
                contract_size: 100_000.0,
                tick_size: 0.000_01,
                tick_value: 0.1,
                margin_percent: 2.0,
                max_leverage: 50.0,
                commission: 0.0,
                swap_long: 0.0,
                swap_short: 0.0,
                trading_hours_start: None,
                trading_hours_end: None,
                is_active: true,
                source: "oanda".to_owned(),
                market: "fx".to_owned(),
                rollover_anchor: oc_core::stepper::Anchor::CalendarDay,
                lot_step: 0.0,
                min_lot: 0.0,
                max_lot: 0.0,
                min_stop: 0.0,
            })
            .collect()
    }

    fn candles(&self, request: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
        Box::pin(async move { Ok(bars(&request)) })
    }

    fn stream(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        self.connect(symbols)
    }
}

impl PriceSource for FixtureSource {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }

    fn name(&self) -> &'static str {
        "fixture"
    }

    /// A sawtooth across six pips, so every level in the middle is crossed
    /// within a second or two. The line is the same one `parse` reads.
    fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        Box::pin(async move {
            if instruments.is_empty() {
                return Err("the fixture stream needs at least one instrument".to_owned());
            }
            let (sender, receiver) = tokio::sync::mpsc::channel(64);
            tokio::spawn(async move {
                let mut step: i64 = 0;
                loop {
                    let pips = (step % 12 - 6) as f64;
                    let now = Utc::now().timestamp();
                    for instrument in &instruments {
                        let base = if instrument.starts_with("GBP") {
                            1.270_0
                        } else {
                            1.100_0
                        };
                        let mid = base + pips * 0.000_1;
                        let line = format!(
                            "{instrument} {:.5} {:.5} {now}",
                            mid - 0.000_1,
                            mid + 0.000_1
                        );
                        if sender.send(Ok(line)).await.is_err() {
                            return;
                        }
                    }
                    step += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
            Ok(receiver)
        })
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        let mut parts = line.split_whitespace();
        let instrument = parts.next()?.to_owned();
        let bid = parts.next()?.parse::<f64>().ok()?;
        let ask = parts.next()?.parse::<f64>().ok()?;
        let ts = parts.next()?.parse::<i64>().ok()?;
        Some(Tick {
            instrument,
            bid,
            ask,
            ts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oanda::TIMEFRAMES;

    #[test]
    fn bars_are_aligned_oldest_first_and_capped() {
        let request = CandleRequest {
            instrument: "EUR_USD".to_owned(),
            timeframe: "5m".to_owned(),
            limit: Some(50),
            from_ms: Some(1_700_000_000_000),
            to_ms: Some(1_700_086_400_000),
        };
        let candles = bars(&request);
        assert!(candles.len() <= 50, "{}", candles.len());
        assert!(candles.windows(2).all(|pair| pair[0].time < pair[1].time));
        assert!(candles.iter().all(|candle| candle.time % 300 == 0));
        assert!(candles.iter().all(|candle| candle.high >= candle.close));
        assert!(candles.iter().all(|candle| candle.low <= candle.close));
        // The same window twice is the same bars: a reload draws the chart.
        assert_eq!(candles, bars(&request));
    }

    #[test]
    fn an_unknown_timeframe_is_empty_not_a_panic() {
        let request = CandleRequest {
            instrument: "EUR_USD".to_owned(),
            timeframe: "nope".to_owned(),
            limit: None,
            from_ms: None,
            to_ms: None,
        };
        assert!(bars(&request).is_empty());
    }

    #[test]
    fn the_fixture_offers_a_crypto_pair_for_the_paper_ticket() {
        let symbols = FixtureSource::new().symbols(&instruments());
        let crypto = symbols
            .iter()
            .find(|symbol| symbol.id == "BTCUSD")
            .expect("BTCUSD is listed for the paper ticket");
        assert_eq!(crypto.category, "CRYPTO");
    }

    #[test]
    fn the_stream_line_parses_back_into_a_tick() {
        let source = FixtureSource::new();
        let tick = source
            .parse("EUR_USD 1.09990 1.10010 700000000")
            .expect("tick");
        assert_eq!(tick.instrument, "EUR_USD");
        assert!(tick.bid < tick.ask);
        assert_eq!(tick.ts, 700_000_000);
    }

    #[test]
    fn every_offered_timeframe_has_a_step() {
        for (id, name) in TIMEFRAMES {
            let granularity = crate::oanda::granularity(id).expect(id);
            assert!(seconds(granularity) > 0, "{name}");
        }
    }
}
