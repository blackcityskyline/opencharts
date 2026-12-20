//! 70.29 (2): lab runs, reports and strategies belong to the user who made
//! them. A second user cannot list, read, re-run, journal, Monte Carlo or
//! compare the owner's records over HTTP or MCP, and legacy lab files are
//! backfilled to the owner at startup.

use std::{net::SocketAddr, path::Path, process::Command};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Option<Value>, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, format!("ocd_session={cookie}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

fn with_header(mut request: Request<Body>, name: &str, value: &str) -> Request<Body> {
    let name: header::HeaderName = name.parse().expect("header name");
    let value = header::HeaderValue::from_str(value).expect("header value");
    request.headers_mut().insert(name, value);
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("body");
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn json_body(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = serde_json::from_str(&text(response).await).unwrap_or(Value::Null);
    (status, body)
}

async fn login(state: &AppState, name: &str, password: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": name, "password": password })),
            None,
        ),
    )
    .await;
    let status = response.status();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .and_then(|pair| pair.strip_prefix("ocd_session="))
        .map(str::to_owned);
    assert_eq!(
        status,
        StatusCode::OK,
        "login as {name}: {}",
        text(response).await
    );
    cookie.expect("session cookie")
}

async fn set_pin_and_unlock(state: &AppState, session: &str, pin: &str) -> String {
    let set = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": pin })),
            Some(session),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK, "set pin: {}", text(set).await);
    let unlocked = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": pin })),
            Some(session),
        ),
    )
    .await;
    let status = unlocked.status();
    let cookie = unlocked
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .and_then(|pair| pair.strip_prefix("ocd_trading="))
        .map(str::to_owned);
    assert_eq!(status, StatusCode::OK, "unlock: {}", text(unlocked).await);
    cookie.expect("unlock cookie")
}

async fn create_token(state: &AppState, session: &str, unlock: &str, label: &str) -> String {
    let mut token = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({ "label": label, "scopes": ["read", "journal"] })),
        Some(session),
    );
    token.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let response = call(state, token).await;
    let status = response.status();
    let body = json_body(response).await.1;
    assert_eq!(status, StatusCode::OK, "create token: {body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn mcp_call(state: &AppState, bearer: &str, method: &str, params: Value) -> Value {
    let response = call(
        state,
        with_header(
            request(
                Method::POST,
                "/mcp",
                Some(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })),
                None,
            ),
            "authorization",
            &format!("Bearer {bearer}"),
        ),
    )
    .await;
    json_body(response).await.1
}

async fn mcp_tool(state: &AppState, bearer: &str, name: &str, arguments: Value) -> Value {
    mcp_call(
        state,
        bearer,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await
}

fn mcp_data(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], json!(false), "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    serde_json::from_str(text).expect("tool json")
}

fn listed_ids(list: &Value) -> Vec<String> {
    list["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("runs list: {list}"))
        .iter()
        .filter_map(|run| run["id"].as_str().map(str::to_owned))
        .collect()
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn seed_legacy_lab(dir: &Path) {
    std::fs::create_dir_all(dir.join("runs/run1700000000")).expect("legacy run dir");
    std::fs::create_dir_all(dir.join("strategies")).expect("legacy strategies dir");
    let config = json!({
        "symbol": "EURUSD",
        "stepSeconds": 60,
        "steps": [{ "time": 1_700_000_040, "open": 1.1, "high": 1.1, "low": 1.1, "close": 1.1, "volume": 1.0 }],
        "spec": { "tickSize": 0.0001, "contractSize": 100_000.0 },
        "costs": { "commissionPerLot": 0.0 },
    });
    let source = "strategy({ id: 'legacy-secret', name: 'legacy-secret', onStep(c) {} });";
    let run = json!({
        "id": "run1700000000",
        "createdAt": 1_700_000_000,
        "state": "done",
        "strategy": { "name": "legacy-secret", "hash": "legacyhash", "source": source },
        "parameters": null,
        "trials": null,
        "symbol": "EURUSD",
        "stepSeconds": 60,
        "costs": { "commissionPerLot": 0.0 },
        "seed": 1,
        "ocdVersion": "test",
        "dataRange": { "steps": 1, "from": 1_700_000_040, "to": 1_700_000_040 },
        "config": config,
        "resultHash": "legacyhash",
        "summary": { "trades": 1, "fills": 0, "orders": 0 },
    });
    let brief = json!({
        "id": "run1700000000",
        "createdAt": 1_700_000_000,
        "state": "done",
        "strategy": { "name": "legacy-secret", "hash": "legacyhash" },
        "symbol": "EURUSD",
        "resultHash": "legacyhash",
        "summary": { "trades": 1, "fills": 0, "orders": 0 },
    });
    let trades = json!([{
        "symbol": "EURUSD", "side": "long", "lots": 0.1,
        "entry": 1.1, "exit": 1.102, "openedAt": 100, "closedAt": 200,
    }]);
    std::fs::write(
        dir.join("runs/run1700000000/run.json"),
        serde_json::to_vec_pretty(&run).unwrap(),
    )
    .expect("legacy run");
    std::fs::write(
        dir.join("runs/run1700000000/summary.json"),
        serde_json::to_vec_pretty(&brief).unwrap(),
    )
    .expect("legacy summary");
    std::fs::write(
        dir.join("runs/run1700000000/trades.json"),
        serde_json::to_vec_pretty(&trades).unwrap(),
    )
    .expect("legacy trades");
    std::fs::write(dir.join("strategies/legacy.js"), source).expect("legacy strategy");
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "legacy lab"]);
}

