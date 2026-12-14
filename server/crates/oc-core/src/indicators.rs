//! Indicator accelerators (docs/ROADMAP.md → 56.7).
//!
//! The engine may compute an indicator in Rust instead of running the chart's
//! JavaScript, but only for an indicator named here whose output the fixture
//! `server/fixtures/indicators/cases.json` has already verified against
//! `src/lib/indicators.ts`. `accelerator` is that whitelist: an unknown id
//! returns `None` and the caller runs the JS in the sandbox instead. Adding an
//! accelerator without a fixture case would therefore change nothing, which is
//! the point.
//!
//! Columns are aligned with the input bars: NaN through the warm-up, one value
//! per bar after it, exactly like the JS column the fixture stores (`null`).

use crate::stats::Bar;

/// The comparison the fixture test enforces. Stated once so a failure message
/// and the docs cannot drift.
pub const TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indicator {
    Sma,
    Ema,
    Rsi,
    Atr,
    Macd,
    Bollinger,
    Stochastic,
    Vwap,
}

/// Parameters as the indicator's own settings, not a fixed signature.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub period: usize,
    pub fast: usize,
    pub slow: usize,
    pub signal: usize,
    pub k: usize,
    pub d: usize,
    pub std_dev: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            period: 20,
            fast: 12,
            slow: 26,
            signal: 9,
            k: 14,
            d: 3,
            std_dev: 2.0,
        }
    }
}

impl Params {
    /// The periods an indicator actually reads, with its own defaults filled in.
    fn for_indicator(self, kind: Indicator) -> Params {
        match kind {
            Indicator::Sma | Indicator::Ema | Indicator::Bollinger => Params {
                period: self.period,
                std_dev: self.std_dev,
                ..self
            },
            Indicator::Rsi | Indicator::Atr => self,
            Indicator::Macd => self,
            Indicator::Stochastic => Params {
                k: self.k,
                d: self.d,
                ..self
            },
            Indicator::Vwap => self,
        }
    }
}

impl Indicator {
    /// Exact id: `MACD` is accelerated, `macd-2` is not.
    pub fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "SMA" => Indicator::Sma,
            "EMA" => Indicator::Ema,
            "RSI" => Indicator::Rsi,
            "ATR" => Indicator::Atr,
            "MACD" => Indicator::Macd,
            "BOLLINGER" => Indicator::Bollinger,
            "STOCHASTIC" => Indicator::Stochastic,
            "VWAP" => Indicator::Vwap,
            _ => return None,
        })
    }

    /// The series this indicator returns, in `compute` order.
    pub fn outputs(self) -> &'static [&'static str] {
        match self {
            Indicator::Sma => &["sma"],
            Indicator::Ema => &["ema"],
            Indicator::Rsi => &["rsi"],
            Indicator::Atr => &["atr"],
            Indicator::Macd => &["macd", "signal", "histogram"],
            Indicator::Bollinger => &["upper", "middle", "lower"],
            Indicator::Stochastic => &["k", "d"],
            Indicator::Vwap => &["vwap"],
        }
    }
}

/// `Some` only for an indicator with a fixture-verified accelerator.
pub fn accelerator(id: &str) -> Option<Indicator> {
    Indicator::parse(id)
}

/// Every accelerated indicator, for the docs and the fixture test.
pub fn accelerated() -> &'static [Indicator] {
    &[
        Indicator::Sma,
        Indicator::Ema,
        Indicator::Rsi,
        Indicator::Atr,
        Indicator::Macd,
        Indicator::Bollinger,
        Indicator::Stochastic,
        Indicator::Vwap,
    ]
}

/// One column per output of `kind`, each `bars.len()` long, NaN in the warm-up.
pub fn compute(kind: Indicator, bars: &[Bar], params: Params) -> Vec<Vec<f64>> {
    let p = params.for_indicator(kind);
    match kind {
        Indicator::Sma => vec![sma(bars, p.period)],
        Indicator::Ema => vec![ema(bars, p.period)],
        Indicator::Rsi => vec![rsi(bars, p.period)],
        Indicator::Atr => vec![atr(bars, p.period)],
        Indicator::Macd => {
            let (macd, signal, histogram) = macd(bars, p.fast, p.slow, p.signal);
            vec![macd, signal, histogram]
        }
        Indicator::Bollinger => {
            let (upper, middle, lower) = bollinger(bars, p.period, p.std_dev);
            vec![upper, middle, lower]
        }
        Indicator::Stochastic => {
            let (k, d) = stochastic(bars, p.k, p.d);
            vec![k, d]
        }
        Indicator::Vwap => vec![vwap(bars)],
    }
}

