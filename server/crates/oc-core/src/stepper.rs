//! The stepping engine (docs/ROADMAP.md → 56.3).
//!
//! Replay moves one *step* at a time — the finest data a source has (M1, or
//! ticks when they exist) — while the chart may show any timeframe. This module
//! keeps the forming bar of the chart timeframe from the steps seen so far, and
//! hands a bar to the closed list only when a step from a later bucket arrives.
//! That is what makes "no look-ahead" structural: a higher-timeframe value
//! cannot change after its bar has closed, because closing is the only thing
//! that ever appends to the list.
//!
//! When one step's range touches both the stop and the target of an order, the
//! order does not know which came first. Three rules settle it: `worst_case`
//! fills the stop (the default, a report that never flatters itself),
//! `best_case` fills the target (for comparing against a broker's own claim),
//! and `finer` looks at the next finer data for that one step, fetched on
//! demand. `finer` with nothing to look at falls back to `worst_case` and says
//! so instead of pretending.
//!
//! `server/fixtures/stepper/cases.json` is read by this module's tests and by
//! `src/lib/stepper.ts`: one set of arithmetic, two languages.

use crate::stats::Bar;

/// How many closed bars a stepper keeps unless told otherwise.
pub const DEFAULT_LIMIT: usize = 500;

/// What one step did to the chart's forming bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The step fell in the forming bar's bucket.
    Extended,
    /// The step opened a new bucket; the previous forming bar is now closed.
    Closed,
}

/// One replay cursor: a chart timeframe built from the steps pushed so far.
#[derive(Debug, Clone)]
pub struct Stepper {
    step: i64,
    chart: i64,
    limit: usize,
    forming: Option<Bar>,
    closed: Vec<Bar>,
    last: i64,
}

impl Stepper {
    /// `step_seconds` is the finest data's interval, `chart_seconds` the
    /// timeframe to build; the chart must be the step or a multiple of it, and
    /// a step must sit on that interval's grid. A tick feed is aggregated to
    /// one-second steps by the caller: two ticks in one second are the same
    /// step, and this engine will not guess an order between them. `limit`
    /// caps the closed bars kept (newest win). Buckets are whole seconds from
    /// the epoch, so daily frames start at UTC midnight and week/month frames
    /// are refused (they are not a whole number of seconds).
    pub fn new(step_seconds: i64, chart_seconds: i64, limit: usize) -> Result<Self, String> {
        if step_seconds <= 0 || chart_seconds <= 0 {
            return Err("intervals must be positive".to_owned());
        }
        if chart_seconds < step_seconds || chart_seconds % step_seconds != 0 {
            return Err(format!(
                "a {chart_seconds}s chart cannot be built from {step_seconds}s steps"
            ));
        }
        if chart_seconds > 86_400 {
            // A week or a month is not a whole number of seconds from the
            // epoch; those frames need the calendar's own bucketing, and a
            // confident wrong bar is worse than a refusal.
            return Err(
                "a chart longer than a day needs calendar bucketing, not whole seconds".to_owned(),
            );
        }
        Ok(Self {
            step: step_seconds,
            chart: chart_seconds,
            limit: limit.max(1),
            forming: None,
            closed: Vec::new(),
            last: i64::MIN,
        })
    }

    pub fn step_seconds(&self) -> i64 {
        self.step
    }

    pub fn chart_seconds(&self) -> i64 {
        self.chart
    }

    /// The chart's forming bar: the bucket the last step fell in, not closed.
    pub fn forming(&self) -> Option<&Bar> {
        self.forming.as_ref()
    }

    /// Bars whose bucket is complete, oldest first.
    pub fn closed(&self) -> &[Bar] {
        &self.closed
    }

    /// The last step's time, i.e. where the replay cursor is.
    pub fn cursor(&self) -> Option<i64> {
        (self.last != i64::MIN).then_some(self.last)
    }

