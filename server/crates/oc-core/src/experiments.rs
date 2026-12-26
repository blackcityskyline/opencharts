//! Pure experiment hashing, report building and naming rules (docs/ROADMAP.md -> 56.8, 56.9, 67.5).

use serde_json::{json, Value};

pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::calendar::sha256_hex(bytes)
}

/// The identity of a run: the same source, config and report always hash the
/// same, which is what a re-run is compared against.
pub fn result_hash(source: &str, config: &Value, report: &Value) -> String {
    // `trials` and `holdout` say how the config was chosen, not what it runs:
    // a sweep trial and the same run submitted once must hash alike. The
    // internal hash metadata of 56.5b is not part of the strategy report.
    let mut config = config.clone();
    if let Some(object) = config.as_object_mut() {
        object.remove("trials");
        object.remove("holdout");
    }
    let mut report = report.clone();
    if let Some(object) = report.as_object_mut() {
        object.remove("_sourceHash");
        object.remove("_strippedHash");
    }
    sha256_hex(
        &serde_json::to_vec(&json!({
            "source": source,
            "config": config,
            "report": report,
        }))
        .expect("a strategy config is JSON"),
    )
}

/// A strategy file name: lowercase, digits and dashes, no separators, so the
/// path is one that `strategies/<userId>/<name>.js` can always name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
}

/// One trade as the report and the journal value it: the run's own spec and
/// commission, never a second model. Returns `(gross, net)`.
pub fn costed(trade: &Value, contract: f64, commission: f64) -> (f64, f64) {
    let long = trade["side"].as_str() == Some("long");
    let lots = trade["lots"].as_f64().unwrap_or(0.0);
    let entry = trade["entry"].as_f64().unwrap_or(0.0);
    let exit = trade["exit"].as_f64().unwrap_or(0.0);
    let gross = (exit - entry) * if long { 1.0 } else { -1.0 } * lots * contract;
    // A closed slice paid two deals: the entry that opened it and the exit that
    // closed it. The port charges `commissionPerLot` on each, so the net here
    // must too, or a run's report is rosier than its own balance.
    let fees = commission * lots * 2.0;
    (gross, gross - fees)
}

/// The trade's R when the strategy attached a stop at entry: net money over the
/// money that stop put at risk. No stop, no honest denominator, so `None`.
fn r_multiple(trade: &Value, contract: f64, commission: f64) -> Option<f64> {
    let risk = trade["risk"].as_f64().filter(|risk| *risk > 0.0)?;
    let lots = trade["lots"].as_f64().filter(|lots| *lots > 0.0)?;
    let at_risk = risk * lots * contract;
    if at_risk <= 0.0 || !at_risk.is_finite() {
        return None;
    }
    let (_, net) = costed(trade, contract, commission);
    Some(net / at_risk)
}

