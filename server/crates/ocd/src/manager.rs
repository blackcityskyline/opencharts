//! The trade manager runtime (docs/ROADMAP.md → 44.3).
//!
//! `oc_core::manage` is the pure state machine; this module is the I/O half.
//! On every tick it loads the open managed trades, feeds the machine, persists
//! the new state *before* applying the actions, and turns `ClosePart`,
//! `MoveStop` and `MoveTake` into broker calls. Saving first is what makes a
//! restart mid-trade safe: the counter has already moved, so the same close is
//! never emitted twice. A refused stop move clears `pending`, and the next tick
//! re-emits it, exactly as the pure machine describes.

use oc_core::{
    broker::{BrokerAdapter, BrokerError, OrderPatch, PartClose},
    manage::{self, Action, ManagerState, Tick},
    sizing::{InstrumentSpec, LotRules},
    tradeplan::{PlanInput, PlanSide, TradePlan},
};
use serde_json::Value;
use sqlx::SqlitePool;

use crate::{broker::BrokerStore, now_seconds, paper, AppState};
use oc_core::journal::SymbolSpec;

/// The lot rules the venue named for this symbol (57.3), already resolved to
/// the terminal defaults where it named none.
pub(crate) fn sizing_spec(spec: SymbolSpec, rules: LotRules) -> InstrumentSpec {
    // A venue that named nothing keeps the terminal's grid.
    let rules = rules.resolved();
    InstrumentSpec {
        tick_size: spec.tick_size,
        tick_value: spec.tick_value,
        lot_step: rules.lot_step,
        min_lot: rules.min_lot,
        max_lot: rules.max_lot,
    }
}

struct Managed {
    trade_id: String,
    account_id: String,
    external_ref: String,
    state: ManagerState,
}

/// Start managing a just-filled trade. `plan` is the raw request body, kept so
/// the UI can show the scheme the trade was opened with.
pub async fn attach(
    state: &AppState,
    account: &str,
    trade_id: &str,
    external_ref: &str,
    plan: &Value,
    manager: &ManagerState,
) -> Result<(), sqlx::Error> {
    let user_id: Option<i64> = sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten()
        .flatten();
    sqlx::query(
        "INSERT INTO trade_manager (trade_id, account_id, plan, state, updated_at, user_id) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(trade_id) DO UPDATE SET plan = excluded.plan, state = excluded.state, \
         updated_at = excluded.updated_at",
    )
    .bind(trade_id)
    .bind(account)
    .bind(plan.to_string())
    .bind(serde_json::to_string(manager).expect("manager state serialises"))
    .bind(now_seconds())
    .bind(user_id)
    .execute(&state.pool)
    .await?;
    let _ = external_ref;
    Ok(())
}

fn plan_input(side: PlanSide, entry: f64, stop: f64, lots: f64, spec: InstrumentSpec) -> PlanInput {
    PlanInput {
        side,
        entry,
        stop,
        lots,
        spec,
    }
}

/// The manager for one already-filled order. `entry` is the fill the broker
/// reported, so the levels are anchored to the real price.
pub fn start(
    trade_id: &str,
    plan: &TradePlan,
    side: PlanSide,
    entry: f64,
    stop: f64,
    lots: f64,
    spec: InstrumentSpec,
) -> ManagerState {
    ManagerState::start(trade_id, plan, &plan_input(side, entry, stop, lots, spec))
}

async fn managed(pool: &SqlitePool, symbol: &str) -> Vec<Managed> {
    let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT m.trade_id, m.account_id, m.state, t.external_ref, t.symbol \
         FROM trade_manager m JOIN trades t ON t.id = m.trade_id \
         WHERE t.status = 'open' AND t.symbol = ?",
    )
    .bind(symbol)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .filter_map(|(trade_id, account_id, stored, external_ref, _symbol)| {
            let state = serde_json::from_str(&stored).ok()?;
            Some(Managed {
                trade_id,
                account_id,
                external_ref,
                state,
            })
        })
        .collect()
}

async fn save(pool: &SqlitePool, trade_id: &str, state: &ManagerState) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE trade_manager SET state = ?, updated_at = ? WHERE trade_id = ?")
        .bind(serde_json::to_string(state).expect("manager state serialises"))
        .bind(now_seconds())
        .bind(trade_id)
        .execute(pool)
        .await?;
    Ok(())
}

fn apply_one(
    broker: &mut dyn BrokerAdapter,
    account: &str,
    position: &str,
    action: &Action,
) -> Result<(), BrokerError> {
    match action {
        Action::ClosePart { lots } => broker.close(
            account,
            &PartClose {
                position_id: position.to_owned(),
                lots: *lots,
            },
        ),
        Action::MoveStop { price } => broker.modify(
            account,
            position,
            &OrderPatch {
                stop: Some(*price),
                ..OrderPatch::default()
            },
        ),
        Action::MoveTake { price } => broker.modify(
            account,
            position,
            &OrderPatch {
                take: Some(*price),
                ..OrderPatch::default()
            },
        ),
        Action::Rejected { .. } | Action::Done => Ok(()),
    }
}

