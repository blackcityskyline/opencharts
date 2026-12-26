//! Pricing stream state, backoff and line parsing (67.5).

use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    Reconnecting,
    Down,
}

impl LinkState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    /// OANDA instrument form (`EUR_USD`).
    pub instrument: String,
    pub bid: f64,
    pub ask: f64,
    pub ts: i64,
}

/// Reconnect delay: `base`, doubling, capped.
#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    cap: Duration,
    attempts: u32,
}

impl Backoff {
    pub fn new(base: Duration, cap: Duration) -> Self {
        Self {
            base,
            cap,
            attempts: 0,
        }
    }

    pub fn delay(&mut self) -> Duration {
        let factor = 1u32 << self.attempts.min(10);
        self.attempts = self.attempts.saturating_add(1);
        (self.base * factor).min(self.cap)
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

#[derive(Deserialize)]
struct StreamMessage {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    instrument: Option<String>,
    #[serde(default)]
    bids: Option<Vec<PriceSide>>,
    #[serde(default)]
    asks: Option<Vec<PriceSide>>,
}

#[derive(Deserialize)]
struct PriceSide {
    price: String,
}

/// `PRICE` lines become ticks; `HEARTBEAT` and anything unknown are ignored.
pub fn parse_line_at(line: &str, now_secs: i64) -> Option<Tick> {
    let message: StreamMessage = serde_json::from_str(line).ok()?;
    if message.kind != "PRICE" {
        return None;
    }
    let instrument = message.instrument?;
    let bid = message.bids?.first()?.price.parse::<f64>().ok()?;
    let ask = message.asks?.first()?.price.parse::<f64>().ok()?;
    if !(bid.is_finite() && ask.is_finite() && bid > 0.0 && ask > 0.0 && bid <= ask) {
        return None;
    }
    Some(Tick {
        instrument,
        bid,
        ask,
        ts: message
            .time
            .as_deref()
            .and_then(crate::oanda::to_epoch_seconds)
            .unwrap_or(now_secs),
    })
}
