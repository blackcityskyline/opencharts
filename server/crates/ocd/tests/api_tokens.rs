//! 39.5 — scoped API tokens: minted only while unlocked, hashed at rest,
//! listed without the value, enforced per route class, revoked by deletion.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: Option<&str>,
    trading: Option<&str>,
    bearer: Option<&str>,
    account: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let mut cookies = Vec::new();
    if let Some(session) = session {
        cookies.push(format!("ocd_session={session}"));
    }
    if let Some(trading) = trading {
        cookies.push(format!("ocd_trading={trading}"));
    }
    if !cookies.is_empty() {
        builder = builder.header(header::COOKIE, cookies.join("; "));
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(account) = account {
        builder = builder.header("x-ocd-account", account);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

fn session_request(method: Method, uri: &str, body: Option<Value>, session: &str) -> Request<Body> {
    request(method, uri, body, Some(session), None, None, None)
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

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"password": "secret"})),
            None,
            None,
            None,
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
        .expect("cookie")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

/// Unlock trading and return the `ocd_trading` cookie value.
async fn unlock(state: &AppState, session: &str) -> String {
    let response = call(
        state,
        session_request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "123456"})),
            session,
        ),
    )
    .await;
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
        .strip_prefix("ocd_trading=")
        .expect("cookie name")
        .to_owned()
}

async fn mint(
    state: &AppState,
    session: &str,
    trading: &str,
    payload: Value,
) -> (StatusCode, Value) {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/api-tokens",
            Some(payload),
            Some(session),
            Some(trading),
            None,
            None,
        ),
    )
    .await;
    let status = response.status();
    (status, body(response).await)
}

async fn enable_account(state: &AppState, session: &str) -> String {
    let created = body(
        call(
            state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Token", "platform": "fake", "mode": "demo"})),
                session,
            ),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().expect("id").to_owned();
    let patched = call(
        state,
        session_request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"tradingEnabled": true})),
            session,
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK);
    id
}