const NAN: f64 = f64::NAN;

fn filled(len: usize) -> Vec<f64> {
    vec![NAN; len]
}

/// A period unusable by the JS (`0`, negative, fractional below 1) is `None`.
fn valid_period(value: usize) -> Option<usize> {
    (value >= 1).then_some(value)
}

pub fn sma(bars: &[Bar], period: usize) -> Vec<f64> {
    let mut out = filled(bars.len());
    let Some(p) = valid_period(period) else {
        return out;
    };
    if bars.len() < p {
        return out;
    }
    let mut sum: f64 = bars[..p].iter().map(|b| b.close).sum();
    out[p - 1] = sum / p as f64;
    for i in p..bars.len() {
        sum += bars[i].close - bars[i - p].close;
        out[i] = sum / p as f64;
    }
    out
}

pub fn ema(bars: &[Bar], period: usize) -> Vec<f64> {
    let mut out = filled(bars.len());
    let Some(p) = valid_period(period) else {
        return out;
    };
    if bars.len() < p {
        return out;
    }
    let k = 2.0 / (p as f64 + 1.0);
    let mut prev: f64 = bars[..p].iter().map(|b| b.close).sum::<f64>() / p as f64;
    out[p - 1] = prev;
    for i in p..bars.len() {
        prev = bars[i].close * k + prev * (1.0 - k);
        out[i] = prev;
    }
    out
}

fn rsi_from(avg_gain: f64, avg_loss: f64) -> f64 {
    if avg_loss == 0.0 {
        return if avg_gain == 0.0 { 50.0 } else { 100.0 };
    }
    100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
}

pub fn rsi(bars: &[Bar], period: usize) -> Vec<f64> {
    let mut out = filled(bars.len());
    let Some(p) = valid_period(period) else {
        return out;
    };
    if bars.len() < p + 1 {
        return out;
    }
    let mut avg_gain = 0.0;
    let mut avg_loss = 0.0;
    for i in 1..=p {
        let change = bars[i].close - bars[i - 1].close;
        if change > 0.0 {
            avg_gain += change;
        } else {
            avg_loss += change.abs();
        }
    }
    avg_gain /= p as f64;
    avg_loss /= p as f64;
    out[p] = rsi_from(avg_gain, avg_loss);
    let pf = p as f64;
    for i in p + 1..bars.len() {
        let change = bars[i].close - bars[i - 1].close;
        let gain = if change > 0.0 { change } else { 0.0 };
        let loss = if change < 0.0 { change.abs() } else { 0.0 };
        avg_gain = (avg_gain * (pf - 1.0) + gain) / pf;
        avg_loss = (avg_loss * (pf - 1.0) + loss) / pf;
        out[i] = rsi_from(avg_gain, avg_loss);
    }
    out
}

pub fn atr(bars: &[Bar], period: usize) -> Vec<f64> {
    let mut out = filled(bars.len());
    let Some(p) = valid_period(period) else {
        return out;
    };
    if bars.len() < p + 1 {
        return out;
    }
    let mut trs = Vec::with_capacity(bars.len() - 1);
    for i in 1..bars.len() {
        trs.push(
            (bars[i].high - bars[i].low)
                .max((bars[i].high - bars[i - 1].close).abs())
                .max((bars[i].low - bars[i - 1].close).abs()),
        );
    }
    let mut prev: f64 = trs[..p].iter().sum::<f64>() / p as f64;
    out[p] = prev;
    let pf = p as f64;
    for i in p..trs.len() {
        prev = (prev * (pf - 1.0) + trs[i]) / pf;
        out[i + 1] = prev;
    }
    out
}

