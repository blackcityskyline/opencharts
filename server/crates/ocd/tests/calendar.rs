//! 46.1 — the weekly feed, its fixtures and the store.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use ocd::{
    calendar::{parse_feed, query, upsert, CalendarService, Fetcher},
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