/// Feed one quote to every open managed trade of `symbol`.
pub async fn tick(state: &AppState, symbol: &str, bid: f64, ask: f64, ts: i64) {
    let tick = Tick { bid, ask, time: ts };
    let replaying: std::collections::HashSet<String> = sqlx::query_scalar(
        "SELECT DISTINCT account_id FROM replay_sessions WHERE status = 'active'",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();
    for managed in managed(&state.pool, symbol).await {
        if replaying.contains(&managed.account_id) {
            continue;
        }
        let mut manager = managed.state;
        let actions = manage::on_tick(&mut manager, &tick);
        if actions.is_empty() {
            continue;
        }
        // Persisted before the broker sees anything: a crash after this line
        // resumes with the counter already advanced, never a repeated close.
        if let Err(error) = save(&state.pool, &managed.trade_id, &manager).await {
            tracing::warn!(trade = %managed.trade_id, %error, "manager state save failed");
            continue;
        }

        let store = BrokerStore::new(state.pool.clone());
        let Ok(cell) = state.paper().broker(&store, &managed.account_id).await else {
            continue;
        };
        let (events, snapshot) = {
            let mut broker = cell.lock().await;
            let mut events = Vec::new();
            for action in &actions {
                match apply_one(
                    &mut *broker,
                    &managed.account_id,
                    &managed.external_ref,
                    &action.action,
                ) {
                    Ok(()) => {
                        if matches!(action.action, Action::MoveStop { .. }) {
                            manage::ack(&mut manager, &action.key);
                        }
                    }
                    Err(error) => {
                        let reason = match error {
                            BrokerError::Rejected(reason) => reason,
                            other => format!("{other:?}"),
                        };
                        for rejected in manage::reject(&mut manager, &action.key, &reason) {
                            tracing::info!(trade = %managed.trade_id, key = %rejected.key, "manager action refused");
                        }
                    }
                }
                events.extend(broker.events());
            }
            (events, broker.clone())
        };
        if let Err(error) = store.save(&managed.account_id, &snapshot).await {
            tracing::warn!(trade = %managed.trade_id, %error, "paper broker save failed");
            continue;
        }
        paper::deliver(state, &managed.account_id, &snapshot, &events).await;
        if let Err(error) = save(&state.pool, &managed.trade_id, &manager).await {
            tracing::warn!(trade = %managed.trade_id, %error, "manager state save failed");
        }
    }
}

/// One joined manager row: the stored plan and state, plus what the panel
/// needs to match it to a broker position.
type ManagedRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

/// `GET /api/trading/manager`: the active managed trades and their next state.
pub async fn active(state: &AppState, user_id: Option<i64>) -> Result<Value, sqlx::Error> {
    let rows: Vec<ManagedRow> = sqlx::query_as(
        "SELECT m.trade_id, m.account_id, m.plan, m.state, t.symbol, t.side, t.status, \
                t.external_ref \
         FROM trade_manager m JOIN trades t ON t.id = m.trade_id \
         WHERE t.status = 'open' AND (? IS NULL OR t.user_id = ?) \
         ORDER BY t.opened_at, m.trade_id",
    )
    .bind(user_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;
    let trades: Vec<Value> = rows
        .into_iter()
        .filter_map(
            |(trade_id, account_id, plan, stored, symbol, side, _status, position_id)| {
                let manager: ManagerState = serde_json::from_str(&stored).ok()?;
                let plan: Value = serde_json::from_str(&plan).unwrap_or(Value::Null);
                Some(serde_json::json!({
                    "tradeId": trade_id,
                    "positionId": position_id,
                    "accountId": account_id,
                    "symbol": symbol,
                    "side": side,
                    "entry": manager.entry,
                    "stop": manager.stop,
                    "initialLots": manager.initial_lots,
                    "openLots": manager.open_lots,
                    "done": manager.done,
                    "ticks": manager.ticks,
                    "plan": plan,
                }))
            },
        )
        .collect();
    Ok(serde_json::json!({ "trades": trades }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sizing_spec_keeps_the_price_numbers() {
        let spec = SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        };
        let sizing = sizing_spec(spec, LotRules::default());
        assert_eq!(sizing.tick_size, spec.tick_size);
        assert_eq!(sizing.tick_value, spec.tick_value);
        assert_eq!(sizing.min_lot, 0.01);
    }

    #[test]
    fn the_venues_lot_grid_reaches_the_sizing_spec() {
        let spec = SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        };
        let rules = LotRules {
            lot_step: 0.1,
            min_lot: 0.1,
            max_lot: 50.0,
            min_stop: 0.001,
        };
        let sizing = sizing_spec(spec, rules.resolved());
        assert_eq!(sizing.lot_step, 0.1);
        assert_eq!(sizing.min_lot, 0.1);
        assert_eq!(sizing.max_lot, 50.0);
    }
}
