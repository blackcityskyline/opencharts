//! 46.1 — the weekly feed, its fixtures and the store.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use std::time::Duration;

use ocd::{
    calendar::{
        backfill, parse_feed, parse_month_arg, parse_month_page, query, upsert, CalendarService,
        Fetcher,
    },
    db::open_memory,
};

const WEEK: &str = include_str!("../../../fixtures/calendar/ff_calendar_thisweek.json");

#[test]
fn parses_every_field_of_the_real_week_feed() {
    let events = parse_feed(WEEK).expect("the real feed parses");
    assert_eq!(events.len(), 105);
    assert!(events.windows(2).all(|pair| pair[0].ts <= pair[1].ts));

    let holiday = events
        .iter()
        .find(|event| event.title == "Italian Bank Holiday")
        .expect("the holiday is in the fixture");
    assert_eq!(holiday.currency, "EUR");
    assert_eq!(holiday.impact, "holiday");
    assert_eq!(holiday.ts_kind, "time");
    assert_eq!(holiday.source, "week");
    assert_eq!(holiday.forecast, "");
    assert_eq!(holiday.previous, "");

    let full = events
        .iter()
        .find(|event| !event.forecast.is_empty() && !event.previous.is_empty())
        .expect("a fully populated event");
    assert_eq!(full.impact, "low");
    assert_eq!(full.id.len(), 64);
    // The feed's date carries an offset; 19:29 -05:00 is the next UTC day.
    let dated = events
        .iter()
        .find(|event| event.title == "ANZ Job Advertisements m/m")
        .expect("first event");
    assert_eq!(dated.ts, 1_796_603_340);
}

#[test]
fn refuses_a_body_that_is_not_the_feed() {
    assert!(parse_feed("<html>blocked</html>").is_err());
    assert!(parse_feed("[]").expect("an empty week is valid").is_empty());
}

#[tokio::test]
async fn upsert_is_idempotent_and_never_erases_an_actual() {
    let pool = open_memory().await.expect("db");
    let mut events = parse_feed(WEEK).expect("fixture");
    events.truncate(3);
    events[0].actual = "1.2%".to_owned();

    assert_eq!(upsert(&pool, &events).await.expect("first"), 3);
    // The weekly feed carries no `actual`, and must not erase the month page's.
    let mut again = events.clone();
    again[0].actual.clear();
    again[0].forecast = "changed".to_owned();
    assert_eq!(upsert(&pool, &again).await.expect("second"), 3);

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_events")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 3);
    let rows = query(&pool, 0, i64::MAX / 2, &[], &[]).await.expect("rows");
    assert_eq!(rows.len(), 3);
    let first = rows
        .iter()
        .find(|row| row.id == events[0].id)
        .expect("the first row");
    assert_eq!(first.actual, "1.2%");
    assert_eq!(first.forecast, "changed");
}

#[tokio::test]
async fn reads_are_filtered_and_in_time_order() {
    let pool = open_memory().await.expect("db");
    let events = parse_feed(WEEK).expect("fixture");
    upsert(&pool, &events).await.expect("seed");

    let all = query(&pool, 0, i64::MAX / 2, &[], &[]).await.expect("all");
    assert_eq!(all.len(), events.len());

    let high = query(&pool, 0, i64::MAX / 2, &[], &["high".to_owned()])
        .await
        .expect("high");
    assert!(!high.is_empty());
    assert!(high.iter().all(|row| row.impact == "high"));

    let usd = query(&pool, 0, i64::MAX / 2, &["USD".to_owned()], &[])
        .await
        .expect("USD");
    assert!(!usd.is_empty());
    assert!(usd.iter().all(|row| row.currency == "USD"));
}

fn counting_fetcher(calls: Arc<AtomicUsize>) -> Fetcher {
    Arc::new(move |_url| {
        let calls = calls.clone();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok((200, WEEK.to_owned()))
        })
    })
}

#[tokio::test]
async fn the_same_feed_is_not_read_twice_inside_a_minute() {
    let service = CalendarService::with_fetcher(counting_fetcher(Arc::new(AtomicUsize::new(0))));
    assert!(service.claim("feed", 1_000).await);
    assert!(!service.claim("feed", 1_030).await);
    assert!(!service.claim("feed", 1_059).await);
    assert!(service.claim("feed", 1_060).await);
}