pub fn macd(
    bars: &[Bar],
    fast: usize,
    slow: usize,
    signal: usize,
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let macd_line = filled(bars.len());
    let signal_line = filled(bars.len());
    let histogram = filled(bars.len());
    let (Some(fast), Some(slow), Some(signal)) =
        (valid_period(fast), valid_period(slow), valid_period(signal))
    else {
        return (macd_line, signal_line, histogram);
    };
    let fast_ema = ema(bars, fast);
    let slow_ema = ema(bars, slow);

    // The JS aligns by time; same bars give the same index alignment.
    let mut macd_line = filled(bars.len());
    for i in 0..bars.len() {
        if fast_ema[i].is_finite() && slow_ema[i].is_finite() {
            macd_line[i] = fast_ema[i] - slow_ema[i];
        }
    }

    let first = macd_line.iter().position(|v| v.is_finite());
    let mut signal_line = filled(bars.len());
    let mut histogram = filled(bars.len());
    let Some(first) = first else {
        return (macd_line, signal_line, histogram);
    };
    if bars.len() - first < signal {
        return (macd_line, signal_line, histogram);
    }
    let k = 2.0 / (signal as f64 + 1.0);
    let mut prev: f64 = macd_line[first..first + signal].iter().sum::<f64>() / signal as f64;
    let signal_start = first + signal - 1;
    signal_line[signal_start] = prev;
    histogram[signal_start] = macd_line[signal_start] - prev;
    for i in signal_start + 1..bars.len() {
        prev = macd_line[i] * k + prev * (1.0 - k);
        signal_line[i] = prev;
        histogram[i] = macd_line[i] - prev;
    }
    (macd_line, signal_line, histogram)
}

pub fn bollinger(bars: &[Bar], period: usize, multiplier: f64) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut upper = filled(bars.len());
    let mut middle = filled(bars.len());
    let mut lower = filled(bars.len());
    let Some(p) = valid_period(period) else {
        return (upper, middle, lower);
    };
    if bars.len() < p {
        return (upper, middle, lower);
    }
    for i in p - 1..bars.len() {
        let window = &bars[i + 1 - p..=i];
        let mean = window.iter().map(|b| b.close).sum::<f64>() / p as f64;
        let variance = window
            .iter()
            .map(|b| (b.close - mean) * (b.close - mean))
            .sum::<f64>()
            / p as f64;
        let std_dev = variance.sqrt();
        middle[i] = mean;
        upper[i] = mean + multiplier * std_dev;
        lower[i] = mean - multiplier * std_dev;
    }
    (upper, middle, lower)
}

pub fn stochastic(bars: &[Bar], k: usize, d: usize) -> (Vec<f64>, Vec<f64>) {
    let mut k_line = filled(bars.len());
    let mut d_line = filled(bars.len());
    let (Some(k), Some(d)) = (valid_period(k), valid_period(d)) else {
        return (k_line, d_line);
    };
    if bars.len() < k {
        return (k_line, d_line);
    }
    for i in k - 1..bars.len() {
        let window = &bars[i + 1 - k..=i];
        let mut highest = f64::NEG_INFINITY;
        let mut lowest = f64::INFINITY;
        for bar in window {
            if bar.high > highest {
                highest = bar.high;
            }
            if bar.low < lowest {
                lowest = bar.low;
            }
        }
        let range = highest - lowest;
        k_line[i] = if range == 0.0 {
            50.0
        } else {
            (bars[i].close - lowest) / range * 100.0
        };
    }
    let first = k - 1;
    if bars.len() - first < d {
        return (k_line, d_line);
    }
    let d_start = first + d - 1;
    let mut sum: f64 = k_line[first..first + d].iter().sum();
    d_line[d_start] = sum / d as f64;
    for i in d_start + 1..bars.len() {
        sum += k_line[i] - k_line[i - d];
        d_line[i] = sum / d as f64;
    }
    (k_line, d_line)
}

