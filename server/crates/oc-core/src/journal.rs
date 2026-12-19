//! The trade journal's pure half (docs/ROADMAP.md → 42.1, docs/JOURNAL.md).
//!
//! One trade is a set of fills: entries, adds, partial exits and the final exit.
//! `build_trade` folds them into the row the journal stores. It is pure so the
//! same arithmetic runs in a test, in the server and — later — in the browser
//! preview of an import.
//!
//! Money is the account currency; prices are display prices here and ticks in
//! the table. A fill that carries the venue's own gross keeps it: the venue
//! knows its contract size and rounding better than tick arithmetic does.

use serde::{Deserialize, Serialize};

use crate::broker::Side;
use crate::stepper::Anchor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FillKind {
    Entry,
    Add,
    Partial,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TradeStatus {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub ts: i64,
    pub kind: FillKind,
    /// The side of this execution: an exit of a buy is a sell.
    pub side: Side,
    pub price: f64,
    pub lots: f64,
    /// The venue's gross for this fill, when it gave one.
    #[serde(default)]
    pub gross: Option<f64>,
    #[serde(default)]
    pub commission: f64,
    #[serde(default)]
    pub swap: f64,
    /// The venue did not state this fill's costs: the numbers above are 0
    /// because nothing was said, not because the fill was free (70.17).
    #[serde(default)]
    pub costs_unknown: bool,
    /// The venue did not state when this entry happened; `ts` is only a
    /// placeholder (70.26 (5)).
    #[serde(default)]
    pub entry_time_unknown: bool,
}

/// Which weekday carries the weekend's financing (ROADMAP 56.15). Forex and
/// metals triple the Wednesday rollover — the broker convention that carries
/// the weekend for a book whose value date rolls on Wednesday; an index or a
/// futures-like CFD triples Friday; crypto has no triple and charges every
/// calendar day instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripleDay {
    None,
    Wednesday,
    Friday,
}

/// Financing per rollover, as data on the symbol spec: the 56.4a anchor whose
/// open is charged, the weekday that carries the weekend, and whether Saturday
/// and Sunday charge at all. A spec without one is charged the forex default,
/// and the close that does it names `swap_profile_default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapProfile {
    pub rollover_anchor: Anchor,
    pub triple_day: TripleDay,
    pub weekend_nights: bool,
}

impl SwapProfile {
    pub const FOREX: Self = Self {
        rollover_anchor: Anchor::CalendarDay,
        triple_day: TripleDay::Wednesday,
        weekend_nights: false,
    };
    /// Indices and futures-like CFDs: the 17:00 New York calendar open (a
    /// futures market keeps its own 18:00 anchor, which `for_symbol` reads
    /// from the category), Friday carrying the weekend.
    pub const INDEX: Self = Self {
        rollover_anchor: Anchor::CalendarDay,
        triple_day: TripleDay::Friday,
        weekend_nights: false,
    };
    /// Crypto: UTC midnight, no triple, every calendar day including the
    /// weekend.
    pub const CRYPTO: Self = Self {
        rollover_anchor: Anchor::UtcDay,
        triple_day: TripleDay::None,
        weekend_nights: true,
    };

    /// The default for a cost class (`oc_core::costs::class_of`). A class this
    /// does not know — `other` — is charged as forex.
    pub fn for_class(class: &str) -> Self {
        match class {
            "index" => Self::INDEX,
            "crypto" => Self::CRYPTO,
            _ => Self::FOREX,
        }
    }