#[tokio::test]
async fn a_feed_outage_keeps_the_stored_rows() {
    let pool = open_memory().await.expect("db");
    let events = parse_feed(WEEK).expect("fixture");
    upsert(&pool, &events).await.expect("seed");

    let offline: Fetcher = Arc::new(|_url| Box::pin(async { Err("offline".to_owned()) }));
    let service = CalendarService::with_fetcher(offline);
    assert!(service.refresh_week(&pool).await.is_err());

    let rows = query(&pool, 0, i64::MAX / 2, &[], &[]).await.expect("rows");
    assert_eq!(rows.len(), events.len());
}

#[tokio::test]
async fn a_429_starts_the_hour_backoff() {
    let pool = open_memory().await.expect("db");
    let blocked: Fetcher = Arc::new(|_url| Box::pin(async { Ok((429, String::new())) }));
    let service = CalendarService::with_fetcher(blocked.clone());
    let error = service.refresh_week(&pool).await.expect_err("429");
    assert!(error.contains("hour"), "{error}");

    // The flag answers before the fetcher: the next call still refuses.
    let again = service
        .refresh_week(&pool)
        .await
        .expect_err("still backing off");
    assert!(again.contains("backing off"), "{again}");
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_events")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 0);
}

const MONTH: &str = include_str!("../../../fixtures/calendar/ff_calendar_dec2026_trimmed.html");

#[test]
fn parses_the_trimmed_month_page() {
    let events = parse_month_page(MONTH).expect("the trimmed page parses");
    assert!(events.len() >= 60, "{}", events.len());

    // A real `All` currency event: the month page has what the week lacked.
    let all = events
        .iter()
        .find(|event| event.currency == "All")
        .expect("an All currency event");
    assert_eq!(all.title, "G20 Meetings");
    assert_eq!(all.source, "month");
    assert_eq!(all.ts_kind, "tentative");

    // The page's own word for a whole-day event.
    let holiday = events
        .iter()
        .find(|event| event.ts_kind == "all_day" && event.impact == "holiday")
        .expect("a masked all-day holiday");
    assert_eq!(holiday.title, "Italian Bank Holiday");

    // Every field, including the one the week does not carry.
    let filled = events
        .iter()
        .find(|event| !event.actual.is_empty() && !event.forecast.is_empty())
        .expect("an event with values");
    assert!(filled.ts > 1_700_000_000);
    assert!(!filled.previous.is_empty());
}

#[tokio::test]
async fn a_late_actual_fills_in_once() {
    let pool = open_memory().await.expect("db");
    let page = parse_month_page(MONTH).expect("fixture");
    let filled = page
        .iter()
        .find(|event| !event.actual.is_empty())
        .expect("an event with an actual")
        .clone();
    let mut missing = filled.clone();
    missing.actual.clear();
    missing.forecast.clear();
    upsert(&pool, &[missing]).await.expect("seed");

    let calls = Arc::new(AtomicUsize::new(0));
    let fetch: Fetcher = Arc::new(move |_url| {
        let calls = calls.clone();
        let body = MONTH.to_owned();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok((200, body))
        })
    });
    let service = CalendarService::with_fetcher(fetch);

    // One minute after the event.
    let wrote = service
        .poll_actuals_at(&pool, filled.ts + 60)
        .await
        .expect("poll");
    assert!(wrote > 0);
    let rows = query(
        &pool,
        filled.ts,
        filled.ts + 1,
        std::slice::from_ref(&filled.currency),
        &[],
    )
    .await
    .expect("row");
    assert_eq!(rows[0].actual, filled.actual);
    assert_eq!(rows[0].forecast, filled.forecast);

    // The same minute is not read twice.
    let wrote = service
        .poll_actuals_at(&pool, filled.ts + 61)
        .await
        .expect("second poll");
    assert_eq!(wrote, 0);
}

