//! Backtest robustness arithmetic (docs/ROADMAP.md -> 56.10, 67.5).

use serde_json::{json, Value};

/// A sweep larger than this is a client bug, not an experiment.
pub const MAX_TRIALS: usize = 256;

/// Walk-forward windows a caller may ask for; the list is rebuilt per request.
pub const MAX_WINDOWS: usize = 10_000;

/// Splits a step list into tuning and holdout by time. The holdout is the tail;
/// a share outside `(0, 1)` leaves everything in tuning.
pub fn split(steps: &[Value], holdout_share: f64) -> (Vec<Value>, Vec<Value>) {
    // One bar cannot be both halves, and an unusable share keeps everything in
    // tuning rather than eating bars.
    if steps.len() < 2 || !(holdout_share > 0.0 && holdout_share < 1.0) {
        return (steps.to_vec(), Vec::new());
    }
    let holdout = ((steps.len() as f64) * holdout_share).round() as usize;
    let at = steps.len() - holdout.clamp(1, steps.len() - 1);
    (steps[..at].to_vec(), steps[at..].to_vec())
}

/// Rolling windows of `[train, train + test)`: train on the first part, test on
/// the next, then roll forward by the test length.
pub fn walk_forward(bars: usize, train: usize, test: usize) -> Vec<Value> {
    // `train + test` comes from the query, so it can overflow; a window that
    // does not fit is no window, never a panic.
    let Some(need) = train.checked_add(test) else {
        return Vec::new();
    };
    if train == 0 || test == 0 || bars < need {
        return Vec::new();
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start <= bars - need && windows.len() < MAX_WINDOWS {
        windows.push(json!({
            "trainFrom": start,
            "trainTo": start + train,
            "testFrom": start + train,
            "testTo": start + train + test,
        }));
        start += test;
    }
    windows
}

/// Deterministic Monte Carlo over a run's net results: reorder the closed
/// trades, accumulate equity, keep the worst drawdown of each round. The same
/// seed always deals the same decks, so a reported range can be reproduced.
pub fn monte_carlo(nets: &[f64], seed: u64, rounds: usize) -> Value {
    if nets.is_empty() || rounds == 0 {
        return json!({
            "seed": seed,
            "rounds": 0,
            "drawdown": { "min": 0.0, "max": 0.0, "median": 0.0, "mean": 0.0 },
            "net": { "min": 0.0, "max": 0.0, "median": 0.0, "mean": 0.0 },
        });
    }
    // A mixed seed: `seed | 1` would make 0 and 1 the same deck, and every
    // neighbour pair too, so "try another seed" would reproduce the range.
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = move || {
        // xorshift64*: no crate, and a seed is all the state a report needs.
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let mut order: Vec<usize> = (0..nets.len()).collect();
    let mut drawdowns = Vec::with_capacity(rounds);
    let mut finals = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        for index in (1..order.len()).rev() {
            let swap = (next() % (index as u64 + 1)) as usize;
            order.swap(index, swap);
        }
        let mut equity = 0.0_f64;
        let mut peak = 0.0_f64;
        let mut worst = 0.0_f64;
        for index in &order {
            equity += nets[*index];
            peak = peak.max(equity);
            worst = worst.max(peak - equity);
        }
        drawdowns.push(worst);
        finals.push(equity);
    }
    drawdowns.sort_by(|left, right| left.total_cmp(right));
    finals.sort_by(|left, right| left.total_cmp(right));
    let describe = |values: &[f64]| {
        let count = values.len() as f64;
        let mean = values.iter().sum::<f64>() / count;
        let middle = values.len() / 2;
        let median = if values.len().is_multiple_of(2) {
            (values[middle - 1] + values[middle]) / 2.0
        } else {
            values[middle]
        };
        json!({
            "min": values.first().copied().unwrap_or(0.0),
            "max": values.last().copied().unwrap_or(0.0),
            "median": median,
            "mean": mean,
        })
    };
    json!({
        "seed": seed,
        "rounds": rounds,
        "drawdown": describe(&drawdowns),
        "net": describe(&finals),
    })
}

/// The tuning jobs of a sweep: one per input set, each carrying the trial
/// counter the report prints. A config that already holds a `holdout` is a
/// mistake, not something to strip: parameter selection must not see it.
pub fn sweep_plan(config: &Value, variants: &[Value]) -> Result<Vec<Value>, String> {
    if variants.is_empty() {
        return Err("a sweep needs at least one parameter set".to_owned());
    }
    if variants.len() > MAX_TRIALS {
        return Err(format!(
            "a sweep is limited to {MAX_TRIALS} parameter sets, got {}",
            variants.len()
        ));
    }
    if config.get("holdout").is_some() {
        return Err("a tuning job may not carry the holdout".to_owned());
    }
    if config["steps"]
        .as_array()
        .map(Vec::is_empty)
        .unwrap_or(true)
    {
        return Err("a sweep needs the tuning steps".to_owned());
    }
    Ok(variants
        .iter()
        .map(|variant| {
            let mut job = config.clone();
            job["inputs"] = variant.clone();
            job["trials"] = json!(variants.len());
            job
        })
        .collect())
}
