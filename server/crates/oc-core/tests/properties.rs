//! 54.4 — properties of the pure core.
//!
//! These do not replace the shared JSON fixtures (`tests` in `sizing.rs`,
//! `manage.rs`, `sessions.rs`, `stats.rs` read them and so does the TS twin);
//! they cover statements that must hold for *every* input, which a table of
//! examples cannot: a size never exceeds the risk budget, a manager never
//! closes more than the position holds, a stop only ever moves toward profit,
//! a session's UTC edges move by the real DST hour, and the statistics windows
//! never drop a bar the query would count.
//!
//! `proptest` is a dev-dependency of `oc-core` and of nothing else.

use chrono::NaiveDate;
use oc_core::{
    manage::{self, Action, ManagerState, Tick},
    sessions::Session,
    sizing::{size_position, InstrumentSpec, RiskBase, RiskKind, SizingResult, SizingRisk},
    stats::{self, Aggregate, Bar, GroupBy, Metric, Spec, SymbolBars, Unit},
    tradeplan::{PlanBe, PlanInput, PlanPartial, PlanSide, PlanTake, TradePlan},
};
use proptest::prelude::*;

fn date(value: &str) -> NaiveDate {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").expect("a literal date")
}

/// A spec whose every number is plausible for an FX instrument.
fn spec(
    tick_size: f64,
    tick_value: f64,
    lot_step: f64,
    min_lot: f64,
    max_lot: f64,
) -> InstrumentSpec {
    InstrumentSpec {
        tick_size,
        tick_value,
        lot_step,
        min_lot,
        max_lot,
    }
}

