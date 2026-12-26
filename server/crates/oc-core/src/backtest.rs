//! Backtest bar mapping, indicator parameters and series cache (docs/ROADMAP.md -> 56.x, 67.5).

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

use serde_json::Value;

/// A step object as the accelerator reads it.
pub fn step_bar(step: &Value) -> crate::stats::Bar {
    crate::stats::Bar {
        time: step["time"].as_i64().unwrap_or_default(),
        open: step["open"].as_f64().unwrap_or(0.0),
        high: step["high"].as_f64().unwrap_or(0.0),
        low: step["low"].as_f64().unwrap_or(0.0),
        close: step["close"].as_f64().unwrap_or(0.0),
        volume: step["volume"].as_f64().unwrap_or(0.0),
    }
}

/// The accelerator's params, which are the indicator's own settings.
pub fn indicator_params(raw: &Value) -> crate::indicators::Params {
    let mut params = crate::indicators::Params::default();
    if let Some(value) = raw["period"].as_u64() {
        params.period = value as usize;
    }
    if let Some(value) = raw["fast"].as_u64() {
        params.fast = value as usize;
    }
    if let Some(value) = raw["slow"].as_u64() {
        params.slow = value as usize;
    }
    if let Some(value) = raw["signal"].as_u64() {
        params.signal = value as usize;
    }
    if let Some(value) = raw["k"].as_u64() {
        params.k = value as usize;
    }
    if let Some(value) = raw["d"].as_u64() {
        params.d = value as usize;
    }
    if let Some(value) = raw["stdDev"].as_f64() {
        params.std_dev = value;
    }
    params
}

/// One cached indicator series.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedSeries {
    pub name: String,
    pub values: Vec<f64>,
}

/**
 * The indicator cache: (source hash, params, symbol, range) → series.
 *
 * A sweep reuses the bands it already computed, and a hit is a clone of the
 * `Arc`, not a recompute. The caller owns the compute closure, so this stays
 * the same for JS and for an accelerator.
 */
/// Bounded shared cache: each entry can hold a whole series, so unbounded
/// growth across different jobs is a memory leak. Oldest inserted keys leave
/// first once the limit is reached.
const MAX_CACHED_INDICATORS: usize = 32;

#[derive(Default)]
struct CacheInner {
    entries: HashMap<String, Arc<Vec<CachedSeries>>>,
    order: VecDeque<String>,
}

#[derive(Default)]
pub struct IndicatorCache {
    entries: Mutex<CacheInner>,
    computed: AtomicU32,
}

impl IndicatorCache {
    pub fn key(source: &str, params: &str, symbol: &str, from: i64, to: i64) -> String {
        let full = crate::experiments::sha256_hex(source.as_bytes());
        let hash = &full[..16];
        format!("{hash}|{params}|{symbol}|{from}|{to}")
    }

    pub fn get(&self, key: &str) -> Option<Arc<Vec<CachedSeries>>> {
        self.entries
            .lock()
            .expect("indicator cache lock")
            .entries
            .get(key)
            .cloned()
    }

    pub fn get_or_compute(
        &self,
        key: String,
        compute: impl FnOnce() -> Vec<CachedSeries>,
    ) -> Arc<Vec<CachedSeries>> {
        if let Some(hit) = self.get(&key) {
            return hit;
        }
        let value = Arc::new(compute());
        self.computed.fetch_add(1, Ordering::Relaxed);
        let mut inner = self.entries.lock().expect("indicator cache lock");
        if let Some(hit) = inner.entries.get(&key) {
            return hit.clone();
        }
        while inner.entries.len() >= MAX_CACHED_INDICATORS {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            inner.entries.remove(&oldest);
        }
        inner.order.push_back(key.clone());
        inner.entries.insert(key, value.clone());
        value
    }

    /// How many closures actually ran, for the tests and the report.
    pub fn computed(&self) -> u32 {
        self.computed.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("indicator cache lock")
            .entries
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
