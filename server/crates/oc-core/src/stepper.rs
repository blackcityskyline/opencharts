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

use chrono::{Datelike, Duration, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::stats::Bar;

/// How many closed bars a stepper keeps unless told otherwise.
pub const DEFAULT_LIMIT: usize = 500;

/// Where the trading day opens (ROADMAP 56.4a). A forex or CFD day opens at
/// 17:00 America/New_York, a futures day at 18:00, crypto at UTC midnight; the
/// anchor also moves the H4/H12, daily, weekly and monthly buckets onto that
/// open, so a replayed bar equals the broker's own bar across a DST change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// Forex and CFD: 17:00 America/New_York, DST aware.
    CalendarDay,
    /// Futures: 18:00 America/New_York.
    FuturesDay,
    /// Crypto: UTC midnight.
    UtcDay,
}

impl Anchor {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "calendar_day" => Anchor::CalendarDay,
            "futures_day" => Anchor::FuturesDay,
            "utc_day" => Anchor::UtcDay,
            _ => return None,
        })
    }

    /// The anchor a symbol's category implies; a source may override it. The
    /// TS twin `anchorForSymbol` must agree, or a browser replay and the
    /// server runner would bucket the same symbol differently.
    pub fn for_symbol(category: &str, source: Option<&str>) -> Self {
        let category = category.to_uppercase();
        if category.contains("CRYPTO") || matches!(source, Some("binance") | Some("bybit")) {
            return Anchor::UtcDay;
        }
        if category.contains("FUTURE") {
            return Anchor::FuturesDay;
        }
        Anchor::CalendarDay
    }

    /// The exchange timezone and open hour. `None` for crypto, where the
    /// bucket is UTC midnight and no zone database is consulted.
    fn market(self) -> Option<(Tz, u32)> {
        match self {
            Anchor::CalendarDay => Some((Tz::America__New_York, 17)),
            Anchor::FuturesDay => Some((Tz::America__New_York, 18)),
            Anchor::UtcDay => None,
        }
    }

    /// The clock the anchor's dates are counted in.
    pub fn timezone(self) -> Tz {
        match self {
            Anchor::UtcDay => Tz::UTC,
            Anchor::CalendarDay | Anchor::FuturesDay => Tz::America__New_York,
        }
    }

    /// The instant the day labelled `date` opens, in UTC seconds. The swap of
    /// 56.14 charges per crossed rollover, and uses this so financing and the
    /// candles share one calendar. Crypto opens at UTC midnight, which is why
    /// it is not `market()`'s `None`.
    pub fn open_at(self, date: NaiveDate) -> Option<i64> {
        let midnight = || Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp());
        match self.market() {
            Some((tz, hour)) => Some(day_open(date, hour, tz)),
            None => midnight(),
        }
    }
}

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
    anchor: Anchor,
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
    /// caps the closed bars kept (newest win). Buckets follow the UTC epoch:
    /// use [`Stepper::with_anchor`] for an instrument whose own calendar moves
    /// the daily, weekly and monthly open.
    pub fn new(step_seconds: i64, chart_seconds: i64, limit: usize) -> Result<Self, String> {
        Self::with_anchor(step_seconds, chart_seconds, limit, Anchor::UtcDay)
    }

    /// The same engine with the instrument's own calendar (ROADMAP 56.4a).
    pub fn with_anchor(
        step_seconds: i64,
        chart_seconds: i64,
        limit: usize,
        anchor: Anchor,
    ) -> Result<Self, String> {
        if step_seconds <= 0 || chart_seconds <= 0 {
            return Err("intervals must be positive".to_owned());
        }
        if chart_seconds < step_seconds || chart_seconds % step_seconds != 0 {
            return Err(format!(
                "a {chart_seconds}s chart cannot be built from {step_seconds}s steps"
            ));
        }
        Ok(Self {
            step: step_seconds,
            chart: chart_seconds,
            limit: limit.max(1),
            anchor,
            forming: None,
            closed: Vec::new(),
            last: i64::MIN,
        })
    }

    pub fn anchor(&self) -> Anchor {
        self.anchor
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
        let bucket = bucket_start(bar.time, self.chart, self.anchor);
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

/// The bucket a step belongs to: the instrument's own calendar when it has
/// one, otherwise a whole second on the UTC epoch.
pub fn bucket_start(time: i64, chart: i64, anchor: Anchor) -> i64 {
    if chart <= 3600 {
        // Every chart that divides an hour sits on the same grid as the live
        // chart's epoch aggregation; the app's 45m ladder is epoch-aligned on
        // both the live and the replay side, on purpose.
        return align(time, chart);
    }
    match anchor.market() {
        Some((tz, hour)) => market_bucket(time, chart, tz, hour),
        None => utc_bucket(time, chart),
    }
}

fn align(time: i64, seconds: i64) -> i64 {
    time.div_euclid(seconds) * seconds
}

fn utc_bucket(time: i64, chart: i64) -> i64 {
    if chart <= 43_200 {
        return align(time, chart);
    }
    if chart == 86_400 {
        return align(time, chart);
    }
    if chart == 604_800 {
        // 1970-01-01 was a Thursday; Sunday is four days earlier modulo a week.
        let days = time.div_euclid(86_400);
        let weekday = (days + 4).rem_euclid(7);
        return (days - weekday) * 86_400;
    }
    if chart >= 2_592_000 && chart % 2_592_000 == 0 {
        let months = chart / 2_592_000;
        let date = Utc
            .timestamp_opt(time, 0)
            .single()
            .expect("a finite epoch second")
            .date_naive();
        let index = i64::from(date.year()) * 12 + i64::from(date.month0());
        let first = index.div_euclid(months) * months;
        let year = i32::try_from(first.div_euclid(12)).unwrap_or(1970);
        let month = u32::try_from(first.rem_euclid(12)).unwrap_or(0) + 1;
        return NaiveDate::from_ymd_opt(year, month, 1)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|naive| naive.and_utc().timestamp())
            .unwrap_or(time);
    }
    align(time, chart)
}

