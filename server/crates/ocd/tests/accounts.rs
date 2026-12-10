//! 39.2 — accounts CRUD, credential hygiene and the connection probe.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use oc_core::broker::{
    Account as BrokerAccount, Balance, BrokerAdapter, BrokerError, BrokerEvent, Capabilities,
    Order, OrderIntent, OrderPatch, PartClose, PlaceAck, Position,
};
use ocd::{accounts::AdapterFactory, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

/// Answers yes for ordinary credentials, no for `hunter2`, and never echoes
/// what it was given.
struct Fake {
    credential: String,
}

impl BrokerAdapter for Fake {
    fn test_connection(&mut self) -> Result<(), String> {
        if self.credential.contains("hunter2") {
            Err("platform rejected the credentials".to_owned())
        } else {
            Ok(())
        }
    }
    fn capabilities(&self) -> Capabilities {
        unimplemented!("not used by the endpoint")
    }
    fn accounts(&self) -> Vec<BrokerAccount> {
        Vec::new()
    }
    fn balance(&self, _: &str) -> Option<Balance> {
        None
    }
    fn positions(&self, _: &str) -> Vec<Position> {
        Vec::new()
    }
    fn orders(&self, _: &str) -> Vec<Order> {
        Vec::new()
    }
    fn place(&mut self, _: &str, _: &OrderIntent, _: &str) -> Result<PlaceAck, BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn modify(&mut self, _: &str, _: &str, _: &OrderPatch) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn cancel(&mut self, _: &str, _: &str) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn close(&mut self, _: &str, _: &PartClose) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn events(&mut self) -> Vec<BrokerEvent> {
        Vec::new()
    }
    fn on_tick(&mut self, _: &str, _: f64, _: f64) {}
}

fn request(method: Method, uri: &str, body: Option<Value>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    ocd::app(state.clone())
        .oneshot(request)
        .await
        .expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"password": "secret"})),
            None,
        ),
    )
    .await;
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

async fn state() -> AppState {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([4_u8; 32], pool.clone()));
    let factory: AdapterFactory = Arc::new(|_platform, credential| {
        Ok(Box::new(Fake {
            credential: credential.to_owned(),
        }) as Box<dyn BrokerAdapter>)
    });
    AppState::new(pool, "secret")
        .with_secrets(Some(store))
        .with_adapters(Some(factory))
}

async fn create(state: &AppState, token: &str, payload: Value) -> Value {
    let response = call(
        state,
        request(Method::POST, "/api/accounts", Some(payload), Some(token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await
}

#[tokio::test]
async fn crud_never_returns_the_credential_or_the_secret_id() {
    let state = state().await;
    let token = login(&state).await;

    let account = create(
        &state,
        &token,
        json!({
            "label": "FTMO 100k",
            "platform": "ctrader",
            "mode": "demo",
            "tags": ["prop", "intraday"],
            "credential": "pw-first-credential",
        }),
    )
    .await;
    let id = account["id"].as_str().expect("id").to_owned();
    assert_eq!(account["label"], "FTMO 100k");
    assert_eq!(account["mode"], "demo");
    assert_eq!(account["hasSecret"], true);
    assert_eq!(account["tradingEnabled"], false);
    assert_eq!(account["tags"], json!(["prop", "intraday"]));
    let text = account.to_string();
    assert!(!text.contains("pw-first-credential"), "{text}");
    assert!(!text.contains("secretId"), "{text}");
    assert!(!text.contains("secret_id"), "{text}");

    let list = body(
        call(
            &state,
            request(Method::GET, "/api/accounts", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(list.as_array().expect("list").len(), 1);
    assert!(!list.to_string().contains("pw-first-credential"));

    let one = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(one["id"], id.as_str());
    assert!(!one.to_string().contains("pw-first-credential"));

    // A patch returns the new label and still hides the (replaced) credential.
    let patched = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"label": "FTMO 200k", "credential": "pw-second-credential"})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(patched["label"], "FTMO 200k");
    assert!(!patched.to_string().contains("pw-second-credential"));

    // `platform` is immutable: the broker cannot change under the account.
    let refused = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"platform": "paper"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let unchanged = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(unchanged["platform"], "ctrader");
    // A label that says `paper` on a real account is still the owner's label.
    let renamed = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"label": "paper"})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(renamed["label"], "paper");
    assert_eq!(renamed["platform"], "ctrader");

    // Exactly one secret row: the replaced one was deleted.
    let (secrets,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(secrets, 1);

    let removed = body(
        call(
            &state,
            request(
                Method::DELETE,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(removed["ok"], true);
    let gone = call(
        &state,
        request(
            Method::GET,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let (secrets,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(secrets, 0);
}

#[tokio::test]
async fn a_live_account_needs_the_explicit_confirmation() {
    let state = state().await;
    let token = login(&state).await;
    let live = json!({
        "label": "Live",
        "platform": "ctrader",
        "mode": "live",
        "credential": "pw",
        "tradingEnabled": true,
    });
    let refused = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(live.clone()),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);

    let mut confirmed = live;
    confirmed["confirmLive"] = json!(true);
    let created = create(&state, &token, confirmed).await;
    assert_eq!(created["tradingEnabled"], true);
    assert_eq!(created["mode"], "live");

    // Turning a demo account into live+enabled needs the same acknowledgement.
    let demo = create(
        &state,
        &token,
        json!({"label": "Demo", "platform": "ctrader", "mode": "demo"}),
    )
    .await;
    let id = demo["id"].as_str().expect("id");
    let refused = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"mode": "live", "tradingEnabled": true})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let ok = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"mode": "live", "tradingEnabled": true, "confirmLive": true})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(ok["tradingEnabled"], true);
}

#[tokio::test]
async fn the_connection_probe_reports_failure_without_the_credential() {
    let state = state().await;
    let token = login(&state).await;
    // Not ctrader: that platform has its own handshake now (50.1), and this
    // test is about the generic adapter probe.
    let good = create(
        &state,
        &token,
        json!({
            "label": "Good",
            "platform": "mt5",
            "mode": "demo",
            "credential": "pw-good",
        }),
    )
    .await;
    let bad = create(
        &state,
        &token,
        json!({
            "label": "Bad",
            "platform": "mt5",
            "mode": "demo",
            "credential": "hunter2",
        }),
    )
    .await;

    let tested = body(
        call(
            &state,
            request(
                Method::POST,
                &format!("/api/accounts/{}/test", good["id"].as_str().unwrap()),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(tested["ok"], true);

    let failed = body(
        call(
            &state,
            request(
                Method::POST,
                &format!("/api/accounts/{}/test", bad["id"].as_str().unwrap()),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["error"], "platform rejected the credentials");
    assert!(!failed.to_string().contains("hunter2"), "{failed}");

    // No credential at all: clear refusal, no crash.
    let bare = create(
        &state,
        &token,
        json!({"label": "Bare", "platform": "mt5", "mode": "demo"}),
    )
    .await;
    let refused = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{}/test", bare["id"].as_str().unwrap()),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unknown_mode_is_a_400_and_unknown_account_is_a_404() {
    let state = state().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({"label": "X", "platform": "p", "mode": "paper"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    for (method, path) in [
        (Method::GET, "/api/accounts/nope"),
        (Method::PATCH, "/api/accounts/nope"),
        (Method::DELETE, "/api/accounts/nope"),
        (Method::POST, "/api/accounts/nope/test"),
    ] {
        let body = (method == Method::PATCH || method == Method::DELETE).then(|| json!({}));
        let response = call(&state, request(method, path, body, Some(&token))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
