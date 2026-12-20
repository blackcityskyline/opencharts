//! Robustness tools (docs/ROADMAP.md → 56.10): a holdout split, walk-forward
//! windows, a deterministic Monte Carlo and the tuning jobs of a sweep.
//!
//! The arithmetic is pure and lives here; the routes only queue ordinary jobs
//! on the 56.7 queue, so a sweep is still one-at-a-time, capped and recorded
//! like every other run. The holdout is never inside a tuning job: a sweep that
//! carries one is refused, and the test period is a separate job the caller
//! asks for explicitly.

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

/// `POST /api/backtest/sweeps`: queue one job per parameter set and return the
/// ids. The caller polls them like any other job.
pub async fn sweep(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let source = body["source"]
        .as_str()
        .ok_or_else(|| bad(StatusCode::BAD_REQUEST, "`source` is required"))?;
    let config = body["config"].clone();
    let Some(variants) = body["variants"].as_array() else {
        return Err(bad(StatusCode::BAD_REQUEST, "`variants` is required"));
    };
    let plans =
        sweep_plan(&config, variants).map_err(|message| bad(StatusCode::BAD_REQUEST, message))?;
    // The queue holds every queued job's config at once, so the whole sweep
    // must fit the box, not one job at a time. The estimate is the same one
    // `backtest::Service::submit` uses per job, including its per-step memory.
    let steps = config["steps"].as_array().map(Vec::len).unwrap_or(0);
    let cap = state.backtest().cap();
    let mut total = 0usize;
    for plan in &plans {
        let json = serde_json::to_vec(plan)
            .map_err(|error| bad(StatusCode::BAD_REQUEST, error.to_string()))?
            .len();
        let bytes = steps
            .saturating_mul(crate::backtest::BYTES_PER_STEP)
            .saturating_add(source.len())
            .saturating_add(json);
        total = total.saturating_add(bytes);
    }
    if total > cap {
        return Err(crate::auth::ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "sweep_too_large",
            format!("the sweep needs {total} bytes, the memory cap is {cap}"),
        ));
    }
    let mut ids = Vec::with_capacity(plans.len());
    for plan in plans {
        match state.backtest().submit(
            crate::backtest::JobRequest {
                source: source.to_owned(),
                config: plan,
            },
            Some(user_id),
        ) {
            Ok(job) => ids.push(job),
            Err(refused) => {
                // All or nothing: a partial queue would record runs claiming the
                // full trial counter and hide the refusal from the caller.
                for id in &ids {
                    state.backtest().cancel(id, Some(user_id));
                }
                return Err(refused.api_error());
            }
        }
    }
    Ok(axum::Json(json!({
        "trials": variants.len(),
        "jobs": ids,
    })))
}

/// `POST /api/backtest/split`: the caller's step list cut into tuning and
/// holdout halves. The holdout leaves this response only when it is asked for.
pub async fn split_route(
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let Some(steps) = body["steps"].as_array() else {
        return Err(bad(StatusCode::BAD_REQUEST, "`steps` is required"));
    };
    let share = match body.get("holdout") {
        None => 0.2,
        Some(value) => value
            .as_f64()
            .filter(|share| *share > 0.0 && *share < 1.0)
            .ok_or_else(|| {
                bad(
                    StatusCode::BAD_REQUEST,
                    "`holdout` is a share of the steps, between 0 and 1",
                )
            })?,
    };
    let (tuning, holdout) = split(steps, share);
    Ok(axum::Json(json!({
        "tuning": tuning,
        "holdout": holdout,
        "holdoutShare": share,
    })))
}