    /// The profile of one instrument: the anchor is the symbol's own 56.4a
    /// anchor (so financing and its candles share a calendar), the class
    /// decides the triple day and the weekend rule. `None` in `class` means
    /// the class was not known, and the triple follows the anchor's class.
    pub fn for_symbol(category: &str, source: Option<&str>, class: Option<&str>) -> Self {
        let base = match class {
            Some(class) => Self::for_class(class),
            None => match Anchor::for_symbol(category, source) {
                Anchor::UtcDay => Self::CRYPTO,
                Anchor::FuturesDay => Self::INDEX,
                Anchor::CalendarDay => Self::FOREX,
            },
        };
        Self {
            rollover_anchor: Anchor::for_symbol(category, source),
            ..base
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SymbolSpec {
    pub tick_size: f64,
    /// Money per tick per lot, as `/api/symbols` serves it.
    pub tick_value: f64,
    pub contract_size: f64,
    /// The swap profile of 56.15; `None` on a spec that predates it or that a
    /// caller built without a class, which the broker charges as forex.
    #[serde(default)]
    pub swap: Option<SwapProfile>,
}

impl SymbolSpec {
    /// Money at risk between `entry` and `stop` for `lots`: the distance in
    /// ticks times the tick value. Shared by the journal's R-multiple (42.x)
    /// and a draft's risk preview (51.6); one formula, not three.
    pub fn risk_amount(&self, lots: f64, entry: f64, stop: f64) -> f64 {
        (entry - stop).abs() / self.tick_size * self.tick_value * lots
    }
}

/// The worst and the best price the trade saw while it was open (42.4).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Excursion {
    /// The most adverse price: a long's lowest low, a short's highest high.
    pub mae: f64,
    /// The most favourable price: a long's highest high, a short's lowest low.
    pub mfe: f64,
}

/// MAE and MFE from bars that overlap the trade. A long suffers at the low and
/// gains at the high; a short is the mirror. `None` without bars: an unknown
/// excursion is absent, never zero.
pub fn excursions(side: Side, bars: &[(f64, f64)]) -> Option<Excursion> {
    let mut iter = bars.iter();
    let (first_high, first_low) = *iter.next()?;
    let (mut high, mut low) = (first_high, first_low);
    for (bar_high, bar_low) in iter {
        high = high.max(*bar_high);
        low = low.min(*bar_low);
    }
    Some(match side {
        Side::Buy => Excursion {
            mae: low,
            mfe: high,
        },
        Side::Sell => Excursion {
            mae: high,
            mfe: low,
        },
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuiltTrade {
    pub side: Side,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub status: TradeStatus,
    pub hold_seconds: Option<i64>,
    pub lots_total: f64,
    pub entry_avg: f64,
    pub exit_avg: Option<f64>,
    pub gross: f64,
    pub commission: f64,
    pub swap: f64,
    pub net: f64,
    pub risk_amount: Option<f64>,
    pub r_multiple: Option<f64>,
    /// Any fill whose costs the venue left unsaid (70.17).
    pub costs_unknown: bool,
    /// The entry fill's time is unknown, so hold time is unknown (70.26 (5)).
    pub entry_time_unknown: bool,
}

/// Fold fills into one trade. Fills may arrive out of order; the first by time
/// decides the side. `initial_stop` is the stop the trade was planned with.
pub fn build_trade(
    fills: &[Fill],
    spec: &SymbolSpec,
    initial_stop: Option<f64>,
) -> Result<BuiltTrade, String> {
    if fills.is_empty() {
        return Err("a trade needs at least one fill".into());
    }
    if spec.tick_size <= 0.0 || spec.tick_value <= 0.0 {
        return Err("symbol spec needs a positive tick size and tick value".into());
    }
    let mut ordered: Vec<&Fill> = fills.iter().collect();
    ordered.sort_by_key(|fill| fill.ts);

    let entry = ordered
        .iter()
        .find(|fill| matches!(fill.kind, FillKind::Entry))
        .ok_or_else(|| "a trade needs an entry fill".to_string())?;
    let side = entry.side;

    let mut lots_in = 0.0;
    let mut notional_in = 0.0;
    let mut lots_out = 0.0;
    let mut notional_out = 0.0;
    let mut closed_at: Option<i64> = None;
    let mut commission = 0.0;
    let mut swap = 0.0;
    let mut gross = 0.0;
    let entry_avg = {
        for fill in &ordered {
            if matches!(fill.kind, FillKind::Entry | FillKind::Add) {
                lots_in += fill.lots;
                notional_in += fill.price * fill.lots;
            }
        }
        if lots_in <= 0.0 {
            return Err("a trade needs a positive entry size".into());
        }
        notional_in / lots_in
    };

    // The average entry the exiting fill saw: entries and adds only count
    // from their own time on, so an add after a partial does not revalue it.
    let mut open_lots = 0.0;
    let mut open_notional = 0.0;
    let mut entry_at_exit = entry_avg;
    for fill in &ordered {
        commission += fill.commission;
        swap += fill.swap;
        match fill.kind {
            FillKind::Entry | FillKind::Add => {
                open_lots += fill.lots;
                open_notional += fill.price * fill.lots;
                entry_at_exit = open_notional / open_lots;
                continue;
            }
            FillKind::Partial | FillKind::Exit => {
                // The exit closes lots at the average they had, so the
                // average of the lots still open does not move: shrink both
                // the lots and the notional by the average (70.19). Folding
                // exits into nothing valued a later exit at the average of
                // entries that were already closed.
                let average = if open_lots > 0.0 {
                    open_notional / open_lots
                } else {
                    entry_at_exit
                };
                open_lots -= fill.lots;
                if open_lots <= 1e-12 {
                    open_lots = 0.0;
                    open_notional = 0.0;
                } else {
                    open_notional -= average * fill.lots;
                    entry_at_exit = open_notional / open_lots;
                }
            }
        }
        lots_out += fill.lots;
        notional_out += fill.price * fill.lots;
        closed_at = Some(fill.ts);
        gross += match fill.gross {
            Some(gross) => gross,
            None => {
                let ticks = match side {
                    Side::Buy => (fill.price - entry_at_exit) / spec.tick_size,
                    Side::Sell => (entry_at_exit - fill.price) / spec.tick_size,
                };
                ticks * spec.tick_value * fill.lots
            }
        };
    }

    let is_closed = lots_out >= lots_in - 1e-9;
    let (status, closed_at) = if is_closed {
        (TradeStatus::Closed, closed_at)
    } else {
        (TradeStatus::Open, None)
    };
    let opened_at = entry.ts;
    let entry_time_unknown = entry.entry_time_unknown;
    let hold_seconds = if entry_time_unknown {
        None
    } else {
        closed_at.map(|closed_at| closed_at - opened_at)
    };
    let exit_avg = (lots_out > 0.0).then(|| notional_out / lots_out);
    let net = gross + commission + swap;
    let costs_unknown = ordered.iter().any(|fill| fill.costs_unknown);

    let (risk_amount, r_multiple) = match initial_stop {
        Some(stop) => {
            let risk = spec.risk_amount(lots_in, entry_avg, stop);
            let r = (status == TradeStatus::Closed && risk > 0.0).then(|| net / risk);
            (Some(risk), r)
        }
        None => (None, None),
    };

    Ok(BuiltTrade {
        side,
        opened_at,
        closed_at,
        status,
        hold_seconds,
        lots_total: lots_in,
        entry_avg,
        exit_avg,
        gross,
        commission,
        swap,
        net,
        risk_amount,
        r_multiple,
        costs_unknown,
        entry_time_unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        note: String,
        spec: SymbolSpec,
        initial_stop: Option<f64>,
        fills: Vec<Fill>,
        expected: Expected,
    }

    #[derive(Deserialize)]
    struct Expected {
        side: Side,
        status: TradeStatus,
        opened_at: i64,
        closed_at: Option<i64>,
        hold_seconds: Option<i64>,
        lots_total: f64,
        entry_avg: f64,
        exit_avg: Option<f64>,
        gross: f64,
        commission: f64,
        swap: f64,
        net: f64,
        risk_amount: Option<f64>,
        r_multiple: Option<f64>,
    }

    #[derive(Deserialize)]
    struct Fixtures {
        cases: Vec<Case>,
    }

    fn close(left: f64, right: f64, case: &str, field: &str) {
        assert!(
            (left - right).abs() < 1e-6,
            "{case}: {field} is {left}, expected {right}"
        );
    }

    fn close_opt(left: Option<f64>, right: Option<f64>, case: &str, field: &str) {
        match (left, right) {
            (Some(left), Some(right)) => close(left, right, case, field),
            (None, None) => {}
            _ => panic!("{case}: {field} is {left:?}, expected {right:?}"),
        }
    }

    #[test]
    fn the_fixtures_hold() {
        let fixtures: Fixtures =
            serde_json::from_str(include_str!("../../../fixtures/journal/cases.json"))
                .expect("fixtures");
        assert_eq!(fixtures.cases.len(), 10);
        for case in &fixtures.cases {
            assert!(!case.note.trim().is_empty(), "{} has no note", case.name);
            let built = build_trade(&case.fills, &case.spec, case.initial_stop)
                .unwrap_or_else(|error| panic!("{}: {error}", case.name));
            let want = &case.expected;
            assert_eq!(built.side, want.side, "{}: side", case.name);
            assert_eq!(built.status, want.status, "{}: status", case.name);
            assert_eq!(built.opened_at, want.opened_at, "{}: opened_at", case.name);
            assert_eq!(built.closed_at, want.closed_at, "{}: closed_at", case.name);
            assert_eq!(
                built.hold_seconds, want.hold_seconds,
                "{}: hold_seconds",
                case.name
            );
            close(built.lots_total, want.lots_total, &case.name, "lots_total");
            close(built.entry_avg, want.entry_avg, &case.name, "entry_avg");
            close_opt(built.exit_avg, want.exit_avg, &case.name, "exit_avg");
            close(built.gross, want.gross, &case.name, "gross");
            close(built.commission, want.commission, &case.name, "commission");
            close(built.swap, want.swap, &case.name, "swap");
            close(built.net, want.net, &case.name, "net");
            close_opt(
                built.risk_amount,
                want.risk_amount,
                &case.name,
                "risk_amount",
            );
            close_opt(built.r_multiple, want.r_multiple, &case.name, "r_multiple");
        }
    }

    /// 70.3: the average entry of an earlier exit is the average at that
    /// exit, not the one after a later add. Folding every Entry/Add first
    /// valued the first partial at a price it never had.
    #[test]
    fn a_partial_exit_uses_the_average_entry_at_its_own_time() {
        let spec = SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        };
        let fill = |ts: i64, kind: FillKind, side: Side, price: f64, lots: f64| Fill {
            ts,
            kind,
            side,
            price,
            lots,
            gross: None,
            commission: 0.0,
            swap: 0.0,
            costs_unknown: false,
            entry_time_unknown: false,
        };
        let fills = vec![
            fill(1, FillKind::Entry, Side::Buy, 1.1000, 1.0),
            fill(2, FillKind::Partial, Side::Sell, 1.1100, 0.5),
            fill(3, FillKind::Add, Side::Buy, 1.2000, 1.0),
            fill(4, FillKind::Exit, Side::Sell, 1.1200, 1.5),
        ];
        let built = build_trade(&fills, &spec, None).expect("trade");
        // 0.5 lots from 1.1000 to 1.1100: 100 ticks * 10 * 0.5 = 500.
        // The exit comes after an add, so its basis is the average of the lots
        // still open: 0.5 at 1.1000 plus 1.0 at 1.2000 = 1.75 / 1.5 = 1.1667.
        // 1.5 lots from 1.1667 to 1.1200: -466.67 ticks * 10 * 1.5 = -7000.
        // Total -6500, the same as FIFO and the cost-basis identity.
        assert!((built.gross + 6500.0).abs() < 1e-6, "{}", built.gross);
    }

    /// 70.19: a trade that ends flat books the exit notional minus the entry
    /// notional, in ticks, whatever order the partials and adds came in. The
    /// walk got this wrong after an exit that was not matched by an add: the
    /// open lots and notional never shrank.
    #[test]
    fn a_flat_trade_gross_is_exit_minus_entry_notional() {
        let spec = SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        };
        let fill = |ts: i64, kind: FillKind, side: Side, ticks: i64, lots: f64| Fill {
            ts,
            kind,
            side,
            price: 1.1000 + ticks as f64 * 0.0001,
            lots,
            gross: None,
            commission: 0.0,
            swap: 0.0,
            costs_unknown: false,
            entry_time_unknown: false,
        };
        let mut checked = 0;
        for side in [Side::Buy, Side::Sell] {
            let closing = match side {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            };
            for entry_ticks in [-5, 0, 7] {
                for partial_ticks in [-3, 4] {
                    for add_ticks in [-6, 3] {
                        for exit_ticks in [-2, 5] {
                            for (partial, add) in [
                                (None, None),
                                (Some(0.4), None),
                                (None, Some(0.5)),
                                (Some(0.4), Some(0.5)),
                                (Some(0.4), Some(1.0)),
                            ] {
                                let mut fills =
                                    vec![fill(1, FillKind::Entry, side, entry_ticks, 1.0)];
                                if let Some(lots) = partial {
                                    fills.push(fill(
                                        2,
                                        FillKind::Partial,
                                        closing,
                                        partial_ticks,
                                        lots,
                                    ));
                                }
                                if let Some(lots) = add {
                                    fills.push(fill(3, FillKind::Add, side, add_ticks, lots));
                                }
                                let total = 1.0 + add.unwrap_or(0.0);
                                fills.push(fill(
                                    4,
                                    FillKind::Exit,
                                    closing,
                                    exit_ticks,
                                    total - partial.unwrap_or(0.0),
                                ));
                                let built = build_trade(&fills, &spec, None).expect("trade");
                                assert_eq!(built.status, TradeStatus::Closed);

                                let entry_notional: f64 = fills
                                    .iter()
                                    .filter(|fill| {
                                        matches!(fill.kind, FillKind::Entry | FillKind::Add)
                                    })
                                    .map(|fill| fill.price * fill.lots)
                                    .sum();
                                let exit_notional: f64 = fills
                                    .iter()
                                    .filter(|fill| {
                                        matches!(fill.kind, FillKind::Partial | FillKind::Exit)
                                    })
                                    .map(|fill| fill.price * fill.lots)
                                    .sum();
                                let expected = match side {
                                    Side::Buy => exit_notional - entry_notional,
                                    Side::Sell => entry_notional - exit_notional,
                                } / spec.tick_size
                                    * spec.tick_value;
                                assert!(
                                    (built.gross - expected).abs() < 1e-6 * expected.abs().max(1.0),
                                    "{side:?} entry {entry_ticks} partial {partial:?} add \
                                     {add:?} exit {exit_ticks}: gross {} expected {expected}",
                                    built.gross
                                );
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 240);
    }

    #[test]
    fn a_trade_needs_a_fill_and_an_entry() {
        let spec = SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        };
        assert!(build_trade(&[], &spec, None).is_err());
        let exit_only = Fill {
            ts: 1,
            kind: FillKind::Exit,
            side: Side::Sell,
            price: 1.1,
            lots: 1.0,
            gross: None,
            commission: 0.0,
            swap: 0.0,
            costs_unknown: false,
            entry_time_unknown: false,
        };
        assert!(build_trade(&[exit_only], &spec, None).is_err());
    }
}

#[cfg(test)]
mod excursion_tests {
    use super::*;

    /// A plain reference fold, written the long way, so the optimised walk
    /// above has something independent to agree with.
    fn reference(side: Side, bars: &[(f64, f64)]) -> Option<Excursion> {
        if bars.is_empty() {
            return None;
        }
        let mut mae = bars[0].1;
        let mut mfe = bars[0].0;
        for (high, low) in bars.iter().skip(1) {
            let (high, low) = (*high, *low);
            if high > mfe {
                mfe = high;
            }
            if low < mae {
                mae = low;
            }
        }
        Some(match side {
            Side::Buy => Excursion { mae, mfe },
            Side::Sell => Excursion { mae: mfe, mfe: mae },
        })
    }

    #[test]
    fn the_extremes_match_a_reference_loop() {
        let mut bars = Vec::new();
        for index in 0..500 {
            let base = 1.1 + (index as f64 * 0.37).sin() * 0.004;
            bars.push((base + 0.0003, base - 0.0002));
        }
        for side in [Side::Buy, Side::Sell] {
            let want = reference(side, &bars);
            assert_eq!(excursions(side, &bars), want);
        }
        assert_eq!(excursions(Side::Buy, &[]), None);
    }

    #[test]
    fn a_long_suffers_at_the_low_and_a_short_at_the_high() {
        let bars = [(101.0, 99.0), (103.0, 100.0)];
        assert_eq!(
            excursions(Side::Buy, &bars),
            Some(Excursion {
                mae: 99.0,
                mfe: 103.0
            })
        );
        assert_eq!(
            excursions(Side::Sell, &bars),
            Some(Excursion {
                mae: 103.0,
                mfe: 99.0
            })
        );
    }
}
