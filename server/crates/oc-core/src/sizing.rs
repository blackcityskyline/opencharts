//! Position sizing from a risk budget (docs/TRADE_TOOL.md → «Формула размера»).
//!
//! The same arithmetic lives in `src/lib/sizing.ts`; both suites read
//! `server/fixtures/sizing/cases.json`, so a changed formula fails in both.
//! Pure: no I/O, no broker, builds for wasm.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RiskKind {
    Percent,
    Amount,
    /// `value` is the lot size; the real risk is what it reports.
    #[serde(rename = "fixedLots")]
    FixedLots,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RiskBase {
    Balance,
    Equity,
}

fn default_base() -> RiskBase {
    RiskBase::Balance
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizingRisk {
    pub kind: RiskKind,
    pub value: f64,
    #[serde(default = "default_base")]
    pub base: RiskBase,
}

/// The terminal's own lot rule, used when the venue did not send one.
pub const DEFAULT_LOT_STEP: f64 = 0.01;
pub const DEFAULT_MIN_LOT: f64 = 0.01;
pub const DEFAULT_MAX_LOT: f64 = 100.0;

/// The venue's own lot grid and stop distance for one symbol (57.3). A zero
/// field means the venue did not say; [`LotRules::resolved`] fills it with the
/// terminal's default, so a caller never has to branch on "unknown".
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LotRules {
    pub lot_step: f64,
    pub min_lot: f64,
    pub max_lot: f64,
    /// The closest a stop or a take may sit to the entry, in price units.
    pub min_stop: f64,
}

impl LotRules {
    pub fn resolved(self) -> Self {
        Self {
            lot_step: if self.lot_step > 0.0 {
                self.lot_step
            } else {
                DEFAULT_LOT_STEP
            },
            min_lot: if self.min_lot > 0.0 {
                self.min_lot
            } else {
                DEFAULT_MIN_LOT
            },
            max_lot: if self.max_lot > 0.0 {
                self.max_lot
            } else {
                DEFAULT_MAX_LOT
            },
            min_stop: self.min_stop.max(0.0),
        }
    }

    /// `lots` is on the grid and inside the limits the venue gave. `None` when
    /// it is not, naming what broke so the trader sees the venue's rule.
    pub fn check(&self, lots: f64) -> Option<String> {
        let rules = self.resolved();
        if !lots.is_finite() || lots <= 0.0 {
            return Some(format!("{lots} is not a volume"));
        }
        if lots < rules.min_lot - 1e-9 {
            return Some(format!(
                "{lots} lots is below the venue minimum of {}",
                rules.min_lot
            ));
        }
        if lots > rules.max_lot + 1e-9 {
            return Some(format!(
                "{lots} lots is above the venue maximum of {}",
                rules.max_lot
            ));
        }
        let steps = lots / rules.lot_step;
        if (steps - steps.round()).abs() > 1e-6 {
            return Some(format!(
                "{lots} lots is not a multiple of the venue step {}",
                rules.lot_step
            ));
        }
        None
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentSpec {
    pub tick_size: f64,
    /// Money per tick for one lot, already in the account's currency.
    pub tick_value: f64,
    pub lot_step: f64,
    pub min_lot: f64,
    pub max_lot: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizingInput {
    pub risk: SizingRisk,
    pub balance: f64,
    pub equity: f64,
    #[serde(default)]
    pub account_currency: String,
    pub entry: f64,
    pub stop: f64,
    #[serde(default)]
    pub take: Option<f64>,
    pub spec: InstrumentSpec,
    #[serde(default)]
    pub spread_ticks: Option<f64>,
    #[serde(default)]
    pub commission_per_lot_round_turn: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizingError {
    BelowMinLot,
    ZeroDistance,
    AboveMaxLot,
    InvalidSpec,
}

impl SizingError {
    pub fn code(self) -> &'static str {
        match self {
            SizingError::BelowMinLot => "below_min_lot",
            SizingError::ZeroDistance => "zero_distance",
            SizingError::AboveMaxLot => "above_max_lot",
            SizingError::InvalidSpec => "invalid_spec",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SizingOk {
    pub lots: f64,
    pub risk_amount: f64,
    pub stop_ticks: f64,
    pub risk_per_lot: f64,
    /// `lots * risk_per_lot`: what the order actually risks.
    pub actual_risk: f64,
    pub rr: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SizingResult {
    Ok(SizingOk),
    Err(SizingError),
}

/// Six decimals is plenty for money and keeps both languages bit-equal.
pub(crate) fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Decimal places of a lot step (0.001 → 3), by repeated scaling.
pub(crate) fn step_decimals(step: f64) -> i32 {
    let mut decimals = 0;
    let mut scaled = step;
    while decimals < 8 && (scaled.round() - scaled).abs() > 1e-9 {
        scaled *= 10.0;
        decimals += 1;
    }
    decimals
}

pub fn size_position(input: &SizingInput) -> SizingResult {
    let spec = input.spec;

    let distance = (input.entry - input.stop).abs();
    let ticks = distance / spec.tick_size;
    let measured = distance.is_finite() && distance > 0.0 && ticks.is_finite() && ticks > 0.0;
    if !measured {
        return SizingResult::Err(SizingError::ZeroDistance);
    }
    let stop_ticks = round6(ticks) + input.spread_ticks.unwrap_or(0.0);

    let risk_per_lot =
        stop_ticks * spec.tick_value + input.commission_per_lot_round_turn.unwrap_or(0.0);
    if !risk_per_lot.is_finite() || risk_per_lot <= 0.0 {
        return SizingResult::Err(SizingError::InvalidSpec);
    }
    if !spec.lot_step.is_finite() || spec.lot_step <= 0.0 {
        return SizingResult::Err(SizingError::InvalidSpec);
    }

    let decimals = step_decimals(spec.lot_step);
    let scale = 10f64.powi(decimals);
    let to_step = |raw: f64| round6((raw * scale).round() / scale);

    let (lots, risk_amount) = match input.risk.kind {
        RiskKind::FixedLots => {
            // The trader picked the size; the preview reports what it risks.
            // An off-grid size is refused, not silently floored (70.16,
            // finding 14): a venue would reject it, and the preview must say
            // so before the order goes out.
            if !input.risk.value.is_finite() || input.risk.value <= 0.0 {
                return SizingResult::Err(SizingError::InvalidSpec);
            }
            if input.risk.value + 1e-12 < spec.min_lot {
                return SizingResult::Err(SizingError::BelowMinLot);
            }
            if input.risk.value > spec.max_lot + 1e-12 {
                return SizingResult::Err(SizingError::AboveMaxLot);
            }
            let steps = input.risk.value / spec.lot_step;
            if (steps - steps.round()).abs() > 1e-6 {
                return SizingResult::Err(SizingError::InvalidSpec);
            }
            let lots = to_step(steps.round() * spec.lot_step);
            (lots, lots * risk_per_lot)
        }
        RiskKind::Percent | RiskKind::Amount => {
            let risk_amount = match input.risk.kind {
                RiskKind::Percent => {
                    let base = match input.risk.base {
                        RiskBase::Equity => input.equity,
                        RiskBase::Balance => input.balance,
                    };
                    input.risk.value / 100.0 * base
                }
                _ => input.risk.value,
            };
            if !risk_amount.is_finite() {
                return SizingResult::Err(SizingError::InvalidSpec);
            }
            // Floor, not round: the epsilon only undoes binary noise on a step.
            let steps = (risk_amount / risk_per_lot / spec.lot_step + 1e-9).floor();
            (to_step(steps * spec.lot_step), risk_amount)
        }
    };

    if lots + 1e-12 < spec.min_lot {
        return SizingResult::Err(SizingError::BelowMinLot);
    }
    if lots > spec.max_lot + 1e-12 {
        return SizingResult::Err(SizingError::AboveMaxLot);
    }

    let rr = match input.take {
        Some(take) if take.is_finite() => {
            Some(round6((take - input.entry) / (input.entry - input.stop)))
        }
        _ => None,
    };

    SizingResult::Ok(SizingOk {
        lots,
        risk_amount: round6(risk_amount),
        stop_ticks: round6(stop_ticks),
        risk_per_lot: round6(risk_per_lot),
        actual_risk: round6(lots * risk_per_lot),
        rr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        note: String,
        input: SizingInput,
        expect: Expect,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Expect {
        #[serde(default)]
        lots: Option<f64>,
        #[serde(default)]
        risk_amount: Option<f64>,
        #[serde(default)]
        stop_ticks: Option<f64>,
        #[serde(default)]
        risk_per_lot: Option<f64>,
        #[serde(default)]
        actual_risk: Option<f64>,
        #[serde(default)]
        rr: Option<f64>,
        #[serde(default)]
        error: Option<String>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    fn fixture() -> Fixture {
        let raw = include_str!("../../../fixtures/sizing/cases.json");
        serde_json::from_str(raw).expect("sizing fixtures parse")
    }

    fn close(actual: f64, wanted: f64) -> bool {
        (actual - wanted).abs() < 1e-6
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
    fn fixtures_match_the_shared_arithmetic() {
        for case in fixture().cases {
            let result = size_position(&case.input);
            match case.expect.error {
                Some(code) => {
                    let err = match result {
                        SizingResult::Err(err) => err,
                        SizingResult::Ok(ok) => {
                            panic!("{}: expected {code}, got {ok:?}", case.name)
                        }
                    };
                    assert_eq!(err.code(), code, "{}: {}", case.name, case.note);
                }
                None => {
                    let ok = match result {
                        SizingResult::Ok(ok) => ok,
                        SizingResult::Err(err) => {
                            panic!("{}: expected ok, got {}", case.name, err.code())
                        }
                    };
                    let wanted = case.expect;
                    let checks = [
                        ("lots", wanted.lots, ok.lots),
                        ("riskAmount", wanted.risk_amount, ok.risk_amount),
                        ("stopTicks", wanted.stop_ticks, ok.stop_ticks),
                        ("riskPerLot", wanted.risk_per_lot, ok.risk_per_lot),
                        ("actualRisk", wanted.actual_risk, ok.actual_risk),
                    ];
                    for (key, want, got) in checks {
                        if let Some(want) = want {
                            assert!(
                                close(got, want),
                                "{}: {key} = {got}, wanted {want} ({} )",
                                case.name,
                                case.note
                            );
                        }
                    }
                    if let Some(rr) = wanted.rr {
                        assert!(close(ok.rr.unwrap_or(f64::NAN), rr), "{}: rr", case.name);
                    }
                    // The promise of flooring: the real risk never exceeds the budget.
                    assert!(
                        ok.actual_risk <= ok.risk_amount + 1e-9,
                        "{}: risk {} over budget {}",
                        case.name,
                        ok.actual_risk,
                        ok.risk_amount
                    );
                    let steps = ok.lots / case.input.spec.lot_step;
                    assert!(
                        (steps - steps.round()).abs() < 1e-6,
                        "{}: {} is not a lot step multiple",
                        case.name,
                        ok.lots
                    );
                }
            }
        }
    }

    #[test]
    fn a_short_and_a_long_with_the_same_distance_size_the_same() {
        let spec = InstrumentSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            lot_step: 0.01,
            min_lot: 0.01,
            max_lot: 100.0,
        };
        let risk = SizingRisk {
            kind: RiskKind::Percent,
            value: 1.0,
            base: RiskBase::Balance,
        };
        let base = |entry: f64, stop: f64| SizingInput {
            risk: risk.clone(),
            balance: 10_000.0,
            equity: 10_000.0,
            account_currency: "USD".into(),
            entry,
            stop,
            take: None,
            spec,
            spread_ticks: None,
            commission_per_lot_round_turn: None,
        };
        for pair in [(1.1, 1.095), (1.1, 1.105)] {
            match size_position(&base(pair.0, pair.1)) {
                SizingResult::Ok(ok) => assert!(close(ok.lots, 0.2)),
                SizingResult::Err(err) => panic!("expected ok, got {}", err.code()),
            }
        }
    }

    /// 57.3: a size the venue would refuse is named before it is sent.
    #[test]
    fn the_venue_grid_gates_a_lot_size() {
        let rules = LotRules {
            lot_step: 0.1,
            min_lot: 0.1,
            max_lot: 5.0,
            min_stop: 0.0,
        };
        assert!(rules.check(0.3).is_none());
        assert!(rules.check(0.35).expect("off the grid").contains("step"));
        assert!(rules.check(0.05).expect("too small").contains("minimum"));
        assert!(rules.check(6.0).expect("too large").contains("maximum"));
        assert!(rules.check(0.0).is_some());
        assert!(rules.check(f64::NAN).is_some());
        // A silent venue keeps the terminal's own grid.
        let silent = LotRules::default().resolved();
        assert_eq!(silent.lot_step, DEFAULT_LOT_STEP);
        assert_eq!(silent.min_lot, DEFAULT_MIN_LOT);
        assert_eq!(silent.max_lot, DEFAULT_MAX_LOT);
    }
}