#[tokio::test]
async fn the_poll_schedule_reads_at_most_once_a_minute() {
    let pool = open_memory().await.expect("db");
    let page = parse_month_page(MONTH).expect("fixture");
    // An event the page itself leaves blank, so it stays due on every tick.
    let event = page
        .iter()
        .find(|event| {
            event.actual.is_empty()
                && event.forecast.is_empty()
                && event.previous.is_empty()
                && event.ts_kind == "time"
        })
        .expect("a blank event")
        .clone();
    upsert(&pool, std::slice::from_ref(&event))
        .await
        .expect("seed");

    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let fetch: Fetcher = Arc::new(move |_url| {
        let calls = counted.clone();
        let body = MONTH.to_owned();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok((200, body))
        })
    });
    let service = CalendarService::with_fetcher(fetch);
    let ts = event.ts;

    // 1 minute: the first read.
    assert!(service.poll_actuals_at(&pool, ts + 60).await.expect("1m") > 0);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    // The same minute cannot read again.
    assert_eq!(
        service.poll_actuals_at(&pool, ts + 61).await.expect("1m+1"),
        0
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    // 3 minutes: the second read.
    assert!(service.poll_actuals_at(&pool, ts + 180).await.expect("3m") > 0);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    // 5 minutes: nothing scheduled, no read.
    assert_eq!(
        service.poll_actuals_at(&pool, ts + 300).await.expect("5m"),
        0
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    // 10 minutes: the third read.
    assert!(service.poll_actuals_at(&pool, ts + 600).await.expect("10m") > 0);
    assert_eq!(calls.load(Ordering::Relaxed), 3);
}

#[test]
fn month_arguments_are_checked() {
    assert_eq!(parse_month_arg("2020-01").expect("jan"), (2020, 1));
    assert_eq!(parse_month_arg("2026-12").expect("dec"), (2026, 12));
    assert!(parse_month_arg("2020-13").is_err());
    assert!(parse_month_arg("2020").is_err());
    assert!(parse_month_arg("jan.2020").is_err());
    let (year, month) = parse_month_arg("now").expect("now");
    assert!((1970..=9999).contains(&year));
    assert!((1..=12).contains(&month));
}

fn month_fetcher(seen: Arc<std::sync::Mutex<Vec<String>>>) -> Fetcher {
    Arc::new(move |url| {
        let seen = seen.clone();
        let body = MONTH.to_owned();
        Box::pin(async move {
            seen.lock().expect("lock").push(url);
            Ok((200, body))
        })
    })
}

#[tokio::test]
async fn backfill_reads_missing_months_once() {
    let pool = open_memory().await.expect("db");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = CalendarService::with_fetcher(month_fetcher(seen.clone()));

    let report = backfill(&pool, &service, (2020, 1), (2020, 3), Duration::ZERO)
        .await
        .expect("backfill");
    assert_eq!(report.months, 3);
    assert_eq!(report.already_done, 0);
    assert_eq!(
        report.rows,
        3 * parse_month_page(MONTH).expect("fixture").len()
    );
    let urls = seen.lock().expect("lock").clone();
    assert_eq!(urls.len(), 3);
    assert!(urls[0].ends_with("jan.2020"), "{}", urls[0]);
    assert!(urls[1].ends_with("feb.2020"), "{}", urls[1]);
    assert!(urls[2].ends_with("mar.2020"), "{}", urls[2]);

    // A second run has nothing to read.
    let report = backfill(&pool, &service, (2020, 1), (2020, 3), Duration::ZERO)
        .await
        .expect("second");
    assert_eq!(report.months, 0);
    assert_eq!(report.already_done, 3);
    assert_eq!(seen.lock().expect("lock").len(), 3);

    let (done,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_months")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(done, 3);
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_events")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows, parse_month_page(MONTH).expect("fixture").len() as i64);
}

#[tokio::test]
async fn backfill_resumes_after_the_month_it_stopped_on() {
    let pool = open_memory().await.expect("db");
    let calls = Arc::new(AtomicUsize::new(0));
    let failing = calls.clone();
    let fetch: Fetcher = Arc::new(move |_url| {
        let calls = failing.clone();
        Box::pin(async move {
            if calls.fetch_add(1, Ordering::Relaxed) == 1 {
                Ok((429, String::new()))
            } else {
                Ok((200, MONTH.to_owned()))
            }
        })
    });
    let service = CalendarService::with_fetcher(fetch);
    let error = backfill(&pool, &service, (2020, 1), (2020, 3), Duration::ZERO)
        .await
        .expect_err("429");
    assert!(error.contains("stops here"), "{error}");
    let (done,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_months")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(done, 1);

    // The next run starts at February, not January.
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = CalendarService::with_fetcher(month_fetcher(seen.clone()));
    let report = backfill(&pool, &service, (2020, 1), (2020, 3), Duration::ZERO)
        .await
        .expect("resume");
    assert_eq!(report.already_done, 1);
    assert_eq!(report.months, 2);
    assert!(seen.lock().expect("lock")[0].ends_with("feb.2020"));
}