fn market_bucket(time: i64, chart: i64, tz: Tz, hour: u32) -> i64 {
    let local = Utc
        .timestamp_opt(time, 0)
        .single()
        .expect("a finite epoch second")
        .with_timezone(&tz);
    // The most recent open at or before the step. A Sunday 18:00 step is the
    // Sunday open, and Monday 01:00 still belongs to it.
    let mut date = local.date_naive();
    if local.hour() < hour {
        date = date.pred_opt().unwrap_or(date);
    }
    if chart <= 43_200 {
        // H4 and H12 are offsets from this day's open, not from UTC midnight.
        let open = day_open(date, hour, tz);
        return open + (time - open).div_euclid(chart) * chart;
    }
    if chart == 86_400 {
        return day_open(date, hour, tz);
    }
    if chart == 604_800 {
        // A week starts at the Sunday open, as cTrader's W1 bar does.
        let sunday = date - Duration::days(i64::from(date.weekday().num_days_from_sunday()));
        return day_open(sunday, hour, tz);
    }
    if chart >= 2_592_000 && chart % 2_592_000 == 0 {
        // The venue's monthly bar starts on the trading day labelled the 1st,
        // which opens on the last calendar day of the previous month.
        let months = chart / 2_592_000;
        let label = date + Duration::days(1);
        let index = i64::from(label.year()) * 12 + i64::from(label.month0());
        let first = index.div_euclid(months) * months;
        let year = i32::try_from(first.div_euclid(12)).unwrap_or(1970);
        let month = u32::try_from(first.rem_euclid(12)).unwrap_or(0) + 1;
        let first_day = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(label);
        // The monthly bar opens on the trading day labelled the 1st. When
        // that is a Saturday or Sunday, its session opens on the Sunday, not
        // on Friday's close (the venue has no Saturday session).
        let mut open = first_day.pred_opt().unwrap_or(first_day);
        while matches!(open.weekday(), chrono::Weekday::Fri | chrono::Weekday::Sat) {
            open = open.succ_opt().unwrap_or(open);
        }
        return day_open(open, hour, tz);
    }
    align(time, chart)
}

