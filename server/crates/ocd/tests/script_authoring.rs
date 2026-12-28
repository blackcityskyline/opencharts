//! 73.6 — AI authoring over API and MCP: an agent saves a draft, tests it in
//! the sandbox, requests an apply, and the owner confirms it. A token can
//! never apply, delete, or touch another user's script.

mod support;
use support::{body_of, call};

use axum::http::{header, Method, StatusCode};
use ocd::{archive::Candle, AppState};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::time::timeout;

fn bars() -> Vec<Candle> {
    (0..12)
        .map(|index| {
            let base = 1.100_00 + (index as f64) * 0.000_10;
            Candle {
                time: 1_774_224_000 + index as i64 * 60,
                open: base,
                high: base + 0.000_20,
                low: base - 0.000_20,
                close: base + 0.000_05,
                volume: 1.0,
            }
        })
        .collect()
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

async fn mcp_call(state: &AppState, token: &str, payload: Value) -> Value {
    let response = call(
        state,
        support::bearer_request(Method::POST, "/mcp", Some(payload), token),
    )
    .await;
    body_of(response).await
}

async fn tool_call(state: &AppState, token: &str, name: &str, args: Value) -> Value {
    mcp_call(
        state,
        token,
        rpc(1, "tools/call", json!({ "name": name, "arguments": args })),
    )
    .await
}

fn tool_data(response: &Value) -> Value {
    assert!(
        response.get("error").is_none(),
        "json-rpc error: {response}"
    );
    assert_eq!(response["result"]["isError"], false, "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

fn tool_error(response: &Value) -> String {
    if response["result"]["isError"] == json!(true) {
        response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    } else {
        panic!("expected a tool error, got {response}")
    }
}

async fn mint_token(state: &AppState, name: &str, password: &str) -> (String, String, String) {
    let response = support::login_as_response(state, name, password).await;
    assert_eq!(response.status(), StatusCode::OK, "login as {name}");
    let session = support::session_cookie(&response);
    let (token, id) = mint_for_session(state, &session, name).await;
    (session, token, id)
}

async fn mint_for_session(state: &AppState, session: &str, name: &str) -> (String, String) {
    let session = session.to_owned();
    let pin = call(
        state,
        support::session_request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            &session,
        ),
    )
    .await;
    assert!(matches!(
        pin.status(),
        StatusCode::OK | StatusCode::BAD_REQUEST
    ));

    let unlocked = call(
        state,
        support::session_request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            &session,
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK, "unlock as {name}");
    let trading = unlocked
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_trading=")
        .expect("trading cookie")
        .to_owned();

    let minted_response = call(
        state,
        support::scoped_request(
            Method::POST,
            "/api/api-tokens",
            Some(json!({ "label": format!("{name} agent"), "scopes": ["read", "journal"] })),
            Some(&session),
            Some(&trading),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(minted_response.status(), StatusCode::OK, "mint for {name}");
    let minted = body_of(minted_response).await;
    let token = minted["token"].as_str().expect("token").to_owned();
    let id = minted["tokenInfo"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    (token, id)
}

async fn session_call(
    state: &AppState,
    session: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = call(state, support::session_request(method, uri, body, session)).await;
    let status = response.status();
    (status, body_of(response).await)
}

async fn bearer_call(
    state: &AppState,
    token: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = call(state, support::bearer_request(method, uri, body, token)).await;
    let status = response.status();
    let value = body_of(response).await;
    (status, value)
}

const SOURCE_V1: &str = r##"indicator({
  id: "agent.ema",
  name: "Agent EMA",
  overlay: true,
  inputs: { length: input.int(2, { min: 1, max: 10 }) },
  plots: { line: { title: "Line", kind: "line", color: "#0ecb81" } },
  setup(c) { return { line: c.ta.sma(c.close, c.inputs.length) }; },
  bar(c, s) { c.plot("line", s.line.at(0)); },
});"##;

const SOURCE_V2: &str = r##"indicator({
  id: "agent.ema",
  name: "Agent EMA",
  overlay: true,
  inputs: { length: input.int(3, { min: 1, max: 10 }) },
  plots: { line: { title: "Line", kind: "line", color: "#2962ff" } },
  setup(c) { return { line: c.ta.sma(c.close, c.inputs.length) }; },
  bar(c, s) { c.plot("line", s.line.at(0)); },
});"##;

#[tokio::test]
async fn agent_saves_tests_and_owner_confirms_the_apply() {
    let cands = bars();
    let (state, cands) = support::seeded_candles(cands).await;
    let (owner_session, token, token_id) = mint_token(&state, "owner", "secret").await;

    // The tool list and the playbook are enough to write a script.
    let listed = mcp_call(&state, &token, rpc(2, "tools/list", json!({}))).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for name in [
        "script_list",
        "script_get",
        "script_save_draft",
        "script_test",
        "script_apply",
    ] {
        assert!(names.contains(&name), "missing {name}: {listed}");
    }
    let resource = mcp_call(
        &state,
        &token,
        rpc(
            3,
            "resources/read",
            json!({ "uri": "ocd://docs/indicator-sdk" }),
        ),
    )
    .await;
    let playbook = resource["result"]["contents"][0]["text"]
        .as_str()
        .expect("playbook text");
    assert!(playbook.contains("indicator({"), "{playbook:.200}");
    assert!(playbook.contains("input.int"), "{playbook:.200}");
    assert!(playbook.contains("c.plot"), "{playbook:.200}");

    let saved = tool_call(
        &state,
        &token,
        "script_save_draft",
        json!({
            "name": "Agent EMA",
            "kind": "indicator",
            "source": SOURCE_V1,
            "message": "agent v1"
        }),
    )
    .await;
    let created = tool_data(&saved);
    let id = created["id"].as_str().expect("script id").to_owned();
    let got = tool_data(&tool_call(&state, &token, "script_get", json!({ "id": id })).await);
    assert_eq!(
        got["appliedVersion"],
        Value::Null,
        "agent draft is not applied"
    );
    assert_eq!(got["versions"][0]["author"], format!("agent:{token_id}"));
    assert_eq!(got["versions"][0]["source"], SOURCE_V1);

    let saved_v2 = tool_call(
        &state,
        &token,
        "script_save_draft",
        json!({ "id": id, "parent": 1, "source": SOURCE_V2, "message": "agent v2" }),
    )
    .await;
    assert_eq!(saved_v2["result"]["isError"], false, "{saved_v2}");
    let got = tool_data(&tool_call(&state, &token, "script_get", json!({ "id": id })).await);
    assert_eq!(got["versions"].as_array().expect("versions").len(), 2);
    assert_eq!(got["versions"][1]["author"], format!("agent:{token_id}"));
    assert_eq!(got["appliedVersion"], Value::Null);

    // The sandbox runs the draft over the archive and summarizes it.
    let tested = tool_call(
        &state,
        &token,
        "script_test",
        json!({
            "source": SOURCE_V2,
            "symbol": "EURUSD",
            "interval": "1m",
            "from": cands[0].time,
            "to": cands.last().unwrap().time + 60
        }),
    )
    .await;
    let report = tool_data(&tested);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["bars"], cands.len() as i64, "{report}");
    assert!(
        report["plots"]["line"]["points"].as_u64().unwrap_or(0) > 0,
        "{report}"
    );

    let broken = tool_call(
        &state,
        &token,
        "script_test",
        json!({
            "source": "indicator({ id: 'broken', name: 'Broken', plots: { line: {} }, bar(c) { c.plot('line', nope); } });",
            "symbol": "EURUSD",
            "interval": "1m",
            "from": cands[0].time,
            "to": cands.last().unwrap().time + 60
        }),
    )
    .await;
    let broken = tool_data(&broken);
    assert_eq!(broken["ok"], false, "{broken}");
    assert_eq!(broken["error"]["kind"], "runtime", "{broken}");
    assert_eq!(broken["error"]["bar"], 0, "{broken}");

    // The agent asks to apply: the pointer stays on the old version and the
    // owner gets a diff to confirm.
    let requested = tool_call(
        &state,
        &token,
        "script_apply",
        json!({ "id": id, "version": 2 }),
    )
    .await;
    let request = tool_data(&requested);
    assert_eq!(request["status"], "pending_owner_confirmation", "{request}");
    let request_id = request["requestId"]
        .as_str()
        .expect("request id")
        .to_owned();
    assert!(request["diff"].is_object(), "{request}");
    let still = tool_data(&tool_call(&state, &token, "script_get", json!({ "id": id })).await);
    assert_eq!(still["appliedVersion"], Value::Null, "agent cannot apply");

    // The owner sees the diff and confirms.
    let (status, pending) = session_call(
        &state,
        &owner_session,
        Method::GET,
        "/api/scripts/apply-requests",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pending}");
    let row = pending["requests"]
        .as_array()
        .expect("requests")
        .iter()
        .find(|row| row["id"] == request_id)
        .unwrap_or_else(|| panic!("request missing: {pending}"));
    assert_eq!(row["origin"], format!("agent:{token_id}"));
    assert!(row["diff"].is_object(), "{row}");
    let (status, confirmed) = session_call(
        &state,
        &owner_session,
        Method::POST,
        &format!("/api/scripts/apply-requests/{request_id}/confirm"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["appliedVersion"], 2, "{confirmed}");
    let applied = tool_data(&tool_call(&state, &token, "script_get", json!({ "id": id })).await);
    assert_eq!(applied["appliedVersion"], 2);
}

#[tokio::test]
async fn a_script_test_cannot_reach_fetch_or_the_page() {
    let (state, _) = support::seeded_candles(bars()).await;
    let (_session, token, _id) = mint_token(&state, "owner", "secret").await;
    let cands = bars();
    for source in [
        "indicator({ id: 'evil1', name: 'Evil', bar(c) { fetch('http://127.0.0.1:1'); } });",
        "indicator({ id: 'evil2', name: 'Evil', bar(c) { document.cookie; } });",
        "indicator({ id: 'evil3', name: 'Evil', bar(c) { parent.postMessage('x', '*'); } });",
    ] {
        let response = tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": source,
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        )
        .await;
        let report = tool_data(&response);
        assert_eq!(report["ok"], false, "{report}");
        let message = report["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("not available in the sandbox"),
            "{message:?} for {source}"
        );
    }
}