    /// Advance one step. Replay only moves forward: a step at or before the
    /// previous one is an error, never a silent no-op.
    pub fn push(&mut self, bar: Bar) -> Result<Outcome, String> {
        check_bar(&bar)?;
        if bar.time.rem_euclid(self.step) != 0 {
            return Err(format!(
                "step at {} is not on the {}s grid",
                bar.time, self.step
            ));
        }
        if bar.time <= self.last {
            return Err(format!(
                "step at {} does not follow the cursor at {}",
                bar.time, self.last
            ));
        }
        self.last = bar.time;
        let bucket = align(bar.time, self.chart);
        if self.forming.as_ref().is_some_and(|f| f.time == bucket) {
            extend(self.forming.as_mut().expect("forming bar"), &bar);
            return Ok(Outcome::Extended);
        }
        let mut outcome = Outcome::Extended;
        if let Some(former) = self.forming.take() {
            // The bucket moved on: the previous forming bar is complete and is
            // the only place a closed bar ever comes from. A gap closes it too;
            // a missing minute is not a zero bar.
            self.close(former);
            outcome = Outcome::Closed;
        }
        self.forming = Some(Bar {
            time: bucket,
            ..bar
        });
        Ok(outcome)
    }

    fn close(&mut self, bar: Bar) {
        if self.closed.len() == self.limit {
            self.closed.remove(0);
        }
        self.closed.push(bar);
    }
}

/// The bucket a step belongs to, by the epoch (the chart's own alignment).
fn align(time: i64, seconds: i64) -> i64 {
    time.div_euclid(seconds) * seconds
}

fn extend(forming: &mut Bar, step: &Bar) {
    forming.high = forming.high.max(step.high);
    forming.low = forming.low.min(step.low);
    forming.close = step.close;
    forming.volume += step.volume;
}

/// A bar a feed would reject: a broken OHLC or a non-finite price is not a
/// step. The caller's report must not be built on arithmetic it cannot trust.
fn check_bar(bar: &Bar) -> Result<(), String> {
    // Milliseconds would bucket every step on its own: one bar per tick, and a
    // replay cursor that looks like a year-55000 chart. Seconds are the deal.
    if bar.time.unsigned_abs() > 100_000_000_000 {
        return Err("`time` looks like milliseconds; a step is in seconds".to_owned());
    }
    for (name, value) in [
        ("open", bar.open),
        ("high", bar.high),
        ("low", bar.low),
        ("close", bar.close),
        ("volume", bar.volume),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(format!("`{name}` is not a finite non-negative number"));
        }
    }
    if bar.high < bar.low {
        return Err("`high` is below `low`".to_owned());
    }
    if bar.high < bar.open || bar.high < bar.close {
        return Err("`high` is below the open or close".to_owned());
    }
    if bar.low > bar.open || bar.low > bar.close {
        return Err("`low` is above the open or close".to_owned());
    }
    Ok(())
}

/// Which way a position is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Long,
    Short,
}

/// How to settle a step that touched both levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    WorstCase,
    BestCase,
    Finer,
}

/// Which level a fill took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    Stop,
    Target,
}

/// The answer for one step, and the rule that actually decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntraFill {
    /// `None` when the step touched neither level.
    pub touch: Option<Touch>,
    /// The rule that decided. `WorstCase` when `Finer` had nothing to read, or
    /// when one finer bar touched both levels and the default applied inside
    /// it; a sole touch of one level keeps the rule as asked and says so with
    /// `finer_used: false`.
    pub rule: Order,
    /// Whether the finer bars were the ones that decided.
    pub finer_used: bool,
    /// `Finer` was asked for and the finer data did not decide: either none
    /// was fetched or it never touched a level the step claims. The answer is
    /// the `worst_case` fallback, and the report can say so.
    pub partial: bool,
}

/// Did one step touch this level?
fn touched(step: &Bar, side: Side, stop: f64, target: f64) -> (bool, bool) {
    match side {
        Side::Long => (step.low <= stop, step.high >= target),
        Side::Short => (step.high >= stop, step.low <= target),
    }
}

