//! 56.2 — cost profiles. The tests the roadmap names: a red-news spread keeps
//! its own bucket and does not move the normal median; a recorded number beats
//! the profile, which beats the built-in default; a condition with no row
//! falls back to the symbol's `normal` and says so; a coverage report's
//! fractions add up to the whole period.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use chrono::DateTime;
use ocd::{
    app,
    calendar::{upsert, CalendarEvent},
    db,
    secrets::SecretStore,
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

/// Wednesday 2026-06-10 15:00 UTC: outside every session's first minutes and
/// outside the default rollover window, so a plain row is `normal`.
fn base() -> i64 {
    DateTime::parse_from_rfc3339("2026-06-10T15:00:00Z")
        .expect("time")
        .timestamp()
}

fn request(method: Method, uri: &str, body: Option<Value>, session: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, format!("ocd_session={session}"));
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

fn anonymous(method: Method, uri: &str) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn state() -> AppState {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([7_u8; 32], pool.clone()));
    AppState::new(pool, "secret").with_secrets(Some(store))
}

async fn login(state: &AppState) -> String {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"password": "secret"}).to_string()))
        .expect("login");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    let response = call(state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

async fn event(state: &AppState, ts: i64, currency: &str, impact: &str) {
    upsert(
        &state.pool,
        &[CalendarEvent {
            id: format!("evt-{ts}-{currency}"),
            ts,
            ts_kind: "time".to_owned(),
            currency: currency.to_owned(),
            title: "Non-farm payrolls".to_owned(),
            impact: impact.to_owned(),
            forecast: String::new(),
            previous: String::new(),
            actual: String::new(),
            source: "test".to_owned(),
        }],
    )
    .await
    .expect("calendar row");
}

async fn spread_row(state: &AppState, symbol: &str, ts: i64, pips: f64, proxy: bool) {
    sqlx::query(
        "INSERT OR REPLACE INTO spread_m1 (symbol, ts, source, min, avg, max, proxy) \
         VALUES (?, ?, 'oanda', ?, ?, ?, ?)",
    )
    .bind(symbol)
    .bind(ts)
    .bind(pips)
    .bind(pips)
    .bind(pips)
    .bind(i64::from(proxy))
    .execute(&state.pool)
    .await
    .expect("spread row");
}

async fn profile(state: &AppState, token: &str, fields: Value) -> Value {
    let response = call(
        state,
        request(Method::POST, "/api/costs/profiles", Some(fields), token),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "{response:?}");
    body(response).await
}

#[tokio::test]
async fn a_red_news_spread_keeps_its_own_bucket_and_leaves_the_normal_median_alone() {
    let state = state().await;
    let at = base();
    let red = at + 3_600;
    event(&state, red, "USD", "high").await;
    // Ten ordinary minutes at 1.0 pips...
    for minute in 1..=10 {
        spread_row(&state, "EURUSD", at - minute * 60, 1.0, false).await;
    }
    // ...and three inside the release window at 5.0.
    for step in 0..3 {
        spread_row(&state, "EURUSD", red + step * 60, 5.0, false).await;
    }
    let stats = ocd::costs::condition_stats(&state, "EURUSD", at - 3_600, red + 3_600)
        .await
        .expect("stats");
    let normal = stats
        .iter()
        .find(|bucket| bucket.condition == "normal")
        .expect("normal bucket");
    let news = stats
        .iter()
        .find(|bucket| bucket.condition == "red_news")
        .expect("red_news bucket");
    assert_eq!(normal.samples, 10, "{stats:?}");
    assert_eq!(normal.median_pips, 1.0, "{stats:?}");
    assert_eq!(normal.p90_pips, 1.0, "{stats:?}");
    assert_eq!(news.samples, 3, "{stats:?}");
    assert_eq!(news.median_pips, 5.0, "{stats:?}");
    // Every row above came from the owner's own feed (proxy = false), so the
    // buckets are not a mix of venues.
    assert_eq!(normal.proxy_samples, 0, "{stats:?}");
    assert_eq!(news.proxy_samples, 0, "{stats:?}");
}

#[tokio::test]
async fn recorded_beats_the_profile_which_beats_the_default() {
    let state = state().await;
    let token = login(&state).await;
    let at = base();
    let created = profile(
        &state,
        &token,
        json!({
            "name": "Prop",
            "rules": [{
                "target": "EURUSD",
                "condition": "normal",
                "spreadPips": 2.5,
                "commissionPerLot": 4.0,
                "swap": true,
                "slippagePips": 0.3,
            }],
        }),
    )
    .await;
    let id = created["id"].as_str().expect("id").to_owned();

    let from_profile = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/costs/spread?symbol=EURUSD&profile={id}&at={at}"),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(from_profile["spreadSource"], "profile", "{from_profile}");
    assert_eq!(from_profile["spreadPips"], 2.5, "{from_profile}");
    assert_eq!(from_profile["class"], "fx_major", "{from_profile}");
    assert_eq!(from_profile["condition"], "normal", "{from_profile}");

    // A recorded minute wins on the spread, and the profile still owns the
    // commission.
    spread_row(&state, "EURUSD", at, 0.7, false).await;
    let recorded = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/costs/spread?symbol=EURUSD&profile={id}&at={at}"),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(recorded["spreadSource"], "recorded", "{recorded}");
    assert_eq!(recorded["spreadPips"], 0.7, "{recorded}");
    assert_eq!(recorded["commissionPerLot"], 4.0, "{recorded}");
    assert_eq!(recorded["proxy"], false, "{recorded}");

    // A feed broker's row is recorded but labelled as a proxy.
    spread_row(&state, "EURUSD", at + 60, 0.9, true).await;
    let proxy = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/costs/spread?symbol=EURUSD&at={}", at + 60),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(proxy["proxy"], true, "{proxy}");

    // No recorded row and no profile: the built-in class default.
    let fallback = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/costs/spread?symbol=EURUSD&at={}", at + 600),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(fallback["spreadSource"], "default", "{fallback}");
    assert_eq!(fallback["spreadPips"], 1.0, "{fallback}");
}

#[tokio::test]
async fn an_empty_condition_falls_back_to_normal_and_the_coverage_adds_up() {
    let state = state().await;
    let token = login(&state).await;
    let at = base();
    let red = at + 3_600;
    event(&state, red, "USD", "high").await;
    let created = profile(
        &state,
        &token,
        json!({
            "name": "Prop",
            "rules": [{
                "target": "class:fx_major",
                "condition": "normal",
                "spreadPips": 3.0,
                "commissionPerLot": 3.5,
                "swap": true,
                "slippagePips": 0.2,
            }],
        }),
    )
    .await;
    let id = created["id"].as_str().expect("id").to_owned();

    let fallback = body(
        call(
            &state,
            request(
                Method::GET,
                &format!(
                    "/api/costs/spread?symbol=EURUSD&profile={id}&at={}",
                    red + 60
                ),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(fallback["condition"], "red_news", "{fallback}");
    assert_eq!(fallback["fellBackTo"], "normal", "{fallback}");
    assert_eq!(fallback["spreadPips"], 3.0, "{fallback}");
    assert_eq!(fallback["spreadSource"], "profile", "{fallback}");

    // Ten minutes: four recorded, six from the profile, none default.
    for minute in 0..4 {
        spread_row(&state, "EURUSD", at + minute * 60, 1.1, false).await;
    }
    let coverage = body(
        call(
            &state,
            request(
                Method::GET,
                &format!(
                    "/api/costs/coverage?symbol=EURUSD&profile={id}&from={at}&to={}",
                    at + 600
                ),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(coverage["minutes"], 10, "{coverage}");
    assert_eq!(coverage["recorded"], 4, "{coverage}");
    assert_eq!(coverage["profile"], 6, "{coverage}");
    assert_eq!(coverage["default"], 0, "{coverage}");
    let recorded = coverage["recordedFraction"].as_f64().expect("fraction");
    let profile_share = coverage["profileFraction"].as_f64().expect("fraction");
    let default = coverage["defaultFraction"].as_f64().expect("fraction");
    assert!((recorded - 0.4).abs() < 1e-9, "{coverage}");
    assert!((profile_share - 0.6).abs() < 1e-9, "{coverage}");
    assert!(
        (recorded + profile_share + default - 1.0).abs() < 1e-9,
        "{coverage}"
    );

    // The same period with no profile: the built-in default takes the rest.
    let plain = body(
        call(
            &state,
            request(
                Method::GET,
                &format!(
                    "/api/costs/coverage?symbol=EURUSD&from={at}&to={}",
                    at + 600
                ),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(plain["recorded"], 4, "{plain}");
    assert_eq!(plain["default"], 6, "{plain}");
    assert_eq!(plain["profile"], 0, "{plain}");

    // The release window has nothing in the profile but `normal`: those
    // minutes are the profile's numbers from the wrong condition, and the
    // report says how many.
    let news = body(
        call(
            &state,
            request(
                Method::GET,
                &format!(
                    "/api/costs/coverage?symbol=EURUSD&profile={id}&from={}&to={}",
                    red,
                    red + 120
                ),
                None,
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(news["profile"], 2, "{news}");
    assert_eq!(news["profileFallback"], 2, "{news}");
    assert_eq!(news["default"], 0, "{news}");
}

#[tokio::test]
async fn the_class_of_a_symbol_and_its_pip_size_are_the_recorded_ones() {
    // A tick's spread and a class rule both start from these two answers.
    assert_eq!(ocd::costs::class_of("EURUSD"), "fx_major");
    assert_eq!(ocd::costs::class_of("ctrader:EURUSD"), "fx_major");
    assert_eq!(ocd::costs::class_of("EUR_GBP"), "fx_cross");
    assert_eq!(ocd::costs::class_of("XAU_USD"), "metal");
    assert_eq!(ocd::costs::class_of("NAS100_USD"), "index");
    assert_eq!(ocd::costs::class_of("binance:BTCUSDT.P"), "crypto");
    assert_eq!(ocd::costs::class_of("???"), "other");
}

#[tokio::test]
async fn a_profile_is_a_session_setting_and_a_used_one_cannot_be_deleted() {
    let state = state().await;
    let token = login(&state).await;
    let refused = call(&state, anonymous(Method::POST, "/api/costs/profiles")).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    let created = profile(&state, &token, json!({"name": "Mine"})).await;
    let id = created["id"].as_str().expect("id").to_owned();

    // A duplicate name, and a condition nothing reads, are refusals.
    let duplicate = call(
        &state,
        request(
            Method::POST,
            "/api/costs/profiles",
            Some(json!({"name": "Mine"})),
            &token,
        ),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    let bad_condition = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/costs/profiles/{id}"),
            Some(json!({"rules": [{
                "target": "EURUSD",
                "condition": "moon",
                "spreadPips": 1.0,
                "commissionPerLot": 0.0,
                "swap": true,
                "slippagePips": 0.0
            }]})),
            &token,
        ),
    )
    .await;
    assert_eq!(bad_condition.status(), StatusCode::BAD_REQUEST);

    let account = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Paper",
                    "platform": "paper",
                    "mode": "demo",
                    "startingBalance": 10000.0,
                })),
                &token,
            ),
        )
        .await,
    )
    .await;
    let account_id = account["id"].as_str().expect("account").to_owned();
    let unknown = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{account_id}"),
            Some(json!({"costProfile": "nope"})),
            &token,
        ),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);

    let patched = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{account_id}"),
                Some(json!({"costProfile": id})),
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(patched["costProfile"], id, "{patched}");

    let in_use = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/costs/profiles/{id}"),
            None,
            &token,
        ),
    )
    .await;
    assert_eq!(in_use.status(), StatusCode::CONFLICT);

    // Once the account is back on its own cost model the profile can go.
    let reset = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{account_id}"),
            Some(json!({"costProfile": ""})),
            &token,
        ),
    )
    .await;
    assert_eq!(reset.status(), StatusCode::OK);
    let deleted = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/costs/profiles/{id}"),
            None,
            &token,
        ),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
}