proptest! {
    /// The risk budget is a ceiling, not a suggestion. The formula floors the
    /// lots to a whole step, so what the order risks is at most the money the
    /// trader named — compared with the *requested* budget, not with the
    /// rounded number the implementation reports back.
    #[test]
    fn a_size_never_risks_more_than_asked(
        tick_size in prop::sample::select(vec![0.00001, 0.0001, 0.001, 0.01, 0.1]),
        tick_value in 0.01f64..0.1,
        lot_step in prop::sample::select(vec![0.001, 0.01, 0.1]),
        entry in 1.0f64..2.0,
        stop_ticks in 5u32..100,
        percent in 1.0f64..5.0,
        balance in 100_000f64..200_000.0,
        spread_ticks in 0u32..3,
        commission in 0u32..5,
    ) {
        let input = oc_core::sizing::SizingInput {
            risk: SizingRisk {
                kind: RiskKind::Percent,
                value: percent,
                base: RiskBase::Balance,
            },
            balance,
            equity: balance,
            account_currency: "USD".to_owned(),
            entry,
            stop: entry - f64::from(stop_ticks) * tick_size,
            take: None,
            spec: spec(tick_size, tick_value, lot_step, 0.01, 1_000_000.0),
            spread_ticks: Some(f64::from(spread_ticks)),
            commission_per_lot_round_turn: Some(f64::from(commission)),
        };
        // The ranges keep the budget well above one min lot, so a refusal here
        // is a regression, not an expected "below_min_lot".
        let SizingResult::Ok(ok) = size_position(&input) else {
            panic!("a valid sizing input was refused: {input:?}");
        };
        let budget = percent / 100.0 * balance;
        prop_assert!(
            ok.actual_risk <= budget + 1e-6,
            "risks {} of a {} budget",
            ok.actual_risk,
            budget
        );
        prop_assert!(ok.lots >= input.spec.min_lot - 1e-9, "{} < min", ok.lots);
        prop_assert!(ok.lots <= input.spec.max_lot + 1e-9, "{} > max", ok.lots);
        let steps = ok.lots / lot_step;
        prop_assert!((steps - steps.round()).abs() < 1e-6, "{} is off-step", ok.lots);
    }

    /// Walking a random tick path: the closes sum to at most what was opened,
    /// and what is still open plus what closed is the original position.
    #[test]
    fn the_manager_never_closes_more_than_the_position_holds(
        side in prop::sample::select(vec![PlanSide::Long, PlanSide::Short]),
        offset in prop::collection::vec(-80i16..80, 1..200),
        entry_cents in 100_000i32..200_000,
        lots in 0.3f64..5.0,
    ) {
        let tick_size = 0.0001;
        let entry = f64::from(entry_cents) * tick_size;
        let lots = (lots * 10.0).round() / 10.0;
        let stop = match side {
            PlanSide::Long => entry - 20.0 * tick_size,
            PlanSide::Short => entry + 20.0 * tick_size,
        };
        let plan = TradePlan {
            take: PlanTake { r: 2.0 },
            partials: vec![
                PlanPartial { r: 1.0, share: 1.0 / 3.0 },
                PlanPartial { r: 1.5, share: 1.0 / 3.0 },
            ],
            be: PlanBe { trigger_r: 0.8, move_to_r: Some(0.0), ticks: None },
            trail_stop: None,
            trail_take: None,
        };
        let input = PlanInput {
            side,
            entry,
            stop,
            lots,
            spec: spec(tick_size, 1.0, 0.1, 0.1, 100.0),
        };
        let mut state = ManagerState::start("prop", &plan, &input);

        let mut closed = 0.0;
        for step in offset {
            let price = entry + f64::from(step) * tick_size;
            let actions = manage::on_tick(&mut state, &Tick { bid: price, ask: price, time: 0 });
            for action in actions {
                if let Action::ClosePart { lots } = action.action {
                    closed += lots;
                }
                if let Action::MoveStop { .. } = action.action {
                    let key = state.pending.as_ref().expect("a pending move").key.clone();
                    manage::ack(&mut state, &key);
                }
            }
        }
        prop_assert!(closed <= input.lots + 1e-9, "closed {closed} of {}", input.lots);
        prop_assert!(state.open_lots >= -1e-9, "open {}", state.open_lots);
        prop_assert!(
            (closed + state.open_lots - input.lots).abs() <= 1e-9,
            "closed {closed} + open {} != {}", state.open_lots, input.lots
        );
    }

    /// A stop move is always toward the profit side of the stop live when the
    /// tick arrived: a long's stop rises, a short's falls. This is the property
    /// that found a BE move pulling a trailed stop back (54.4).
    #[test]
    fn a_stop_move_never_goes_against_the_position(
        side in prop::sample::select(vec![PlanSide::Long, PlanSide::Short]),
        offset in prop::collection::vec(-80i16..80, 1..200),
        entry_cents in 100_000i32..200_000,
        step_r in 0.2f64..1.0,
    ) {
        let tick_size = 0.0001;
        let entry = f64::from(entry_cents) * tick_size;
        let stop = match side {
            PlanSide::Long => entry - 20.0 * tick_size,
            PlanSide::Short => entry + 20.0 * tick_size,
        };
        let plan = TradePlan {
            take: PlanTake { r: 3.0 },
            partials: Vec::new(),
            be: PlanBe { trigger_r: 0.8, move_to_r: Some(0.0), ticks: None },
            trail_stop: Some(oc_core::tradeplan::TrailStep { step_r }),
            trail_take: None,
        };
        let input = PlanInput {
            side,
            entry,
            stop,
            lots: 1.0,
            spec: spec(tick_size, 1.0, 0.1, 0.1, 100.0),
        };
        let mut state = ManagerState::start("stop", &plan, &input);

        for step in offset {
            let price = entry + f64::from(step) * tick_size;
            let live = state.stop;
            for action in manage::on_tick(&mut state, &Tick { bid: price, ask: price, time: 0 }) {
                match action.action {
                    Action::MoveStop { price } => {
                        match side {
                            PlanSide::Long => prop_assert!(price >= live - 1e-9, "{price} < {live}"),
                            PlanSide::Short => prop_assert!(price <= live + 1e-9, "{price} > {live}"),
                        }
                        let key = state.pending.as_ref().expect("a pending move").key.clone();
                        manage::ack(&mut state, &key);
                        prop_assert!((state.stop - price).abs() <= 1e-9);
                    }
                    Action::Done => break,
                    _ => {}
                }
            }
        }
    }

    /// A session's local label is fixed, so its UTC edges move by exactly one
    /// hour on the DST change and by a day otherwise. Comparing the deltas, not
    /// just their sign, is what fails a zone-blind implementation.
    #[test]
    fn session_windows_move_by_the_real_dst_hour(
        case in prop::sample::select(vec![
            // London and New York shift in March and late October.
            ("london", "08:00", "17:00", "Europe/London", "2026-03-28", 82_800),
            ("london", "08:00", "17:00", "Europe/London", "2026-10-24", 90_000),
            ("newyork", "08:00", "17:00", "America/New_York", "2026-03-07", 82_800),
            ("newyork", "08:00", "17:00", "America/New_York", "2026-10-31", 90_000),
            // Sydney is the southern hemisphere: it ends DST in April.
            ("sydney", "09:00", "18:00", "Australia/Sydney", "2026-04-04", 90_000),
            ("sydney", "09:00", "18:00", "Australia/Sydney", "2026-10-03", 82_800),
            // A zone without DST is the control: every day is a day.
            ("asia", "22:00", "06:00", "Asia/Tokyo", "2026-03-28", 86_400),
        ]),
    ) {
        let session = Session::new(case.0, case.0, case.1, case.2, case.3)
            .expect("a literal session");
        let first = date(case.4);
        let next = first.checked_add_days(chrono::Days::new(1)).expect("a next day");

        let (start, end) = session.window(first);
        let (next_start, next_end) = session.window(next);
        prop_assert!(start < end, "{first}: {start} !< {end}");
        prop_assert!(next_start < next_end, "{next}: {next_start} !< {next_end}");
        prop_assert_eq!(next_start - start, case.5, "{} -> {}", first, next);
        prop_assert_eq!(next_end - end, case.5, "{} -> {}", first, next);
    }

    /// `windows` is documented as a superset of the bars a query can count:
    /// dropping every bar outside the spans must not change the total volume.
    /// A bucket count would hide a lost bar, since it counts days, not bars.
    #[test]
    fn the_stat_windows_keep_every_bar_the_query_counts(
        times in prop::collection::vec(0i64..8 * 86_400, 1..300),
        prices in prop::collection::vec(1000i32..1200, 1..300),
    ) {
        let session = Session::new("london", "London", "08:00", "17:00", "Europe/London")
            .expect("a literal session");
        let spec = Spec {
            from: date("2026-03-25"),
            to: date("2026-04-02"),
            tz: stats::timezone("Europe/London").expect("a zone"),
            session: Some(session),
            weekdays: None,
            hours: None,
            exclude_days: Vec::new(),
            metric: Metric::Volume,
            unit: Unit::Price,
            group_by: GroupBy::SessionHour,
            aggregates: vec![Aggregate::Mean],
            with_days: false,
        };
        let start = spec.from.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
        let bars: Vec<Bar> = times
            .iter()
            .zip(prices.iter().cycle())
            .map(|(time, cents)| {
                let price = f64::from(*cents) / 1000.0;
                Bar {
                    time: start + time,
                    open: price,
                    high: price,
                    low: price,
                    close: price,
                    volume: 1.0,
                }
            })
            .collect();
        let count = |bars: Vec<Bar>| {
            let symbols = [SymbolBars { symbol: "EURUSD".to_owned(), decimals: 5, bars }];
            let report = stats::query(&symbols, &spec).expect("a valid spec");
            report
                .groups
                .iter()
                .flat_map(|row| {
                    let days = row.buckets as f64;
                    row.aggregates
                        .iter()
                        .filter(|(kind, _)| *kind == Aggregate::Mean)
                        .map(move |(_, mean)| days * mean)
                })
                .sum::<f64>()
        };

        let spans = stats::windows(&spec);
        let inside: Vec<Bar> = bars
            .iter()
            .filter(|bar| spans.iter().any(|(from, to)| bar.time >= *from && bar.time < *to))
            .cloned()
            .collect();
        prop_assert_eq!(count(bars), count(inside));
    }
}