/// The UTC instant at which the exchange opens on that local date.
fn day_open(date: NaiveDate, hour: u32, tz: Tz) -> i64 {
    let naive = date
        .and_hms_opt(hour, 0, 0)
        .unwrap_or_else(|| date.and_hms_opt(0, 0, 0).expect("midnight exists"));
    match tz.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        // A repeated wall time (fall back): the first occurrence, like the
        // sessions of 38.1.
        chrono::LocalResult::Ambiguous(earlier, _) => earlier.timestamp(),
        chrono::LocalResult::None => {
            let later = naive + Duration::hours(1);
            tz.from_local_datetime(&later)
                .earliest()
                .map(|dt| dt.timestamp())
                .unwrap_or_else(|| later.and_utc().timestamp())
        }
    }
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

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct BucketCase {
        anchor: String,
        chart_seconds: i64,
        time: i64,
        expect: i64,
        note: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CtraderCalendar {
        symbol: String,
        source: String,
        from: i64,
        to: i64,
        h1: Vec<FixtureBar>,
        h4: Vec<FixtureBar>,
        d1: Vec<FixtureBar>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct M1Calendar {
        symbol: String,
        steps: Vec<FixtureBar>,
        h4: Vec<FixtureBar>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FuturesCalendar {
        anchor: String,
        steps: Vec<FixtureBar>,
        h4: Vec<FixtureBar>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CalendarFixture {
        note: String,
        buckets: Vec<BucketCase>,
        ctrader: CtraderCalendar,
        m1: M1Calendar,
        futures: FuturesCalendar,
        #[serde(default)]
        utc: Option<FuturesCalendar>,
    }

    fn calendar_fixture() -> CalendarFixture {
        let raw = include_str!("../../../fixtures/stepper/calendar.json");
        serde_json::from_str(raw).expect("calendar fixtures parse")
    }

    fn all_bars(stepper: &Stepper) -> Vec<Bar> {
        let mut bars = stepper.closed().to_vec();
        bars.extend(stepper.forming().copied());
        bars
    }

    fn assert_same_bar(got: &Bar, want: &Bar, what: &str) {
        assert_eq!(got.time, want.time, "{what}: bucket start");
        for (name, a, b) in [
            ("open", got.open, want.open),
            ("high", got.high, want.high),
            ("low", got.low, want.low),
            ("close", got.close, want.close),
        ] {
            assert!(
                (a - b).abs() <= 1e-5,
                "{what} at {}: {name} {a} != {b}",
                got.time
            );
        }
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
    fn calendar_bucket_cases_match_the_hand_computed_boundaries() {
        let fixture = calendar_fixture();
        assert!(fixture.note.contains("56.4a"), "{}", fixture.note);
        for case in fixture.buckets {
            assert!(case.note.len() > 20, "{}", case.note);
            let anchor = Anchor::parse(&case.anchor)
                .unwrap_or_else(|| panic!("unknown anchor {:?}", case.anchor));
            assert_eq!(
                bucket_start(case.time, case.chart_seconds, anchor),
                case.expect,
                "{}: {}s chart at {} ({})",
                case.anchor,
                case.chart_seconds,
                case.time,
                case.note
            );
        }
    }

    /// ROADMAP 56.4a: one DST week replayed from the venue's real H1 bars
    /// builds exactly the venue's own H4 and D1 bars. The demo API keeps only
    /// ~30 days of M1, so the DST week is H1 (the same bucket arithmetic; the
    /// M1 case below is the same check on real M1).
    #[test]
    fn a_real_venue_week_across_dst_builds_its_own_h4_and_d1_bars() {
        let fixture = calendar_fixture();
        let ctrader = fixture.ctrader;
        assert_eq!(ctrader.symbol, "ctrader:EURUSD");
        assert!(
            ctrader.to - ctrader.from >= 12 * 86_400,
            "{}",
            ctrader.source
        );
        assert!(ctrader.h1.len() > 200);

        for (chart_seconds, want) in [(14_400_i64, &ctrader.h4), (86_400, &ctrader.d1)] {
            let mut stepper =
                Stepper::with_anchor(3_600, chart_seconds, 10_000, Anchor::CalendarDay)
                    .expect("stepper");
            for step in &ctrader.h1 {
                stepper
                    .push(step.bar())
                    .unwrap_or_else(|error| panic!("{error}"));
            }
            let got = all_bars(&stepper);
            assert_eq!(got.len(), want.len(), "{chart_seconds}s bar count");
            for (got, want) in got.iter().zip(want) {
                assert_same_bar(got, &want.bar(), &format!("{chart_seconds}s"));
            }
        }

        // No bar exists for Friday's close through the Sunday open: the gap
        // closes Thursday's bar and opens Sunday's, it never fills Saturday.
        let mut stepper =
            Stepper::with_anchor(3_600, 14_400, 10_000, Anchor::CalendarDay).expect("stepper");
        for step in &ctrader.h1 {
            stepper.push(step.bar()).expect("step");
        }
        let new_york: Tz = "America/New_York".parse().expect("zone");
        for bar in all_bars(&stepper) {
            let local = Utc
                .timestamp_opt(bar.time, 0)
                .single()
                .expect("time")
                .with_timezone(&new_york);
            assert_ne!(local.weekday(), chrono::Weekday::Sat, "a Saturday bar");
            if local.weekday() == chrono::Weekday::Sun {
                assert!(local.hour() >= 17, "a Sunday bar before the open");
            }
        }
    }

    /// ROADMAP 56.4a: a futures day opens at 18:00 New York and its H4 bars
    /// are offsets from that open, not from the epoch or the forex open.
    #[test]
    fn a_futures_day_fixture_uses_its_own_open() {
        let fixture = calendar_fixture();
        let futures = fixture.futures;
        let anchor = Anchor::parse(&futures.anchor).expect("anchor");
        assert_eq!(anchor, Anchor::FuturesDay);
        let mut stepper = Stepper::with_anchor(3_600, 14_400, 1_000, anchor).expect("stepper");
        for step in &futures.steps {
            stepper.push(step.bar()).expect("step");
        }
        let got = all_bars(&stepper);
        assert_eq!(got.len(), futures.h4.len());
        for (got, want) in got.iter().zip(&futures.h4) {
            assert_same_bar(got, &want.bar(), "futures H4");
        }
        assert_eq!(got[0].time % 3_600, 0);
    }

    #[test]
    fn a_utc_day_fixture_uses_its_own_buckets() {
        let fixture = calendar_fixture();
        let utc = fixture.utc.expect("calendar fixture has a utc block");
        let anchor = Anchor::parse(&utc.anchor).expect("anchor");
        assert_eq!(anchor, Anchor::UtcDay);
        let mut stepper = Stepper::with_anchor(3_600, 14_400, 1_000, anchor).expect("stepper");
        for step in &utc.steps {
            stepper.push(step.bar()).expect("step");
        }
        let got = all_bars(&stepper);
        assert_eq!(got.len(), utc.h4.len());
        for (got, want) in got.iter().zip(&utc.h4) {
            assert_same_bar(got, &want.bar(), "utc H4");
        }
        assert_eq!(got[0].time % 3_600, 0);
    }

    #[test]
    fn the_symbol_category_picks_the_same_anchor_as_the_typescript_twin() {
        assert_eq!(Anchor::for_symbol("FOREX", None), Anchor::CalendarDay);
        assert_eq!(Anchor::for_symbol("INDICES", None), Anchor::CalendarDay);
        assert_eq!(Anchor::for_symbol("FUTURES", None), Anchor::FuturesDay);
        assert_eq!(Anchor::for_symbol("CRYPTO", None), Anchor::UtcDay);
        assert_eq!(Anchor::for_symbol("FOREX", Some("binance")), Anchor::UtcDay);
    }

    #[test]
    fn a_real_minute_fixture_builds_the_same_h4_bars() {
        let fixture = calendar_fixture();
        let m1 = fixture.m1;
        assert_eq!(m1.symbol, "ctrader:EURUSD");
        assert!(m1.steps.len() > 1_000);
        let mut stepper =
            Stepper::with_anchor(60, 14_400, 10_000, Anchor::CalendarDay).expect("stepper");
        for step in &m1.steps {
            stepper
                .push(step.bar())
                .unwrap_or_else(|error| panic!("{error}"));
        }
        let got = all_bars(&stepper);
        assert_eq!(got.len(), m1.h4.len(), "H4 bar count");
        for (got, want) in got.iter().zip(&m1.h4) {
            assert_same_bar(got, &want.bar(), "M1 to H4");
        }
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
