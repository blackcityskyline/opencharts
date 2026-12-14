//! Trade manager: the plan executed tick by tick (docs/TRADE_TOOL.md →
//! «Управление ведёт сервер, не браузер»). No I/O: a tick in, actions out, and
//! the state serialises to JSON so a restart in the middle of a trade resumes
//! where it stopped instead of closing the same part twice.
//!
//! The stop sits at the broker; this machine only *moves* it (BE, trailing),
//! trails the take when the plan says so, and closes the partials and the final
//! take. Every action carries an idempotency key `trade-id:step`.

use serde::{Deserialize, Serialize};

use crate::tradeplan::{plan_levels, PlanInput, PlanSide};

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Tick {
    pub bid: f64,
    pub ask: f64,
    pub time: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PartState {
    pub price: f64,
    pub lots: f64,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BeState {
    pub trigger_price: f64,
    pub stop_price: f64,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrailState {
    pub step_r: f64,
    /// The take has moved at least once; only then can a retrace close.
    #[serde(default)]
    pub armed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StopReason {
    Be,
    Trail,
}

/// A stop move waiting for the broker's answer. Nothing is considered applied
/// until `ack`; a `reject` drops it so the next tick can try again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingStop {
    pub key: String,
    pub price: f64,
    pub reason: StopReason,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManagerState {
    pub trade_id: String,
    pub side: PlanSide,
    pub entry: f64,
    /// The stop the broker has right now.
    pub stop: f64,
    /// One R in price: the entry-to-stop distance.
    pub risk: f64,
    pub initial_lots: f64,
    pub open_lots: f64,
    pub partials: Vec<PartState>,
    pub take: PartState,
    pub be: BeState,
    /// Best price seen so far: highest bid for a long, lowest ask for a short.
    pub best: f64,
    pub trail: Option<TrailState>,
    /// A trailing take: once the price is `step_r` R in profit the take follows
    /// the best price and a retrace to it closes the remainder.
    pub trail_take: Option<TrailState>,
    /// The trader moved the stop: from then on the plan leaves it alone.
    pub stop_manual: bool,
    pub pending: Option<PendingStop>,
    /// Last idempotency counter handed out.
    pub step: u64,
    pub ticks: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    ClosePart {
        lots: f64,
    },
    MoveStop {
        price: f64,
    },
    MoveTake {
        price: f64,
    },
    /// Emitted by `reject`, naming the move the broker refused.
    Rejected {
        of: String,
        reason: String,
    },
    Done,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ManagerAction {
    /// `trade-id:step` — replaying or resuming never reuses one.
    pub key: String,
    pub action: Action,
}

impl ManagerState {
    pub fn start(
        trade_id: impl Into<String>,
        plan: &crate::tradeplan::TradePlan,
        input: &PlanInput,
    ) -> ManagerState {
        let levels = plan_levels(plan, input);
        let partials = levels
            .partials
            .iter()
            .map(|part| PartState {
                price: part.price,
                lots: part.lots,
                // A share merged below the minimum is never closed on its own.
                done: part.merged || part.lots <= 0.0,
            })
            .collect();
        ManagerState {
            trade_id: trade_id.into(),
            side: input.side,
            entry: input.entry,
            stop: input.stop,
            risk: (input.entry - input.stop).abs(),
            initial_lots: input.lots,
            open_lots: input.lots,
            partials,
            take: PartState {
                price: levels.take.price,
                lots: levels.take.lots,
                done: false,
            },
            be: BeState {
                trigger_price: levels.be.trigger_price,
                stop_price: levels.be.stop_price,
                done: false,
            },
            best: input.entry,
            trail: plan.trail_stop.map(|trail| TrailState {
                step_r: trail.step_r,
                armed: false,
            }),
            trail_take: plan.trail_take.map(|trail| TrailState {
                step_r: trail.step_r,
                armed: false,
            }),
            stop_manual: false,
            pending: None,
            step: 0,
            ticks: 0,
            done: false,
        }
    }

    /// The price the position closes at: bid for a long, ask for a short.
    fn close_price(&self, tick: &Tick) -> f64 {
        match self.side {
            PlanSide::Long => tick.bid,
            PlanSide::Short => tick.ask,
        }
    }

    /// Has the price reached `level`? A long rises to a take, a short falls to
    /// one; the same helper reads the BE trigger.
    fn reached(&self, price: f64, level: f64) -> bool {
        match self.side {
            PlanSide::Long => price >= level,
            PlanSide::Short => price <= level,
        }
    }

    /// Would `candidate` be closer to profit than the live stop? A broker
    /// stop never loosens, so no move is emitted unless it passes this.
    fn stop_improves(&self, candidate: f64) -> bool {
        match self.side {
            PlanSide::Long => candidate > self.stop,
            PlanSide::Short => candidate < self.stop,
        }
    }

    fn stop_hit(&self, price: f64) -> bool {
        match self.side {
            PlanSide::Long => price <= self.stop,
            PlanSide::Short => price >= self.stop,
        }
    }

    fn next_key(&mut self) -> String {
        self.step += 1;
        format!("{}:{}", self.trade_id, self.step)
    }

    fn emit(&mut self, action: Action) -> ManagerAction {
        ManagerAction {
            key: self.next_key(),
            action,
        }
    }
}

/// The broker accepted a stop move: it is now the live stop.
pub fn ack(state: &mut ManagerState, key: &str) {
    let Some(pending) = state.pending.take() else {
        return;
    };
    if pending.key != key {
        state.pending = Some(pending);
        return;
    }
    state.stop = pending.price;
    if pending.reason == StopReason::Be {
        state.be.done = true;
    }
}

/// The broker refused a stop move, usually "stop too close". Report it and
/// forget the move: the next tick re-emits it, nothing auto-retries here.
pub fn reject(state: &mut ManagerState, key: &str, reason: &str) -> Vec<ManagerAction> {
    let Some(pending) = state.pending.as_ref() else {
        return Vec::new();
    };
    if pending.key != key {
        return Vec::new();
    }
    state.pending = None;
    vec![state.emit(Action::Rejected {
        of: key.to_string(),
        reason: reason.to_string(),
    })]
}

/// The trader dragged the stop. The plan stops touching it from here on.
pub fn manual_stop(state: &mut ManagerState, price: f64) {
    state.stop = price;
    state.stop_manual = true;
    state.pending = None;
}

pub fn on_tick(state: &mut ManagerState, tick: &Tick) -> Vec<ManagerAction> {
    state.ticks += 1;
    let mut out = Vec::new();
    if state.done {
        return out;
    }
    let price = state.close_price(tick);

    // The broker's stop is hit: the position is gone, plan or no plan.
    if state.stop_hit(price) {
        state.done = true;
        out.push(state.emit(Action::Done));
        return out;
    }

    // The best price so far drives both trails.
    state.best = match state.side {
        PlanSide::Long => state.best.max(price),
        PlanSide::Short => state.best.min(price),
    };
    let best = state.best;

    let stop_blocked = state.pending.is_some();

    // BE first: it fires below the partials, so a gap through both orders the
    // stop move before the close.
    if !state.be.done
        && !state.stop_manual
        && !stop_blocked
        && state.reached(price, state.be.trigger_price)
    {
        if state.stop_improves(state.be.stop_price) {
            let key = state.next_key();
            out.push(ManagerAction {
                key: key.clone(),
                action: Action::MoveStop {
                    price: state.be.stop_price,
                },
            });
            state.pending = Some(PendingStop {
                key,
                price: state.be.stop_price,
                reason: StopReason::Be,
            });
        } else {
            // The trail already sits at or beyond breakeven: the BE intent is
            // met, and moving to the BE price would loosen the stop (54.4).
            state.be.done = true;
        }
    }

    // Partials in plan order; a gap may fire more than one on the same tick.
    for index in 0..state.partials.len() {
        let (part_price, lots, done) = {
            let part = &state.partials[index];
            (part.price, part.lots, part.done)
        };
        if done || !state.reached(price, part_price) {
            continue;
        }
        state.partials[index].done = true;
        state.open_lots -= lots;
        out.push(state.emit(Action::ClosePart { lots }));
    }

    // A trailing take replaces the fixed one: it arms once the price is
    // `step_r` R in profit, follows the best, never loosens, and closes the
    // remainder on a retrace.
    if let Some(trail) = state.trail_take.as_ref() {
        let step_r = trail.step_r;
        let mut armed = trail.armed;
        let candidate = match state.side {
            PlanSide::Long => best - step_r * state.risk,
            PlanSide::Short => best + step_r * state.risk,
        };
        let in_profit = match state.side {
            PlanSide::Long => candidate >= state.entry,
            PlanSide::Short => candidate <= state.entry,
        };
        let improves = match state.side {
            PlanSide::Long => candidate > state.take.price,
            PlanSide::Short => candidate < state.take.price,
        };
        // The first move arms the trail and takes over from the fixed take;
        // after that it only follows the best price.
        let moves = in_profit && (!armed || improves);
        if moves {
            state.take.price = candidate;
            armed = true;
        }
        let retraced = match state.side {
            PlanSide::Long => price <= state.take.price,
            PlanSide::Short => price >= state.take.price,
        };
        if armed && retraced && !state.take.done {
            state.take.done = true;
            let lots = state.open_lots;
            state.open_lots -= lots;
            out.push(state.emit(Action::ClosePart { lots }));
        } else if moves {
            out.push(state.emit(Action::MoveTake { price: candidate }));
        }
        if let Some(trail) = state.trail_take.as_mut() {
            trail.armed = armed;
        }
    } else if !state.take.done && state.reached(price, state.take.price) {
        state.take.done = true;
        let lots = state.open_lots;
        state.open_lots -= lots;
        out.push(state.emit(Action::ClosePart { lots }));
    }

    // Trailing stop: follow the best price, never loosen.
    if let Some(trail) = state.trail.as_ref() {
        let step_r = trail.step_r;
        let candidate = match state.side {
            PlanSide::Long => best - step_r * state.risk,
            PlanSide::Short => best + step_r * state.risk,
        };
        if state.stop_improves(candidate) && !state.stop_manual && state.pending.is_none() {
            let key = state.next_key();
            out.push(ManagerAction {
                key: key.clone(),
                action: Action::MoveStop { price: candidate },
            });
            state.pending = Some(PendingStop {
                key,
                price: candidate,
                reason: StopReason::Trail,
            });
        }
    }

    if state.open_lots <= 1e-9 && !state.done {
        state.done = true;
        out.push(state.emit(Action::Done));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sizing::InstrumentSpec;
    use crate::tradeplan::{PlanInput, TradePlan};

    #[derive(Deserialize)]
    struct Case {
        name: String,
        note: String,
        #[serde(rename = "tradeId")]
        trade_id: String,
        plan: TradePlan,
        input: PlanInput,
        steps: Vec<Step>,
    }

    #[derive(Deserialize)]
    struct Step {
        #[serde(default)]
        tick: Option<Tick>,
        #[serde(default)]
        ack: bool,
        #[serde(default)]
        reject: Option<String>,
        #[serde(default, rename = "manualStop")]
        manual_stop: Option<f64>,
        #[serde(default)]
        restart: bool,
        #[serde(default)]
        expect: Vec<ExpectedAction>,
    }

    #[derive(Deserialize)]
    struct ExpectedAction {
        kind: String,
        #[serde(default)]
        lots: Option<f64>,
        #[serde(default)]
        price: Option<f64>,
        #[serde(default)]
        of: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    fn fixture() -> Fixture {
        let raw = include_str!("../../../fixtures/manage/cases.json");
        serde_json::from_str(raw).expect("manage fixtures parse")
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn check(actions: &[ManagerAction], expected: &[ExpectedAction], case: &str) -> usize {
        assert_eq!(actions.len(), expected.len(), "{case}: action count");
        for (action, wanted) in actions.iter().zip(expected) {
            match (&action.action, wanted.kind.as_str()) {
                (Action::ClosePart { lots }, "ClosePart") => {
                    assert!(close(*lots, wanted.lots.unwrap()), "{case}: close lots")
                }
                (Action::MoveStop { price }, "MoveStop") => {
                    assert!(close(*price, wanted.price.unwrap()), "{case}: stop price")
                }
                (Action::MoveTake { price }, "MoveTake") => {
                    assert!(close(*price, wanted.price.unwrap()), "{case}: take price")
                }
                (Action::Rejected { of, reason }, "Rejected") => {
                    assert_eq!(Some(of), wanted.of.as_ref(), "{case}: rejected of");
                    assert_eq!(Some(reason), wanted.reason.as_ref(), "{case}: reason");
                }
                (Action::Done, "Done") => {}
                (action, kind) => panic!("{case}: expected {kind}, got {action:?}"),
            }
        }
        actions.len()
    }

    #[test]
    fn every_case_carries_its_arithmetic() {
        for case in fixture().cases {
            assert!(
                case.note.len() > 20 && case.note.contains('='),
                "{}: note must show the arithmetic, got {:?}",
                case.name,
                case.note
            );
        }
    }

    #[test]
    fn tick_sequences_match_the_shared_fixtures() {
        for case in fixture().cases {
            let mut state = ManagerState::start(&case.trade_id, &case.plan, &case.input);
            // No action may reuse a key, and every key is `trade-id:step`.
            let mut last_step = 0u64;
            let mut last_key = String::new();
            for (index, step) in case.steps.iter().enumerate() {
                let actions = if let Some(tick) = &step.tick {
                    on_tick(&mut state, tick)
                } else if step.ack {
                    // Acknowledge the stop that is actually waiting, not
                    // whichever action happened to be emitted last.
                    if let Some(pending) = state.pending.as_ref() {
                        let key = pending.key.clone();
                        ack(&mut state, &key);
                    }
                    Vec::new()
                } else if let Some(reason) = &step.reject {
                    reject(&mut state, &last_key, reason)
                } else if let Some(price) = step.manual_stop {
                    manual_stop(&mut state, price);
                    Vec::new()
                } else if step.restart {
                    // A restart round-trips the state; the next tick must not
                    // repeat an action the old instance already emitted.
                    let json = serde_json::to_string(&state).expect("state serialises");
                    state = serde_json::from_str(&json).expect("state parses back");
                    Vec::new()
                } else {
                    panic!("{}: step {index} has no event", case.name)
                };

                for action in &actions {
                    let suffix = action
                        .key
                        .strip_prefix(&format!("{}:", case.trade_id))
                        .expect("key starts with the trade id");
                    let step_number: u64 = suffix.parse().expect("key ends with a step");
                    assert!(
                        step_number == last_step + 1,
                        "{}: key {} out of order after {}",
                        case.name,
                        action.key,
                        last_step
                    );
                    last_step = step_number;
                    last_key = action.key.clone();
                }
                check(&actions, &step.expect, &case.name);
            }
        }
    }

    #[test]
    fn state_survives_json() {
        let plan = TradePlan::default();
        let input = PlanInput {
            side: PlanSide::Long,
            entry: 1.1,
            stop: 1.095,
            lots: 1.0,
            spec: InstrumentSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
            },
        };
        let mut state = ManagerState::start("t", &plan, &input);
        let json = serde_json::to_string(&state).unwrap();
        let mut restored: ManagerState = serde_json::from_str(&json).unwrap();
        assert_eq!(state, restored);
        let tick = Tick {
            bid: 1.106,
            ask: 1.1061,
            time: 1,
        };
        let a = on_tick(&mut state, &tick);
        let b = on_tick(&mut restored, &tick);
        assert_eq!(a, b);
    }
}