#[tokio::test]
async fn an_agent_cannot_apply_delete_or_reach_another_users_script() {
    let (state, owner_session, second_session) = support::two_user_state().await;
    let cands = bars();
    ocd::archive::Archive::new(state.pool.clone())
        .write_m1("oanda", "EURUSD", "1e-5", &cands)
        .await
        .expect("seed bars");
    state.interest().set_source_instruments(
        ocd::source::SourceId::Oanda,
        &[support::instrument(
            "EUR_USD", "CURRENCY", "EUR/USD", 5, 0.02,
        )],
    );
    let (owner_token, _owner_id) = mint_for_session(&state, &owner_session, "owner").await;
    let (second_token, _second_id) = mint_for_session(&state, &second_session, "second").await;

    let created = tool_data(
        &tool_call(
            &state,
            &owner_token,
            "script_save_draft",
            json!({ "name": "Owned", "kind": "indicator", "source": SOURCE_V1 }),
        )
        .await,
    );
    let id = created["id"].as_str().expect("id").to_owned();
    let _ = tool_call(
        &state,
        &owner_token,
        "script_save_draft",
        json!({ "id": id, "parent": 1, "source": SOURCE_V2 }),
    )
    .await;

    // A token cannot change the applied pointer by PATCH.
    let (status, body) = bearer_call(
        &state,
        &owner_token,
        Method::PATCH,
        &format!("/api/scripts/{id}"),
        Some(json!({ "appliedVersion": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // Nor through the owner apply route.
    let (status, body) = bearer_call(
        &state,
        &owner_token,
        Method::POST,
        &format!("/api/scripts/{id}/apply"),
        Some(json!({ "version": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // Nor delete through MCP.
    let deleted = tool_call(&state, &owner_token, "script_delete", json!({ "id": id })).await;
    assert_eq!(deleted["result"]["isError"], true, "{deleted}");
    assert!(!tool_error(&deleted).is_empty());
    // Nor delete through the HTTP route.
    let (status, body) = bearer_call(
        &state,
        &owner_token,
        Method::DELETE,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // A request from one agent is only confirmed by its owner, never by
    // another user and never by the token.
    let request = tool_data(
        &tool_call(
            &state,
            &owner_token,
            "script_apply",
            json!({ "id": id, "version": 2 }),
        )
        .await,
    );
    let request_id = request["requestId"].as_str().expect("request id");
    let (status, body) = bearer_call(
        &state,
        &owner_token,
        Method::POST,
        &format!("/api/scripts/apply-requests/{request_id}/confirm"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = session_call(
        &state,
        &second_session,
        Method::POST,
        &format!("/api/scripts/apply-requests/{request_id}/confirm"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Another user's agent cannot read, save to, or request apply on this
    // script.
    for (name, args) in [
        ("script_get", json!({ "id": id })),
        (
            "script_save_draft",
            json!({ "id": id, "parent": 2, "source": "stolen" }),
        ),
        ("script_apply", json!({ "id": id, "version": 2 })),
    ] {
        let response = tool_call(&state, &second_token, name, args).await;
        assert_eq!(response["result"]["isError"], true, "{name}: {response}");
    }
    // The owner's script still exists and is still unapplied.
    let got = tool_data(&tool_call(&state, &owner_token, "script_get", json!({ "id": id })).await);
    assert_eq!(got["appliedVersion"], Value::Null);
}

#[tokio::test]
async fn script_test_stops_a_busy_loop_within_its_budget() {
    let (state, _) = support::seeded_candles(bars()).await;
    let (_session, token, _id) = mint_token(&state, "owner", "secret").await;
    let cands = bars();
    let source = "indicator({ id: 'busy', name: 'Busy', bar(c) { if (c.i === 0) { const start = Date.now(); while (Date.now() - start < 20000) {} } } });";
    let response = timeout(
        Duration::from_secs(8),
        tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": source,
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        ),
    )
    .await
    .expect("script_test must return before the outer timeout");
    let report = tool_data(&response);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["error"]["kind"], "limit", "{report}");
}

#[tokio::test]
async fn agent_saves_do_not_delete_versions_when_the_retention_cap_is_hit() {
    let (state, _) = support::seeded_candles(bars()).await;
    let (owner_session, token, _id) = mint_token(&state, "owner", "secret").await;
    let (status, body) = session_call(
        &state,
        &owner_session,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(json!({ "value": json!({ "scriptMaxVersions": 2 }).to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created = tool_data(
        &tool_call(
            &state,
            &token,
            "script_save_draft",
            json!({
                "name": "Retained",
                "kind": "indicator",
                "source": "indicator({ id: 'p', name: 'v1', bar(c) {} });"
            }),
        )
        .await,
    );
    let id = created["id"].as_str().expect("id").to_owned();
    for (parent, version) in [(1, 2), (2, 3)] {
        let saved = tool_call(
            &state,
            &token,
            "script_save_draft",
            json!({
                "id": id,
                "parent": parent,
                "source": format!("indicator({{ id: 'p', name: 'v{version}', bar(c) {{}} }});")
            }),
        )
        .await;
        assert_eq!(saved["result"]["isError"], false, "{saved}");
    }
    let got = tool_data(&tool_call(&state, &token, "script_get", json!({ "id": id })).await);
    assert_eq!(
        got["versions"].as_array().expect("versions").len(),
        3,
        "agent save must not prune owner versions: {got}"
    );
}

#[tokio::test]
async fn typescript_source_runs_and_script_check_reports_type_errors() {
    let (state, cands) = support::seeded_candles(bars()).await;
    let (_session, token, _id) = mint_token(&state, "owner", "secret").await;
    let typed = r#"indicator({
  id: "agent.ts",
  name: "Typed",
  plots: { line: {} },
  bar(c: any) {
    const wrong: number = "not a number";
    c.plot("line", c.close.at(0));
  },
});"#;
    let checked =
        tool_data(&tool_call(&state, &token, "script_check", json!({ "source": typed })).await);
    assert_eq!(checked["ok"], false, "{checked}");
    let diagnostics = checked["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diagnostics.iter().any(|item| item["message"]
            .as_str()
            .is_some_and(|message| message.contains("not assignable"))),
        "{checked}"
    );
    assert!(
        diagnostics
            .iter()
            .all(|item| item["line"].as_u64().is_some()),
        "{checked}"
    );

    let unknown = tool_data(
        &tool_call(
            &state,
            &token,
            "script_check",
            json!({ "source": "indicator({ id: 'x', name: 'x', bar(c) { c.nope(); } });" }),
        )
        .await,
    );
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert!(
        unknown["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("no such field 'nope'")),
        "{unknown}"
    );

    let tested = tool_data(
        &tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": typed,
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        )
        .await,
    );
    assert_eq!(
        tested["ok"], true,
        "type errors do not block a run: {tested}"
    );
    assert!(tested["plots"]["line"]["points"].as_u64().unwrap_or(0) > 0);

    let evil = tool_data(
        &tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": "indicator({ id: 'evil-ts', name: 'Evil', bar(c: any) { const f: any = fetch; f('http://127.0.0.1:1'); } });",
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        )
        .await,
    );
    assert_eq!(evil["ok"], false, "{evil}");
    assert!(
        evil["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not available in the sandbox")),
        "{evil}"
    );

    let broken = r#"indicator({
  id: "agent.ts-broken",
  name: "Typed broken",
  plots: { line: {} },
  bar(c: any) {
    const okay: number = 1;
    c.plot("missing", okay);
  },
});"#;
    let failed = tool_data(
        &tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": broken,
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        )
        .await,
    );
    assert_eq!(failed["ok"], false, "{failed}");
    assert_eq!(failed["error"]["kind"], "runtime", "{failed}");
    assert_eq!(
        failed["error"]["line"], 7,
        "runtime line maps to the original TypeScript source: {failed}"
    );
}

#[tokio::test]
async fn the_playbook_prompts_and_capabilities_call_work_together() {
    let cands = bars();
    let (state, cands) = support::seeded_candles(cands).await;
    let (_session, token, _id) = mint_token(&state, "owner", "secret").await;

    let prompts = mcp_call(&state, &token, rpc(10, "prompts/list", json!({}))).await;
    let names: Vec<&str> = prompts["result"]["prompts"]
        .as_array()
        .expect("prompts")
        .iter()
        .filter_map(|prompt| prompt["name"].as_str())
        .collect();
    for name in [
        "write_indicator",
        "fix_script",
        "explain_script",
        "build_backtest",
        "review_trade",
    ] {
        assert!(names.contains(&name), "missing prompt {name}: {names:?}");
    }

    let capabilities = tool_call(&state, &token, "capabilities", json!({})).await;
    let capabilities = tool_data(&capabilities);
    assert_eq!(capabilities["scopes"], json!(["read", "journal"]));
    assert!(capabilities["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .any(|name| name == "script_test"));
    assert!(
        !capabilities["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|name| name == "order_execute"),
        "a read/journal token cannot execute orders: {capabilities}"
    );
    assert!(
        capabilities["limits"]["resetsAt"]
            .as_i64()
            .expect("resetsAt")
            > 0
    );

    let resource = mcp_call(
        &state,
        &token,
        rpc(
            11,
            "resources/read",
            json!({ "uri": "ocd://docs/indicator-sdk" }),
        ),
    )
    .await;
    let playbook = resource["result"]["contents"][0]["text"]
        .as_str()
        .expect("playbook text");
    assert!(playbook.contains("Common errors"), "{playbook:.200}");
    let examples: Vec<&str> = playbook
        .split("```js")
        .skip(1)
        .filter_map(|block| block.split("```").next())
        .map(str::trim)
        .filter(|source| source.starts_with("indicator({"))
        .collect();
    assert!(
        examples.len() >= 5,
        "expected five worked examples, found {}",
        examples.len()
    );
    for (index, source) in examples.iter().enumerate() {
        let tested = tool_call(
            &state,
            &token,
            "script_test",
            json!({
                "source": source,
                "symbol": "EURUSD",
                "interval": "1m",
                "from": cands[0].time,
                "to": cands.last().unwrap().time + 60
            }),
        )
        .await;
        let report = tool_data(&tested);
        assert_eq!(report["ok"], true, "example {index} failed: {report}");
        assert_eq!(
            report["bars"],
            cands.len() as i64,
            "example {index}: {report}"
        );
    }
}

#[tokio::test]
async fn near_name_deletes_are_refused_with_the_current_difference() {
    let cands = bars();
    let (state, _) = support::seeded_candles(cands).await;
    let (session, token, _id) = mint_token(&state, "owner", "secret").await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");

    let created = tool_data(
        &tool_call(
            &state,
            &token,
            "script_save_draft",
            json!({ "name": "Agent EMA", "kind": "indicator", "source": SOURCE_V1 }),
        )
        .await,
    );
    let script_id = created["id"].as_str().expect("script id");

    // A near script name names the difference; the exact name still hits the
    // 73.6 token-delete prohibition, it never deletes.
    let near = tool_call(
        &state,
        &token,
        "script_delete",
        json!({ "id": script_id, "name": "Agent EM" }),
    )
    .await;
    let near_error: Value = serde_json::from_str(&tool_error(&near)).expect("name mismatch json");
    assert_eq!(
        near_error["error"]["code"],
        json!("name_mismatch"),
        "{near_error}"
    );
    let message = near_error["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("Agent EMA") && message.contains("difference"),
        "{message}"
    );
    let exact = tool_call(
        &state,
        &token,
        "script_delete",
        json!({ "id": script_id, "name": "Agent EMA" }),
    )
    .await;
    assert_eq!(exact["result"]["isError"], true, "{exact}");
    assert!(
        tool_error(&exact).contains("agent_cannot_delete"),
        "{exact}"
    );

    // Watchlist: the exact visible name deletes the list, a near name refuses
    // and names the difference.
    sqlx::query(
        "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted) \
         VALUES (?, 'watchlist_favorites', '[\"EURUSD\"]', 1, 1, 0)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("watchlist kv");
    let watch_near = tool_call(
        &state,
        &token,
        "watchlist_delete",
        json!({ "name": "Watchlis" }),
    )
    .await;
    let watch_error: Value =
        serde_json::from_str(&tool_error(&watch_near)).expect("watch name json");
    assert_eq!(
        watch_error["error"]["code"],
        json!("name_mismatch"),
        "{watch_error}"
    );
    let watch_deleted = tool_data(
        &tool_call(
            &state,
            &token,
            "watchlist_delete",
            json!({ "name": "Watchlist" }),
        )
        .await,
    );
    assert_eq!(watch_deleted["deleted"], true, "{watch_deleted}");
    let watch_changed: i64 = sqlx::query_scalar(
        "SELECT deleted FROM kv WHERE user_id = ? AND key = 'watchlist_favorites'",
    )
    .bind(owner_id)
    .fetch_one(&state.pool)
    .await
    .expect("watchlist row");
    assert_eq!(watch_changed, 1);

    // Alert group: its current name is the symbol on screen; a near symbol is
    // refused and the exact one removes the armed group.
    let alerts = tool_data(
        &tool_call(
            &state,
            &token,
            "alerts_create",
            json!({ "symbol": "EURUSD", "price": 1.1, "message": "up" }),
        )
        .await,
    );
    assert!(alerts["alertId"].is_string(), "{alerts}");
    let group_near = tool_call(
        &state,
        &token,
        "alert_group_delete",
        json!({ "symbol": "EURUSD", "name": "EURUS" }),
    )
    .await;
    let group_error: Value =
        serde_json::from_str(&tool_error(&group_near)).expect("group name json");
    assert_eq!(
        group_error["error"]["code"],
        json!("name_mismatch"),
        "{group_error}"
    );
    let group_deleted = tool_data(
        &tool_call(
            &state,
            &token,
            "alert_group_delete",
            json!({ "symbol": "EURUSD", "name": "EURUSD" }),
        )
        .await,
    );
    assert_eq!(group_deleted["deleted"], 1, "{group_deleted}");
    let listed = tool_data(&tool_call(&state, &token, "alerts_list", json!({})).await);
    assert_eq!(
        listed["alerts"].as_array().map(Vec::len),
        Some(0),
        "{listed}"
    );

    // The owner session still sees the script (token never deleted it).
    let response = call(
        &state,
        support::session_request(
            Method::GET,
            &format!("/api/scripts/{script_id}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}