pub fn vwap(bars: &[Bar]) -> Vec<f64> {
    let mut out = filled(bars.len());
    let mut cum_vol_price = 0.0;
    let mut cum_vol = 0.0;
    for (i, bar) in bars.iter().enumerate() {
        let typical = (bar.high + bar.low + bar.close) / 3.0;
        let vol = if bar.volume.is_finite() && bar.volume > 0.0 {
            bar.volume
        } else {
            0.0
        };
        cum_vol_price += typical * vol;
        cum_vol += vol;
        out[i] = if cum_vol > 0.0 {
            cum_vol_price / cum_vol
        } else {
            typical
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<Bar>, Vec<serde_json::Value>) {
        let raw = include_str!("../../../fixtures/indicators/cases.json");
        let parsed: serde_json::Value = serde_json::from_str(raw).expect("fixture json");
        let bars = parsed["bars"]
            .as_array()
            .expect("bars")
            .iter()
            .map(|bar| Bar {
                time: bar["time"].as_i64().unwrap_or_default(),
                open: bar["open"].as_f64().unwrap_or(0.0),
                high: bar["high"].as_f64().unwrap_or(0.0),
                low: bar["low"].as_f64().unwrap_or(0.0),
                close: bar["close"].as_f64().unwrap_or(0.0),
                volume: bar["volume"].as_f64().unwrap_or(0.0),
            })
            .collect();
        (bars, parsed["cases"].as_array().expect("cases").clone())
    }

    fn params(case: &serde_json::Value) -> Params {
        let p = &case["params"];
        let mut out = Params::default();
        if let Some(v) = p["period"].as_u64() {
            out.period = v as usize;
        }
        if let Some(v) = p["fast"].as_u64() {
            out.fast = v as usize;
        }
        if let Some(v) = p["slow"].as_u64() {
            out.slow = v as usize;
        }
        if let Some(v) = p["signal"].as_u64() {
            out.signal = v as usize;
        }
        if let Some(v) = p["k"].as_u64() {
            out.k = v as usize;
        }
        if let Some(v) = p["d"].as_u64() {
            out.d = v as usize;
        }
        if let Some(v) = p["stdDev"].as_f64() {
            out.std_dev = v;
        }
        out
    }

    /// The promise of the whitelist: this accelerator is indistinguishable from
    /// the JS on the shared fixture, to `TOLERANCE`.
    #[test]
    fn every_accelerator_matches_the_js_column() {
        let (bars, cases) = fixture();
        let mut checked = 0;
        for case in &cases {
            let id = case["id"].as_str().expect("id");
            let kind = accelerator(id).unwrap_or_else(|| panic!("{id} has no accelerator"));
            let columns = compute(kind, &bars, params(case));
            assert_eq!(columns.len(), kind.outputs().len(), "{id} column count");
            for (column, name) in columns.iter().zip(kind.outputs()) {
                let expected = case["series"][name]
                    .as_array()
                    .unwrap_or_else(|| panic!("{id}.{name}"));
                assert_eq!(expected.len(), bars.len(), "{id}.{name} length");
                for (index, (got, want)) in column.iter().zip(expected).enumerate() {
                    if want.is_null() {
                        assert!(
                            got.is_nan(),
                            "{id}.{name}[{index}] should be NaN, got {got}"
                        );
                        continue;
                    }
                    let want = want.as_f64().expect("number");
                    assert!(
                        (got - want).abs() <= TOLERANCE,
                        "{id}.{name}[{index}]: got {got}, want {want}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(
            checked > 1_000,
            "fixture too small to mean anything: {checked}"
        );
    }

    #[test]
    fn an_unknown_id_is_not_accelerated() {
        for id in ["", "sma", "SMA2", "MACD-12-26-9", "RSI_14"] {
            assert!(accelerator(id).is_none(), "{id} must fall back to JS");
        }
        assert_eq!(accelerated().len(), 8);
    }

    #[test]
    fn an_unusable_period_yields_an_empty_column_not_a_panic() {
        let (bars, _) = fixture();
        assert!(sma(&bars, 0).iter().all(|v| v.is_nan()));
        assert!(ema(&bars, 500).iter().all(|v| v.is_nan()));
        assert!(rsi(&bars, 0).iter().all(|v| v.is_nan()));
        assert!(stochastic(&bars, 14, 0).1.iter().all(|v| v.is_nan()));
    }
}