/// Resolve one step against a stop and a target. `finer` holds the next finer
/// data for that step only (empty when none was fetched); its bars decide the
/// order and must agree with the step, or the answer is an error rather than a
/// guess.
pub fn resolve_step(
    step: &Bar,
    step_seconds: i64,
    side: Side,
    stop: f64,
    target: f64,
    rule: Order,
    finer: &[Bar],
) -> Result<IntraFill, String> {
    check_bar(step)?;
    if step_seconds <= 0 {
        return Err("`step_seconds` must be positive".to_owned());
    }
    if !stop.is_finite() || stop <= 0.0 || !target.is_finite() || target <= 0.0 {
        return Err("`stop` and `target` must be positive prices".to_owned());
    }
    let ordered = match side {
        Side::Long => stop < target,
        Side::Short => stop > target,
    };
    if !ordered {
        return Err(format!(
            "a {side:?} position's stop and target are on the wrong sides"
        ));
    }
    let (stop_hit, target_hit) = touched(step, side, stop, target);
    if !stop_hit && !target_hit {
        return Ok(IntraFill {
            touch: None,
            rule,
            finer_used: false,
            partial: false,
        });
    }
    if stop_hit && !target_hit {
        return Ok(IntraFill {
            touch: Some(Touch::Stop),
            rule,
            finer_used: false,
            partial: false,
        });
    }
    if target_hit && !stop_hit {
        return Ok(IntraFill {
            touch: Some(Touch::Target),
            rule,
            finer_used: false,
            partial: false,
        });
    }
    // Both levels are inside the step: only now does the finer data matter,
    // and a slice supplied for it is checked for being the right slice.
    if rule == Order::Finer {
        let end = step.time.saturating_add(step_seconds);
        let mut previous = i64::MIN;
        for bar in finer {
            check_bar(bar)?;
            if bar.time < step.time || bar.time >= end {
                return Err(format!(
                    "a finer bar at {} is outside the step's window",
                    bar.time
                ));
            }
            if bar.time < previous {
                return Err("finer bars are not in time order".to_owned());
            }
            previous = bar.time;
        }
    }
    match rule {
        Order::WorstCase => Ok(IntraFill {
            touch: Some(Touch::Stop),
            rule,
            finer_used: false,
            partial: false,
        }),
        Order::BestCase => Ok(IntraFill {
            touch: Some(Touch::Target),
            rule,
            finer_used: false,
            partial: false,
        }),
        Order::Finer if finer.is_empty() => Ok(IntraFill {
            touch: Some(Touch::Stop),
            rule: Order::WorstCase,
            finer_used: false,
            partial: true,
        }),
        Order::Finer => {
            for bar in finer {
                let (bar_stop, bar_target) = touched(bar, side, stop, target);
                if !bar_stop && !bar_target {
                    continue;
                }
                if bar_stop && bar_target {
                    // One finer bar is as blind as the step; the default rule
                    // applies inside it rather than to the whole minute.
                    return Ok(IntraFill {
                        touch: Some(Touch::Stop),
                        rule: Order::WorstCase,
                        finer_used: true,
                        partial: false,
                    });
                }
                let touch = if bar_stop { Touch::Stop } else { Touch::Target };
                return Ok(IntraFill {
                    touch: Some(touch),
                    rule,
                    finer_used: true,
                    partial: false,
                });
            }
            // A fetch can return fewer ticks than the minute holds; data that
            // does not explain the step is partial, not proof of the opposite.
            Ok(IntraFill {
                touch: Some(Touch::Stop),
                rule: Order::WorstCase,
                finer_used: false,
                partial: true,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FixtureBar {
        time: i64,
        open: f64,
        high: f64,
        low: f64,
        close: f64,
        volume: f64,
    }

    impl FixtureBar {
        fn bar(&self) -> Bar {
            Bar {
                time: self.time,
                open: self.open,
                high: self.high,
                low: self.low,
                close: self.close,
                volume: self.volume,
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AggregateCase {
        name: String,
        note: String,
        step_seconds: i64,
        chart_seconds: i64,
        limit: usize,
        steps: Vec<FixtureBar>,
        outcomes: Vec<String>,
        forming: Option<FixtureBar>,
        closed: Vec<FixtureBar>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FillExpect {
        touch: Option<String>,
        rule: String,
        finer_used: bool,
        partial: bool,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FillCase {
        name: String,
        note: String,
        step: FixtureBar,
        step_seconds: i64,
        side: String,
        stop: f64,
        target: f64,
        rule: String,
        #[serde(default)]
        finer: Vec<FixtureBar>,
        expect: FillExpect,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ErrorCase {
        name: String,
        note: String,
        /// `new`, `aggregate` or `fill`: which call must refuse.
        kind: String,
        #[serde(default)]
        step_seconds: i64,
        #[serde(default)]
        chart_seconds: i64,
        #[serde(default)]
        steps: Vec<FixtureBar>,
        #[serde(default)]
        step: Option<FixtureBar>,
        #[serde(default)]
        side: Option<String>,
        #[serde(default)]
        stop: Option<f64>,
        #[serde(default)]
        target: Option<f64>,
        #[serde(default)]
        rule: Option<String>,
        #[serde(default)]
        finer: Vec<FixtureBar>,
        /// The refusal must contain this text.
        expect: String,
    }

    #[derive(Deserialize)]
    struct Fixture {
        aggregate: Vec<AggregateCase>,
        fills: Vec<FillCase>,
        errors: Vec<ErrorCase>,
    }

    fn fixture() -> Fixture {
        let raw = include_str!("../../../fixtures/stepper/cases.json");
        serde_json::from_str(raw).expect("stepper fixtures parse")
    }

    fn side(value: &str) -> Side {
        match value {
            "long" => Side::Long,
            "short" => Side::Short,
            other => panic!("unknown side {other:?}"),
        }
    }

    fn rule(value: &str) -> Order {
        match value {
            "worst_case" => Order::WorstCase,
            "best_case" => Order::BestCase,
            "finer" => Order::Finer,
            other => panic!("unknown rule {other:?}"),
        }
    }

    #[test]
    fn every_case_states_its_arithmetic() {
        let fixture = fixture();
        for case in fixture
            .aggregate
            .iter()
            .map(|case| (&case.name, &case.note))
        {
            assert!(case.1.len() > 20, "{}: {case:?}", case.0);
            assert!(case.1.contains('='), "{}: {case:?}", case.0);
        }
        for case in fixture.fills.iter().map(|case| (&case.name, &case.note)) {
            assert!(case.1.len() > 20, "{}: {case:?}", case.0);
            assert!(case.1.contains('='), "{}: {case:?}", case.0);
        }
        for case in fixture.errors.iter().map(|case| (&case.name, &case.note)) {
            assert!(case.1.len() > 20, "{}: {case:?}", case.0);
            assert!(case.1.contains('='), "{}: {case:?}", case.0);
        }
    }

    #[test]
    fn aggregate_cases_match_the_shared_arithmetic() {
        for case in fixture().aggregate {
            let mut stepper = Stepper::new(case.step_seconds, case.chart_seconds, case.limit)
                .unwrap_or_else(|error| panic!("{}: {error}", case.name));
            let mut outcomes = Vec::new();
            for step in &case.steps {
                outcomes.push(
                    stepper
                        .push(step.bar())
                        .unwrap_or_else(|error| panic!("{}: {error}", case.name)),
                );
            }
            let wanted: Vec<Outcome> = case
                .outcomes
                .iter()
                .map(|name| match name.as_str() {
                    "extended" => Outcome::Extended,
                    "closed" => Outcome::Closed,
                    other => panic!("{}: unknown outcome {other:?}", case.name),
                })
                .collect();
            assert_eq!(outcomes, wanted, "{}: outcomes", case.name);
            assert_eq!(
                stepper.cursor(),
                case.steps.last().map(|bar| bar.time),
                "{}: cursor",
                case.name
            );
            assert_eq!(
                stepper.forming().copied(),
                case.forming.as_ref().map(FixtureBar::bar),
                "{}: forming bar",
                case.name
            );
            let closed: Vec<Bar> = case.closed.iter().map(FixtureBar::bar).collect();
            assert_eq!(stepper.closed(), closed.as_slice(), "{}: closed", case.name);
        }
    }

    #[test]
    fn fill_cases_match_the_shared_arithmetic() {
        for case in fixture().fills {
            let finer: Vec<Bar> = case.finer.iter().map(FixtureBar::bar).collect();
            let got = resolve_step(
                &case.step.bar(),
                case.step_seconds,
                side(&case.side),
                case.stop,
                case.target,
                rule(&case.rule),
                &finer,
            )
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
            let want = match case.expect.touch.as_deref() {
                Some("stop") => Some(Touch::Stop),
                Some("target") => Some(Touch::Target),
                None => None,
                Some(other) => panic!("{}: unknown touch {other:?}", case.name),
            };
            assert_eq!(got.touch, want, "{}: touch", case.name);
            assert_eq!(got.rule, rule(&case.expect.rule), "{}: rule", case.name);
            assert_eq!(
                got.finer_used, case.expect.finer_used,
                "{}: finer",
                case.name
            );
            assert_eq!(got.partial, case.expect.partial, "{}: partial", case.name);
        }
    }

    #[test]
    fn refusal_cases_refuse_with_the_shared_message() {
        for case in fixture().errors {
            let error = match case.kind.as_str() {
                "new" => Stepper::new(case.step_seconds, case.chart_seconds, 10).err(),
                "aggregate" => {
                    let mut stepper =
                        Stepper::new(case.step_seconds, case.chart_seconds, 10).expect("stepper");
                    case.steps
                        .iter()
                        .find_map(|step| stepper.push(step.bar()).err())
                }
                "fill" => resolve_step(
                    &case.step.as_ref().expect("step").bar(),
                    case.step_seconds,
                    side(case.side.as_deref().expect("side")),
                    case.stop.expect("stop"),
                    case.target.expect("target"),
                    rule(case.rule.as_deref().expect("rule")),
                    &case.finer.iter().map(FixtureBar::bar).collect::<Vec<_>>(),
                )
                .err(),
                other => panic!("{}: unknown kind {other:?}", case.name),
            }
            .unwrap_or_else(|| panic!("{}: expected a refusal", case.name));
            assert!(
                error.contains(&case.expect),
                "{}: {error:?} does not contain {:?}",
                case.name,
                case.expect
            );
        }
    }

    /// A series both languages can reproduce: `%` on integers multiplied by a
    /// small factor, so every price is exact to the bit in Rust and in JS.
    fn bars(count: i64, start: i64) -> Vec<Bar> {
        (0..count)
            .map(|i| {
                let open = price(i);
                let close = price(i + 1);
                Bar {
                    time: start + i * 60,
                    open,
                    high: open.max(close) + 0.00002,
                    low: open.min(close) - 0.00002,
                    close,
                    volume: (i % 7 + 1) as f64,
                }
            })
            .collect()
    }

    fn price(i: i64) -> f64 {
        1.1 + ((i * 37) % 100) as f64 / 100_000.0
    }

    fn run(steps: &[Bar], limit: usize) -> (Vec<Bar>, Option<Bar>) {
        let mut stepper = Stepper::new(60, 300, limit).expect("stepper");
        for step in steps {
            stepper.push(*step).expect("step");
        }
        (stepper.closed().to_vec(), stepper.forming().copied())
    }

    #[test]
    fn after_k_steps_the_forming_bar_is_their_exact_aggregate() {
        // Every 60s step is on the grid; a five-minute bucket holds five.
        let steps = bars(120, 1_700_000_100);
        let mut stepper = Stepper::new(60, 300, DEFAULT_LIMIT).expect("stepper");
        for (k, step) in steps.iter().enumerate() {
            stepper
                .push(*step)
                .unwrap_or_else(|error| panic!("{error}"));
            let bucket = step.time.div_euclid(300) * 300;
            let inside: Vec<Bar> = steps[..=k]
                .iter()
                .filter(|bar| bar.time.div_euclid(300) * 300 == bucket)
                .copied()
                .collect();
            let forming = stepper.forming().expect("forming");
            assert_eq!(forming.time, bucket);
            assert_eq!(forming.open, inside[0].open, "k = {k}");
            assert_eq!(forming.close, inside[inside.len() - 1].close, "k = {k}");
            assert_eq!(
                forming.high,
                inside.iter().map(|bar| bar.high).fold(f64::MIN, f64::max),
                "k = {k}"
            );
            assert_eq!(
                forming.low,
                inside.iter().map(|bar| bar.low).fold(f64::MAX, f64::min),
                "k = {k}"
            );
            let volume: f64 = inside.iter().map(|bar| bar.volume).sum();
            assert_eq!(forming.volume, volume, "k = {k}");
        }
    }

    #[test]
    fn a_closed_bar_never_changes_on_ten_thousand_bars() {
        let steps = bars(10_000, 1_700_000_100);
        let (full, full_forming) = run(&steps, 10_000);
        assert!(full.len() > 1_900, "{} closed bars", full.len());
        assert!(full_forming.is_some());
        // Every closed bar starts where the previous one ended.
        for pair in full.windows(2) {
            assert_eq!(pair[1].time, pair[0].time + 300);
        }
        // What was closed mid-run is exactly the prefix the full run closes:
        // nothing is revised once a later bucket arrives.
        for k in (1..=steps.len()).step_by(137) {
            let (partial, forming) = run(&steps[..k], 10_000);
            assert_eq!(partial, full[..partial.len()], "k = {k}");
            // The count follows from the cursor, not from what the engine
            // happened to keep: this is the assertion a "closes one bucket
            // late" bug fails.
            let cursor = steps[k - 1].time;
            let first_bucket = steps[0].time.div_euclid(300) * 300;
            let complete = ((cursor - first_bucket) / 300) as usize;
            assert_eq!(partial.len(), complete, "k = {k}");
            let forming = forming.expect("forming");
            assert_eq!(forming.time, cursor.div_euclid(300) * 300, "k = {k}");
            assert!(
                partial
                    .last()
                    .is_none_or(|bar| bar.time + 300 <= forming.time),
                "k = {k}: a forming bucket overlaps a closed bar"
            );
            // The next step either closes exactly the bar that was forming or
            // extends it; it never closes anything else.
            let next = steps.get(k).expect("a step after k");
            let (next_closed, next_forming) = run(&steps[..k + 1], 10_000);
            if next.time.div_euclid(300) != forming.time.div_euclid(300) {
                assert_eq!(next_closed.len(), partial.len() + 1, "k = {k}");
                assert_eq!(next_closed.last(), Some(&forming), "k = {k}");
            } else {
                assert_eq!(next_closed.len(), partial.len(), "k = {k}");
                assert_eq!(
                    next_forming.map(|bar| bar.time),
                    Some(forming.time),
                    "k = {k}"
                );
            }
        }
        // The cursor is the last step, and the forming bar is the newest bucket.
        let (_, forming) = run(&steps, 10_000);
        let last = steps.last().expect("steps");
        assert_eq!(
            forming.expect("forming").time,
            last.time.div_euclid(300) * 300
        );
    }

    #[test]
    fn a_step_that_does_not_move_forward_is_an_error() {
        let mut stepper = Stepper::new(60, 300, 10).expect("stepper");
        stepper.push(bars(1, 1_700_000_100)[0]).expect("first");
        let same = bars(1, 1_700_000_100)[0];
        assert!(stepper.push(same).is_err());
        // A chart finer than the step cannot be built from it.
        assert!(Stepper::new(300, 60, 10).is_err());
        assert!(Stepper::new(90, 120, 10).is_err());
    }
}