/// The engine's own input list, oldest first. Open trades do not appear: a
/// run's report is over closed slices, exactly like the journal's.
pub fn trade_results(run: &Value) -> Vec<crate::journal_stats::TradeResult> {
    // No declared contract, no money: `report` says so instead of guessing.
    let Some(contract) = run["config"]["spec"]["contractSize"].as_f64() else {
        return Vec::new();
    };
    let commission = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    run["trades"]
        .as_array()
        .map(|trades| {
            trades
                .iter()
                .filter_map(|trade| {
                    let (gross, net) = costed(trade, contract, commission);
                    Some(crate::journal_stats::TradeResult {
                        opened_at: trade["openedAt"].as_i64()?,
                        closed_at: trade["closedAt"].as_i64(),
                        close_time_unknown: trade["closedAt"].is_null(),
                        entry_time_unknown: false,
                        // A backtest's costs come from its own profile, not a
                        // venue deal, so they are never unknown.
                        costs_unknown: false,
                        gross,
                        net,
                        r_multiple: r_multiple(trade, contract, commission),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The 56.9 report: the stats engine over the run's trades, the same numbers
/// grouped by session, hour and weekday (UTC, because a run has no account
/// timezone), and the trade list with MAE/MFE where the port kept them.
pub fn report(run: &Value) -> Result<Value, String> {
    // Money needs the contract the record declared. A record that never named
    // one is refused by name (56.13): a report-shaped answer with an empty
    // stats object would be read as a losing run, not as a missing contract.
    let Some(contract) = run["config"]["spec"]["contractSize"].as_f64() else {
        return Err(
            "the record does not declare config.spec.contractSize, so its gross, net and R cannot be computed"
                .to_owned(),
        );
    };
    let trades = trade_results(run);
    let stats = crate::journal_stats::summarize(&trades);
    let mut by_session: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    let mut by_hour: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    let mut by_weekday: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    // The session table of 38.x, first match in its own order. A run has no
    // account timezone, so every group here is UTC.
    let sessions = crate::sessions::Sessions::defaults();
    for trade in &trades {
        let ts = trade.opened_at;
        let session = sessions
            .list()
            .iter()
            .find(|session| session.contains(ts))
            .map(|session| session.id.clone())
            .unwrap_or_else(|| "none".to_owned());
        by_session.entry(session).or_default().push(trade.clone());
        let hour = crate::sessions::hour_of_day_in("UTC", ts)
            .map(|hour| hour.to_string())
            .unwrap_or_else(|| "none".to_owned());
        by_hour.entry(hour).or_default().push(trade.clone());
        let weekday = crate::sessions::weekday_in("UTC", ts)
            .map(|day| day.to_string())
            .unwrap_or_else(|| "none".to_owned());
        by_weekday.entry(weekday).or_default().push(trade.clone());
    }
    let group = |groups: std::collections::BTreeMap<String, Vec<_>>| {
        groups
            .into_iter()
            .map(|(key, trades)| {
                json!({ "key": key, "stats": crate::journal_stats::summarize(&trades) })
            })
            .collect::<Vec<_>>()
    };
    let commission = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    let list: Vec<Value> = run["trades"]
        .as_array()
        .map(|trades| {
            trades
                .iter()
                .map(|trade| {
                    let (gross, net) = costed(trade, contract, commission);
                    json!({
                        "symbol": trade["symbol"],
                        "side": trade["side"],
                        "lots": trade["lots"],
                        "entry": trade["entry"],
                        "exit": trade["exit"],
                        "openedAt": trade["openedAt"],
                        "closedAt": trade["closedAt"],
                        "gross": gross,
                        "net": net,
                        "mfe": trade["mfe"],
                        "mae": trade["mae"],
                        "r": r_multiple(trade, contract, commission),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "run": run["id"],
        "strategy": run["strategy"],
        "symbol": run["symbol"],
        "resultHash": run["resultHash"],
        "trials": run["trials"],
        "stats": stats,
        "groups": { "session": group(by_session), "hour": group(by_hour), "weekday": group(by_weekday) },
        "trades": list,
    }))
}

/// A named account has to exist and belong to the caller. An empty account is
/// the "no account" import and is always allowed.
pub fn account_permitted(owner: Option<Option<i64>>, user_id: i64) -> Result<(), String> {
    match owner {
        Some(Some(row_user)) if row_user == user_id => Ok(()),
        Some(_) => Err("that account is not yours".to_owned()),
        None => Err("no such account".to_owned()),
    }
}

/// A run id is the one a `Store` wrote: digits and a `-N` suffix at most.
pub fn valid_run_id(id: &str) -> bool {
    let tail = id.strip_prefix("run").unwrap_or_default();
    !tail.is_empty()
        && tail
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[test]
    fn the_report_is_the_stats_engine_over_the_same_trades() {
        let run = json!({
            "id": "run1",
            "config": {
                "spec": { "tickSize": 0.00001, "contractSize": 100000.0 },
                "costs": { "commissionPerLot": 2.0 },
            },
            "trades": [
                { "symbol": "EURUSD", "side": "long", "lots": 0.5, "entry": 1.1, "exit": 1.106,
                  "openedAt": 1_700_000_000, "closedAt": 1_700_000_600, "mfe": 0.008, "mae": 0.002,
                  "risk": 0.005 },
                { "symbol": "EURUSD", "side": "short", "lots": 1.0, "entry": 1.11, "exit": 1.12,
                  "openedAt": 1_700_046_800, "closedAt": 1_700_050_000 },
                { "symbol": "EURUSD", "side": "long", "lots": 0.25, "entry": 1.1, "exit": 1.103,
                  "openedAt": 1_700_060_800, "closedAt": 1_700_064_000 },
            ],
        });
        let engine = crate::journal_stats::summarize(&trade_results(&run));
        let report = report(&run).expect("the record declares a contract");
        assert_eq!(report["stats"], serde_json::to_value(&engine).unwrap());
        assert_eq!(engine.count, 3);
        assert_eq!(engine.wins, 2);
        assert!(
            engine.profit_factor.unwrap() < 1.0,
            "one loss outweighs two wins"
        );
        assert_eq!(report["trades"].as_array().unwrap().len(), 3);
        assert!(
            report["groups"]["session"].as_array().unwrap().len() >= 2,
            "the three opens are in three session windows"
        );
        // The money is the journal's own arithmetic, not a second model; a
        // closed slice pays the entry deal and the exit deal.
        let first = &report["trades"][0];
        assert!((first["gross"].as_f64().unwrap() - 300.0).abs() < 1e-9);
        assert!((first["net"].as_f64().unwrap() - 298.0).abs() < 1e-9);
        // R is that net over the money the initial stop put at risk.
        let r = 298.0 / (0.005 * 0.5 * 100_000.0);
        assert!((first["r"].as_f64().unwrap() - r).abs() < 1e-9);
        assert!((engine.avg_r - r).abs() < 1e-9);
        // A slice without a stop has no R rather than a fabricated zero.
        assert!(report["trades"][1]["r"].is_null());
    }

    #[test]
    fn a_record_without_a_contract_size_is_refused_by_name() {
        // 56.13: an older record may predate `spec.contractSize`. Its money
        // cannot be invented, and an empty stats object would read as a losing
        // run, so the report refuses and says which field is missing.
        let run = json!({
            "id": "run-old",
            "config": { "spec": { "tickSize": 0.00001 } },
            "trades": [
                { "symbol": "EURUSD", "side": "long", "lots": 0.5, "entry": 1.1, "exit": 1.106,
                  "openedAt": 1_700_000_000, "closedAt": 1_700_000_600 },
            ],
        });
        let error = report(&run).expect_err("no contract size, no report");
        assert!(error.contains("spec.contractSize"), "{error}");
    }
}