/// `POST /api/backtest/holdout`: the test pass, run only when the caller asks
/// for it. The tuning jobs of a sweep never received these steps.
pub async fn holdout(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let source = body["source"]
        .as_str()
        .ok_or_else(|| bad(StatusCode::BAD_REQUEST, "`source` is required"))?;
    let Some(mut config) = body
        .get("config")
        .filter(|config| config.is_object())
        .cloned()
    else {
        return Err(bad(StatusCode::BAD_REQUEST, "`config` must be an object"));
    };
    let steps = body["steps"].clone();
    if steps.as_array().map(Vec::is_empty).unwrap_or(true) {
        return Err(bad(StatusCode::BAD_REQUEST, "`steps` is required"));
    }
    config["steps"] = steps;
    config["holdout"] = json!(true);
    // The counter is the caller's until a server-side split id exists, so it is
    // bounded here, never trusted.
    let trials = body["trials"]
        .as_u64()
        .unwrap_or(1)
        .clamp(1, MAX_TRIALS as u64);
    config["trials"] = json!(trials);
    let job = state
        .backtest()
        .submit(
            crate::backtest::JobRequest {
                source: source.to_owned(),
                config,
            },
            Some(user_id),
        )
        .map_err(|refused| refused.api_error())?;
    Ok(axum::Json(json!({ "id": job, "trials": trials })))
}

/// `GET /api/backtest/windows?bars=&train=&test=`: the walk-forward windows,
/// as indices into the submitted step list.
#[derive(serde::Deserialize)]
pub struct WindowsQuery {
    pub bars: usize,
    pub train: usize,
    pub test: usize,
}

pub async fn windows(
    axum::extract::Query(query): axum::extract::Query<WindowsQuery>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    if query.train == 0 || query.test == 0 {
        return Err(bad(
            StatusCode::BAD_REQUEST,
            "`train` and `test` are bar counts, at least one each",
        ));
    }
    let need = query
        .train
        .checked_add(query.test)
        .ok_or_else(|| bad(StatusCode::BAD_REQUEST, "`train` + `test` is too large"))?;
    if query.bars > need && (query.bars - need) / query.test + 1 > MAX_WINDOWS {
        return Err(bad(
            StatusCode::BAD_REQUEST,
            format!("that is more than {MAX_WINDOWS} windows; narrow the range"),
        ));
    }
    Ok(axum::Json(json!({
        "windows": walk_forward(query.bars, query.train, query.test),
    })))
}

/// `POST /api/backtest/runs/{id}/monte-carlo`: reorder the record's trades.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonteCarloBody {
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "default_rounds")]
    pub rounds: usize,
}

fn default_rounds() -> usize {
    1_000
}

pub async fn monte_carlo_route(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(body): axum::Json<MonteCarloBody>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let run = state.lab().get(user_id, &id).ok_or_else(|| {
        crate::auth::ApiError::new(StatusCode::NOT_FOUND, "no_run", "unknown run")
    })?;
    let nets: Vec<f64> = crate::experiments::trade_results(&run)
        .into_iter()
        .map(|trade| trade.net)
        .collect();
    if nets.is_empty() {
        return Err(bad(
            StatusCode::BAD_REQUEST,
            "the run has no closed trades to reorder",
        ));
    }
    // Reordering a large run for 10 000 rounds is CPU-bound; keep it off the
    // async worker so other requests do not wait behind the shuffles.
    let rounds = body.rounds.clamp(1, 10_000);
    let seed = body.seed;
    let result = tokio::task::spawn_blocking(move || monte_carlo(&nets, seed, rounds))
        .await
        .map_err(|error| crate::auth::ApiError::internal(error.to_string()))?;
    Ok(axum::Json(result))
}