/// 70.3: a disabled account ends its cookies because `auth::session_valid`
/// joins `users`; the bearer lookup did not, so the account's API tokens kept
/// working after it was disabled.
#[tokio::test]
async fn a_disabled_users_token_is_refused() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    assert_eq!(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({"pin": "123456"})),
                &session
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    let trading = unlock(&state, &session).await;
    let (status, created) = mint(&state, &session, &trading, json!({"label": "AI"})).await;
    assert_eq!(status, StatusCode::OK);
    let token = created["token"].as_str().expect("token").to_owned();

    let live = call(
        &state,
        request(Method::GET, "/api/me", None, None, None, Some(&token), None),
    )
    .await;
    assert_eq!(live.status(), StatusCode::OK);

    sqlx::query("UPDATE users SET disabled = 1")
        .execute(&state.pool)
        .await
        .expect("disable");
    let after = call(
        &state,
        request(Method::GET, "/api/me", None, None, None, Some(&token), None),
    )
    .await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tokens_are_minted_only_unlocked_hashed_at_rest_and_scoped_per_route() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;

    // No PIN yet, no unlock: minting is refused.
    let (status, payload) = mint(&state, &session, "", json!({"label": "Too early"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "locked");

    assert_eq!(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({"pin": "123456"})),
                &session
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    let trading = unlock(&state, &session).await;

    // Default scopes: read + journal, never trade.
    let (status, created) = mint(&state, &session, &trading, json!({"label": "AI"})).await;
    assert_eq!(status, StatusCode::OK);
    let token = created["token"].as_str().expect("token").to_owned();
    assert!(token.starts_with("ocd_") && token.len() == 68, "{token}");
    let info = &created["tokenInfo"];
    assert_eq!(info["scopes"], json!(["read", "journal"]));
    assert_eq!(info["label"], "AI");

    // Listed without the value or the hash.
    let listed = body(
        call(
            &state,
            session_request(Method::GET, "/api/api-tokens", None, &session),
        )
        .await,
    )
    .await;
    let text = listed.to_string();
    assert!(!text.contains(&token), "list leaked the token: {text}");
    assert!(!text.to_ascii_lowercase().contains("hash"), "{text}");
    assert_eq!(listed[0]["prefix"], info["prefix"]);

    // The database holds a 64-hex digest and nothing that equals the token.
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT id, label, prefix, hash FROM api_tokens")
            .fetch_all(&state.pool)
            .await
            .expect("rows");
    assert_eq!(rows.len(), 1);
    let stored = format!("{}{}{}{}", rows[0].0, rows[0].1, rows[0].2, rows[0].3);
    assert!(!stored.contains(&token), "a column holds the plaintext");
    assert_eq!(rows[0].3.len(), 64);
    assert!(rows[0].3.chars().all(|c| c.is_ascii_hexdigit()));

    // Read + journal token: reads and kv writes pass.
    for (method, uri, payload, expect) in [
        (Method::GET, "/api/me".to_owned(), None, StatusCode::OK),
        (
            Method::PUT,
            "/api/kv/tokened".to_owned(),
            Some(json!({"value": "1"})),
            StatusCode::OK,
        ),
    ] {
        let response = call(
            &state,
            request(
                method.clone(),
                &uri,
                payload,
                None,
                None,
                Some(&token),
                None,
            ),
        )
        .await;
        let status = response.status();
        let payload = body(response).await;
        assert_eq!(status, expect, "{method} {uri}: {payload}");
    }

    // A read-only token on a write route is 403.
    let (status, read_only) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "Reader", "scopes": ["read"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reader = read_only["token"].as_str().expect("token");
    assert_eq!(
        call(
            &state,
            request(
                Method::PUT,
                "/api/kv/tokened",
                Some(json!({"value": "2"})),
                None,
                None,
                Some(reader),
                None
            )
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &state,
            request(Method::GET, "/api/me", None, None, None, Some(reader), None)
        )
        .await
        .status(),
        StatusCode::OK
    );

    // A journal-only token cannot read.
    let (_, journal_only) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "Journal", "scopes": ["journal"]}),
    )
    .await;
    let journal = journal_only["token"].as_str().expect("token");
    assert_eq!(
        call(
            &state,
            request(
                Method::GET,
                "/api/me",
                None,
                None,
                None,
                Some(journal),
                None
            )
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // An unknown scope is refused; `admin` (53.1) is one of the four.
    let (bad_scope, _) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "X", "scopes": ["owner"]}),
    )
    .await;
    assert_eq!(bad_scope, StatusCode::BAD_REQUEST);
    let (no_lots, _) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "Trader", "scopes": ["trade"]}),
    )
    .await;
    assert_eq!(no_lots, StatusCode::BAD_REQUEST);
    let (no_symbols, _) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "Trader", "scopes": ["trade"], "maxLots": 0.5}),
    )
    .await;
    assert_eq!(no_symbols, StatusCode::BAD_REQUEST);
    let (ok, trade) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "Trader",
            "scopes": ["trade"],
            "maxLots": 0.5,
            "symbols": ["EURUSD"],
        }),
    )
    .await;
    assert_eq!(ok, StatusCode::OK);
    let trader = trade["token"].as_str().expect("token");
    assert_eq!(trade["tokenInfo"]["maxLots"], 0.5);
    assert_eq!(trade["tokenInfo"]["symbols"], json!(["EURUSD"]));

    // Trade scope + kill switch off + a trading-enabled account: allowed.
    let account = enable_account(&state, &session).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({"label": "From a token", "platform": "fake", "mode": "demo"})),
            None,
            None,
            Some(trader),
            Some(&account),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    // Kill switch: same request is refused, and the next unlock resumes.
    assert_eq!(
        call(
            &state,
            session_request(Method::POST, "/api/trading/kill", None, &session)
        )
        .await
        .status(),
        StatusCode::OK
    );
    let killed = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({"label": "Killed", "platform": "fake", "mode": "demo"})),
            None,
            None,
            Some(trader),
            Some(&account),
        ),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(killed).await["error"]["code"], "kill_switch");

    let trading = unlock(&state, &session).await;
    let (_, fresh) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "Fresh",
            "scopes": ["trade"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"],
        }),
    )
    .await;
    let fresh = fresh["token"].as_str().expect("token");
    // Disabled account is refused.
    let disabled = body(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Off", "platform": "fake", "mode": "demo"})),
                &session,
            ),
        )
        .await,
    )
    .await;
    let disabled = disabled["id"].as_str().expect("id");
    let refused = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({"label": "Off", "platform": "fake", "mode": "demo"})),
            None,
            None,
            Some(fresh),
            Some(disabled),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(refused).await["error"]["code"], "account_disabled");

    // Revocation: the row goes, so the next use is an unknown token (401).
    let id = info["id"].as_str().expect("id");
    assert_eq!(
        call(
            &state,
            session_request(
                Method::DELETE,
                &format!("/api/api-tokens/{id}"),
                None,
                &session
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(
            &state,
            request(Method::GET, "/api/me", None, None, None, Some(&token), None)
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    // Revoking twice is a 404.
    assert_eq!(
        call(
            &state,
            session_request(
                Method::DELETE,
                &format!("/api/api-tokens/{id}"),
                None,
                &session
            )
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );

    // A token cannot mint another token, and no token value is in the audit log.
    let (status, _) = mint(&state, &session, "", json!({"label": "From a token"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let audit: Vec<(String,)> = sqlx::query_as("SELECT detail_json FROM audit")
        .fetch_all(&state.pool)
        .await
        .expect("audit");
    let audit = audit
        .into_iter()
        .map(|(detail,)| detail)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!audit.contains(&token), "audit leaked a token");
}

/// 51.8: the creator writes the 51.6 mode and caps, one row per named account.
#[tokio::test]
async fn the_token_table_is_not_readable_by_a_read_token() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    assert_eq!(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({"pin": "123456"})),
                &session
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    let trading = unlock(&state, &session).await;
    let (status, minted) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "reader", "scopes": ["read"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let token = minted["token"].as_str().expect("token");

    // The list names every agent, its accounts and now its modes: it is the
    // owner's table, not something a `read` token may enumerate.
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/api-tokens",
            None,
            None,
            None,
            Some(token),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let payload = body(response).await;
    assert_eq!(payload["error"]["code"], "session_required", "{payload}");
}

#[tokio::test]
async fn a_token_carries_its_mode_and_caps_for_the_named_accounts() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    assert_eq!(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({"pin": "123456"})),
                &session
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    let trading = unlock(&state, &session).await;

    let paper = {
        let created = body(
            call(
                &state,
                session_request(
                    Method::POST,
                    "/api/accounts",
                    Some(json!({
                        "label": "Paper",
                        "platform": "paper",
                        "mode": "demo",
                        "startingBalance": 10_000.0,
                        "currency": "USD",
                        "accounting": "hedging"
                    })),
                    &session,
                ),
            )
            .await,
        )
        .await;
        created["id"].as_str().expect("paper id").to_owned()
    };
    let real = enable_account(&state, &session).await;

    let payload = json!({
        "label": "agent",
        "scopes": ["read", "trade"],
        "maxLots": 0.5,
        "symbols": ["EURUSD"],
        "allowedAccounts": [paper],
        "mode": "auto",
        "maxOpenLots": 1.0,
        "maxLossPerDay": 50.0,
        "maxOrdersPerHour": 5
    });
    let (status, minted) = mint(&state, &session, &trading, payload).await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    assert_eq!(
        minted["tokenInfo"]["modes"],
        json!([{ "accountId": paper, "mode": "auto", "uiMoney": false }]),
        "{minted}"
    );
    let row: (String, Option<f64>, Option<f64>, Option<i64>) = sqlx::query_as(
        "SELECT mode, max_open_lots, max_loss_per_day, max_orders_per_hour \
         FROM agent_modes WHERE account_id = ?",
    )
    .bind(&paper)
    .fetch_one(&state.pool)
    .await
    .expect("mode row");
    assert_eq!(row, ("auto".to_owned(), Some(1.0), Some(50.0), Some(5)));

    // The list shows the mode, so Settings can render it.
    let listed = body(
        call(
            &state,
            session_request(Method::GET, "/api/api-tokens", None, &session),
        )
        .await,
    )
    .await;
    let tokens = listed.as_array().expect("tokens");
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens[0]["modes"],
        json!([{ "accountId": paper, "mode": "auto", "uiMoney": false }])
    );

    // `auto` on an account that is not simulated is refused.
    let (status, refused) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "live",
            "scopes": ["read", "trade"],
            "maxLots": 0.5,
            "symbols": ["EURUSD"],
            "allowedAccounts": [real],
            "mode": "auto"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"]["message"]
        .as_str()
        .expect("message")
        .contains("not a simulated account"));

    // A repeated account would hit the `agent_modes` primary key; the creator
    // dedupes instead of failing after the token row exists.
    let (status, deduped) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "twice",
            "scopes": ["read", "trade"],
            "maxLots": 0.5,
            "symbols": ["EURUSD"],
            "allowedAccounts": [paper, paper],
            "mode": "propose"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deduped}");
    assert_eq!(
        deduped["tokenInfo"]["modes"]
            .as_array()
            .expect("modes")
            .len(),
        1
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_modes WHERE token_id = ?")
        .bind(deduped["tokenInfo"]["id"].as_str().expect("id"))
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(rows, 1);

    // `none` writes no grant, and a token with a mode but no `trade` scope is
    // refused: the creator does not store what it would not offer.
    let (status, off) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "off",
            "scopes": ["read", "trade"],
            "maxLots": 0.5,
            "symbols": ["EURUSD"],
            "allowedAccounts": [paper],
            "mode": "none"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert_eq!(off["tokenInfo"]["modes"], json!([]));
    let grants: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_modes WHERE token_id = ?")
        .bind(off["tokenInfo"]["id"].as_str().expect("id"))
        .fetch_one(&state.pool)
        .await
        .expect("grants");
    assert_eq!(grants, 0);
    let (status, refused) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "read-mode",
            "scopes": ["read"],
            "allowedAccounts": [paper],
            "mode": "propose"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"]["message"]
        .as_str()
        .expect("message")
        .contains("trade"));

    // A mode is per account: without accounts there is nowhere to write it.
    let (status, refused) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "draft",
            "scopes": ["read", "trade"],
            "maxLots": 0.5,
            "symbols": ["EURUSD"],
            "mode": "propose"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"]["message"]
        .as_str()
        .expect("message")
        .contains("allowedAccounts"));
}