#[tokio::test]
async fn lab_records_and_strategies_belong_to_their_user_and_legacy_files_go_to_the_owner() {
    let lab = std::env::temp_dir().join(format!("ocd-lab-isolation-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&lab);
    std::env::set_var("OCD_LAB_DIR", &lab);
    seed_legacy_lab(&lab);

    let pool = db::open_memory().await.expect("db");
    let owner_id = ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("owner");
    let second_id = ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let state = AppState::new(pool.clone(), "secret").with_owner(owner_id);
    let owner = login(&state, "owner", "secret").await;
    let second = login(&state, "second", "pw2").await;

    // The legacy run and strategy are the owner's after startup backfill.
    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::GET,
                "/api/backtest/runs/run1700000000",
                None,
                Some(&owner),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner legacy run: {body}");
    assert_eq!(
        body["userId"],
        json!(owner_id),
        "legacy run backfilled: {body}"
    );

    let (status, body) = json_body(
        call(
            &state,
            request(Method::GET, "/api/backtest/runs", None, Some(&owner)),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.to_string().contains("legacy-secret"),
        "owner lists the legacy run: {body}"
    );

    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::GET,
                "/api/backtest/strategies/legacy",
                None,
                Some(&owner),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner legacy strategy: {body}");
    assert!(
        body["source"]
            .as_str()
            .is_some_and(|source| source.contains("legacy-secret")),
        "{body}"
    );

    // The second user sees none of the legacy records and cannot mutate them.
    let (status, body) = json_body(
        call(
            &state,
            request(Method::GET, "/api/backtest/runs", None, Some(&second)),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.to_string().contains("legacy-secret"),
        "second user listed the owner's legacy run: {body}"
    );
    for path in [
        "/api/backtest/runs/run1700000000",
        "/api/backtest/runs/run1700000000/report",
    ] {
        let (status, body) =
            json_body(call(&state, request(Method::GET, path, None, Some(&second))).await).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::POST,
                "/api/backtest/runs/run1700000000/rerun",
                None,
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "foreign rerun: {body}");
    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::POST,
                "/api/backtest/runs/run1700000000/journal",
                Some(json!({ "account": "" })),
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "foreign journal: {body}");
    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::POST,
                "/api/backtest/runs/run1700000000/monte-carlo",
                Some(json!({ "seed": 1, "rounds": 10 })),
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "foreign monte carlo: {body}");

    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::GET,
                "/api/backtest/strategies/legacy",
                None,
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "foreign strategy: {body}");

    // A second user's save under the same name does not replace the owner's.
    let second_source = "strategy({ id: 'second-legacy', name: 'second-legacy' });";
    let (status, body) = json_body(
        call(
            &state,
            request(
                Method::PUT,
                "/api/backtest/strategies/legacy",
                Some(json!({ "source": second_source })),
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "second strategy save: {body}");
    let (_, owner_strategy) = json_body(
        call(
            &state,
            request(
                Method::GET,
                "/api/backtest/strategies/legacy",
                None,
                Some(&owner),
            ),
        )
        .await,
    )
    .await;
    assert!(
        owner_strategy["source"]
            .as_str()
            .is_some_and(|source| source.contains("legacy-secret")),
        "the second user's save overwrote the owner's strategy: {owner_strategy}"
    );
    let (_, second_strategy) = json_body(
        call(
            &state,
            request(
                Method::GET,
                "/api/backtest/strategies/legacy",
                None,
                Some(&second),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(second_strategy["source"], json!(second_source));

    // New runs written by the background recorder carry their submitting user.
    let config = json!({
        "symbol": "EURUSD",
        "stepSeconds": 60,
        "steps": [{ "time": 1_700_000_040, "open": 1.1, "high": 1.1, "low": 1.1, "close": 1.1, "volume": 1.0 }],
        "spec": {
            "tickSize": 0.0001, "tickValue": 10.0, "lotStep": 0.01, "minLot": 0.01,
            "maxLot": 100.0, "contractSize": 100_000.0, "base": "EUR", "quote": "USD",
            "accountCurrency": "USD"
        },
        "account": {
            "status": "active", "equity": 10000, "balance": 10000,
            "marginUsed": 0, "positions": [], "orders": [], "dayResult": 0
        },
        "costs": { "commissionPerLot": 0.0 },
    });
    let mut run_ids = Vec::new();
    for (session, expected_user) in [(&owner, owner_id), (&second, second_id)] {
        let source = format!(
            "strategy({{ id: 'run-{expected_user}', name: 'run-{expected_user}', onStep(c) {{}} }});"
        );
        let response = call(
            &state,
            request(
                Method::POST,
                "/api/backtest/jobs",
                Some(json!({ "source": source, "config": config })),
                Some(session),
            ),
        )
        .await;
        let (status, body) = json_body(response).await;
        assert_eq!(status, StatusCode::OK, "submit run: {body}");
        let job_id = body["id"].as_str().expect("job id").to_owned();
        state.backtest().run_pending();
        let (status, job) = json_body(
            call(
                &state,
                request(
                    Method::GET,
                    &format!("/api/backtest/jobs/{job_id}"),
                    None,
                    Some(session),
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "job: {job}");
        let run_id = job["run"]
            .as_str()
            .unwrap_or_else(|| panic!("recorded run: {job}"))
            .to_owned();
        let (status, record) = json_body(
            call(
                &state,
                request(
                    Method::GET,
                    &format!("/api/backtest/runs/{run_id}"),
                    None,
                    Some(session),
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "own record: {record}");
        assert_eq!(record["userId"], json!(expected_user), "{record}");
        run_ids.push(run_id);
    }
    let (owner_run, second_run) = (&run_ids[0], &run_ids[1]);

    // The owner's list holds both owner's runs and not the second's; and vice versa.
    let (_, owner_list) = json_body(
        call(
            &state,
            request(Method::GET, "/api/backtest/runs", None, Some(&owner)),
        )
        .await,
    )
    .await;
    let owner_ids = listed_ids(&owner_list);
    assert!(owner_ids.iter().any(|id| id == owner_run), "{owner_list}");
    assert!(
        owner_ids.iter().any(|id| id == "run1700000000"),
        "{owner_list}"
    );
    assert!(!owner_ids.iter().any(|id| id == second_run), "{owner_list}");
    let (_, second_list) = json_body(
        call(
            &state,
            request(Method::GET, "/api/backtest/runs", None, Some(&second)),
        )
        .await,
    )
    .await;
    let second_ids = listed_ids(&second_list);
    assert!(
        second_ids.iter().any(|id| id == second_run),
        "{second_list}"
    );
    assert!(
        !second_ids.iter().any(|id| id == owner_run),
        "{second_list}"
    );
    assert!(
        !second_ids.iter().any(|id| id == "run1700000000"),
        "{second_list}"
    );

    // The same isolation holds through bearer tokens on MCP.
    let owner_unlock = set_pin_and_unlock(&state, &owner, "111111").await;
    let second_unlock = set_pin_and_unlock(&state, &second, "222222").await;
    let owner_token = create_token(&state, &owner, &owner_unlock, "owner lab").await;
    let second_token = create_token(&state, &second, &second_unlock, "second lab").await;

    let owner_mcp = mcp_data(&mcp_tool(&state, &owner_token, "experiments_list", json!({})).await);
    let owner_mcp_ids = listed_ids(&owner_mcp);
    assert!(
        owner_mcp_ids.iter().any(|id| id == owner_run),
        "owner MCP list: {owner_mcp}"
    );
    assert!(
        !owner_mcp_ids.iter().any(|id| id == second_run),
        "owner MCP list saw another user's run: {owner_mcp}"
    );
    let second_mcp =
        mcp_data(&mcp_tool(&state, &second_token, "experiments_list", json!({})).await);
    let second_mcp_ids = listed_ids(&second_mcp);
    assert!(
        second_mcp_ids.iter().any(|id| id == second_run),
        "second MCP list: {second_mcp}"
    );
    assert!(
        !second_mcp_ids.iter().any(|id| id == owner_run),
        "second MCP list saw the owner's run: {second_mcp}"
    );
    assert!(
        !second_mcp_ids.iter().any(|id| id == "run1700000000"),
        "second MCP list saw the owner's legacy run: {second_mcp}"
    );

    let refused = mcp_tool(
        &state,
        &second_token,
        "backtest_report",
        json!({ "id": owner_run }),
    )
    .await;
    assert_eq!(
        refused["result"]["isError"],
        json!(true),
        "second MCP read the owner's report: {refused}"
    );
    let refused = mcp_tool(
        &state,
        &second_token,
        "experiments_compare",
        json!({ "ids": [owner_run, second_run] }),
    )
    .await;
    assert_eq!(
        refused["result"]["isError"],
        json!(true),
        "second MCP compared the owner's run: {refused}"
    );

    // A legacy token without a stamped user is the owner's, never global.
    sqlx::query("UPDATE api_tokens SET user_id = NULL WHERE label = 'owner lab'")
        .execute(&pool)
        .await
        .unwrap();
    let legacy_mcp = mcp_data(&mcp_tool(&state, &owner_token, "experiments_list", json!({})).await);
    let legacy_ids = listed_ids(&legacy_mcp);
    assert!(
        legacy_ids.iter().any(|id| id == owner_run),
        "legacy token lost the owner's run: {legacy_mcp}"
    );
    assert!(
        !legacy_ids.iter().any(|id| id == second_run),
        "legacy token saw the second user's run: {legacy_mcp}"
    );

    std::env::remove_var("OCD_LAB_DIR");
    let _ = std::fs::remove_dir_all(&lab);
}
