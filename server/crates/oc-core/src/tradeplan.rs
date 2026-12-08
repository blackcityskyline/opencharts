//! `TradePlan`: the saved scheme for managing a trade (docs/TRADE_TOOL.md →
//! «Схема сделки»). A plan is levels in R and volume shares; `plan_levels`
//! turns it into absolute prices and lot sizes for one trade.
//!
//! Mirrors `src/lib/trade-plan.ts`; both suites read
//! `server/fixtures/tradeplan/cases.json`.

use serde::{Deserialize, Serialize};

use crate::sizing::{round6, step_decimals, InstrumentSpec};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PlanSide {
    Long,
    Short,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanTake {
    pub r: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PlanPartial {
    pub r: f64,
    pub share: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanBe {
    pub trigger_r: f64,
    #[serde(default)]
    pub move_to_r: Option<f64>,
    #[serde(default)]
    pub ticks: Option<f64>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrailStep {
    pub step_r: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TradePlan {
    pub take: PlanTake,
    #[serde(default)]
    pub partials: Vec<PlanPartial>,
    pub be: PlanBe,
    #[serde(default)]
    pub trail_stop: Option<TrailStep>,
    #[serde(default)]
    pub trail_take: Option<TrailStep>,
}

impl Default for TradePlan {
    /// The reference scheme from the Magic Entry description.
    fn default() -> Self {
        TradePlan {
            take: PlanTake { r: 3.0 },
            partials: vec![
                PlanPartial {
                    r: 1.0,
                    share: 1.0 / 3.0,
                },
                PlanPartial {
                    r: 2.0,
                    share: 1.0 / 3.0,
                },
            ],
            be: PlanBe {
                trigger_r: 0.8,
                move_to_r: Some(0.0),
                ticks: None,
            },
            trail_stop: None,
            trail_take: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanInput {
    pub side: PlanSide,
    pub entry: f64,
    pub stop: f64,
    pub lots: f64,
    pub spec: InstrumentSpec,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanPart {
    pub r: f64,
    pub price: f64,
    pub lots: f64,
    /// The share floored below `min_lot`; its volume stayed with the take.
    pub merged: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanTakeOut {
    pub r: f64,
    pub price: f64,
    pub lots: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanBeOut {
    pub trigger_price: f64,
    pub stop_price: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanLevels {
    pub side: PlanSide,
    pub entry: f64,
    pub stop: f64,
    pub take: PlanTakeOut,
    pub partials: Vec<PlanPart>,
    pub be: PlanBeOut,
}

fn round_to_step(lots: f64, step: f64) -> f64 {
    let scale = 10f64.powi(step_decimals(step));
    round6((lots * scale).round() / scale)
}

/// Floor to a whole lot step; the 1e-9 only undoes binary noise.
fn floor_to_step(lots: f64, step: f64) -> f64 {
    round6((lots / step + 1e-9).floor() * step)
}

pub fn plan_levels(plan: &TradePlan, input: &PlanInput) -> PlanLevels {
    let direction = match input.side {
        PlanSide::Long => 1.0,
        PlanSide::Short => -1.0,
    };
    let risk = (input.entry - input.stop).abs();
    let at = |r: f64| round6(input.entry + direction * r * risk);

    let mut partials = Vec::with_capacity(plan.partials.len());
    let mut remaining = input.lots;
    for partial in &plan.partials {
        let want = floor_to_step(partial.share * input.lots, input.spec.lot_step);
        if want < input.spec.min_lot {
            partials.push(PlanPart {
                r: partial.r,
                price: at(partial.r),
                lots: 0.0,
                merged: true,
            });
            continue;
        }
        remaining = round_to_step(remaining - want, input.spec.lot_step);
        partials.push(PlanPart {
            r: partial.r,
            price: at(partial.r),
            lots: want,
            merged: false,
        });
    }

    let moved = match (plan.be.move_to_r, plan.be.ticks) {
        (Some(move_to_r), _) => input.entry + direction * move_to_r * risk,
        (None, ticks) => input.entry + direction * ticks.unwrap_or(0.0) * input.spec.tick_size,
    };

    PlanLevels {
        side: input.side,
        entry: input.entry,
        stop: input.stop,
        take: PlanTakeOut {
            r: plan.take.r,
            price: at(plan.take.r),
            lots: round_to_step(remaining, input.spec.lot_step),
        },
        partials,
        be: PlanBeOut {
            trigger_price: at(plan.be.trigger_r),
            stop_price: round6(moved),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        note: String,
        #[serde(default)]
        plan: Option<TradePlan>,
        input: PlanInput,
        expect: Expect,
    }

    #[derive(Deserialize)]
    struct Expect {
        partials: Vec<ExpectPart>,
        take: ExpectTake,
        be: ExpectBe,
    }

    #[derive(Deserialize)]
    struct ExpectPart {
        r: f64,
        price: f64,
        lots: f64,
        merged: bool,
    }

    #[derive(Deserialize)]
    struct ExpectTake {
        r: f64,
        price: f64,
        lots: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectBe {
        trigger_price: f64,
        stop_price: f64,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    fn fixture() -> Fixture {
        let raw = include_str!("../../../fixtures/tradeplan/cases.json");
        serde_json::from_str(raw).expect("tradeplan fixtures parse")
    }

    fn close(actual: f64, wanted: f64) -> bool {
        (actual - wanted).abs() < 1e-9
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
    fn fixtures_match_the_shared_ladder() {
        for case in fixture().cases {
            let plan = case.plan.unwrap_or_default();
            let levels = plan_levels(&plan, &case.input);
            assert_eq!(
                levels.partials.len(),
                case.expect.partials.len(),
                "{}",
                case.name
            );
            for (index, wanted) in case.expect.partials.iter().enumerate() {
                let part = &levels.partials[index];
                assert_eq!(part.r, wanted.r);
                assert!(
                    close(part.price, wanted.price),
                    "{}: PT{} price",
                    case.name,
                    index + 1
                );
                assert!(
                    close(part.lots, wanted.lots),
                    "{}: PT{} lots",
                    case.name,
                    index + 1
                );
                assert_eq!(
                    part.merged,
                    wanted.merged,
                    "{}: PT{} merged",
                    case.name,
                    index + 1
                );
            }
            assert_eq!(levels.take.r, case.expect.take.r);
            assert!(
                close(levels.take.price, case.expect.take.price),
                "{}: take price",
                case.name
            );
            assert!(
                close(levels.take.lots, case.expect.take.lots),
                "{}: take lots",
                case.name
            );
            assert!(
                close(levels.be.trigger_price, case.expect.be.trigger_price),
                "{}: BE trigger",
                case.name
            );
            assert!(
                close(levels.be.stop_price, case.expect.be.stop_price),
                "{}: BE stop",
                case.name
            );

            let placed =
                levels.partials.iter().map(|part| part.lots).sum::<f64>() + levels.take.lots;
            assert!(
                close(placed, case.input.lots),
                "{}: {} lots placed of {}",
                case.name,
                placed,
                case.input.lots
            );
        }
    }

    #[test]
    fn mirrors_a_long_and_a_short_around_the_entry() {
        let input = |side: PlanSide, stop: f64| PlanInput {
            side,
            entry: 100.0,
            stop,
            lots: 1.0,
            spec: InstrumentSpec {
                tick_size: 0.01,
                tick_value: 1.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
            },
        };
        let plan = TradePlan::default();
        let long = plan_levels(&plan, &input(PlanSide::Long, 99.0));
        let short = plan_levels(&plan, &input(PlanSide::Short, 101.0));
        assert!(close(long.take.price, 103.0));
        assert!(close(short.take.price, 97.0));
        let long_prices: Vec<f64> = long.partials.iter().map(|part| part.price).collect();
        let short_prices: Vec<f64> = short.partials.iter().map(|part| part.price).collect();
        assert!(close(long_prices[0], 101.0) && close(long_prices[1], 102.0));
        assert!(close(short_prices[0], 99.0) && close(short_prices[1], 98.0));
    }
}