fn bad(status: axum::http::StatusCode, message: impl Into<String>) -> crate::auth::ApiError {
    crate::auth::ApiError::new(status, "bad_request", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(count: usize) -> Vec<Value> {
        (0..count)
            .map(|index| json!({ "time": index as i64 }))
            .collect()
    }

    #[tokio::test]
    async fn a_sweep_must_fit_the_memory_cap_including_steps() {
        let pool = crate::db::open_memory().await.expect("db");
        let state = crate::AppState::new(pool, "secret");
        let steps: Vec<Value> = (0..60_000).map(|i| json!({ "time": i })).collect();
        let body = json!({
            "source": "strategy({ id: 's', name: 's' });",
            "config": { "symbol": "EURUSD", "steps": steps },
            "variants": [{}, {}],
        });
        let error = sweep(axum::extract::State(state), None, axum::Json(body))
            .await
            .expect_err("two 108 MB jobs exceed the 192 MB cap");
        assert_eq!(error.parts().0, "sweep_too_large");
    }

    #[test]
    fn the_holdout_is_the_tail_and_never_leaves_the_split() {
        let (tuning, holdout) = split(&steps(10), 0.2);
        assert_eq!(tuning.len(), 8);
        assert_eq!(holdout.len(), 2);
        assert_eq!(holdout[0]["time"], json!(8));
        // An unusable share keeps everything in tuning rather than eating bars.
        assert_eq!(split(&steps(10), 0.0).0.len(), 10);
        assert!(split(&steps(10), 0.0).1.is_empty());
    }

    #[test]
    fn the_split_partitions_the_steps_in_time_order() {
        let all = steps(7);
        let (tuning, holdout) = split(&all, 0.3);
        let mut joined = tuning.clone();
        joined.extend(holdout.clone());
        assert_eq!(joined, all, "no step is lost or duplicated");
        assert_eq!(holdout.len(), 2);
        assert_eq!(tuning[0]["time"], json!(0));
    }

    #[test]
    fn walk_forward_rolls_by_the_test_length() {
        let windows = walk_forward(100, 40, 20);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0]["trainFrom"], json!(0));
        assert_eq!(windows[0]["testFrom"], json!(40));
        assert_eq!(windows[2]["testTo"], json!(100));
        assert!(walk_forward(50, 40, 20).is_empty());
    }

    #[test]
    fn monte_carlo_is_reproducible_with_its_seed() {
        let nets = [
            300.0, -100.0, 50.0, -250.0, 400.0, -60.0, 120.0, -400.0, 90.0,
        ];
        let first = monte_carlo(&nets, 7, 500);
        let second = monte_carlo(&nets, 7, 500);
        assert_eq!(first, second, "the same seed deals the same decks");
        // The RNG is fixed, so this comparison is deterministic, not a dice
        // roll: seeds 7 and 8 must not produce the same range.
        let other = monte_carlo(&nets, 8, 500);
        assert_ne!(first["drawdown"]["mean"], other["drawdown"]["mean"]);
        // The order cannot change the final equity, only the path.
        let total: f64 = nets.iter().sum();
        assert!((first["net"]["min"].as_f64().unwrap() - total).abs() < 1e-9);
        assert!((first["net"]["max"].as_f64().unwrap() - total).abs() < 1e-9);
        assert!(first["drawdown"]["max"].as_f64().unwrap() >= 0.0);
        // Seed 0 and seed 1 must not deal the same decks (they would with a
        // bare `seed | 1`).
        assert_ne!(
            monte_carlo(&nets, 0, 500)["drawdown"]["mean"],
            monte_carlo(&nets, 1, 500)["drawdown"]["mean"]
        );
        assert_eq!(monte_carlo(&[], 1, 10)["rounds"], json!(0));
    }

    #[test]
    fn a_sweep_counts_its_trials_and_never_carries_the_holdout() {
        let config = json!({ "steps": steps(3), "inputs": { "period": 20 } });
        let variants = [json!({ "period": 10 }), json!({ "period": 20 })];
        let jobs = sweep_plan(&config, &variants).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[1]["inputs"]["period"], json!(20));
        assert_eq!(jobs[0]["trials"], json!(2));
        assert!(jobs.iter().all(|job| job.get("holdout").is_none()));

        // One bar cannot be split, and a 95% holdout still leaves a tune bar.
        assert_eq!(split(&steps(1), 0.2), (steps(1), Vec::new()));
        assert_eq!(split(&steps(10), 0.95).0.len(), 1);
        // An overflowed window request is empty, not a panic.
        assert!(walk_forward(usize::MAX, usize::MAX, 1).is_empty());

        let mut leaky = config.clone();
        leaky["holdout"] = json!(steps(1));
        assert!(sweep_plan(&leaky, &variants).is_err());
        assert!(sweep_plan(&config, &[]).is_err());
        assert!(sweep_plan(&config, &vec![json!({}); MAX_TRIALS + 1]).is_err());
    }
}
