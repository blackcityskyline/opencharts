//! 51.10 — `ocd-cli run`, `batch` and `mcp` against the real box.
//!
//! One test function: the binary inherits one process environment and the
//! server fixture has one in-memory database. The box runs in-process on a
//! bound socket; the CLI is the compiled binary, so argument parsing and the
//! transport are both real.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
    process::{Command, Stdio},
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ocd-cli"))
}

fn request(method: &str, uri: &str, body: Option<Value>, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn body_bytes(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1 << 22).await.expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Login, set the PIN and mint one token; both are what a real owner does
/// before a CLI can talk to the box.
async fn token(state: &AppState) -> String {
    let response = app(state.clone())
        .oneshot(request(
            "POST",
            "/api/login",
            Some(json!({ "password": "secret" })),
            None,
        ))
        .await
        .expect("login");
    assert_eq!(response.status(), StatusCode::OK);
    let session = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned();

    let response = app(state.clone())
        .oneshot(request(
            "POST",
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&session),
        ))
        .await
        .expect("pin");
    assert_eq!(response.status(), StatusCode::OK);

    let response = app(state.clone())
        .oneshot(request(
            "POST",
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&session),
        ))
        .await
        .expect("unlock");
    assert_eq!(response.status(), StatusCode::OK);
    let trading = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned();

    let response = app(state.clone())
        .oneshot(request(
            "POST",
            "/api/api-tokens",
            Some(json!({ "label": "cli", "scopes": ["read", "journal"] })),
            Some(&format!("{session}; {trading}")),
        ))
        .await
        .expect("token");
    let payload = body_bytes(response).await;
    payload["token"]
        .as_str()
        .unwrap_or_else(|| panic!("mint failed: {payload}"))
        .to_owned()
}

fn connect(url: &str, token: &str) -> Command {
    let mut command = bin();
    command.env("OCD_CLI_URL", url).env("OCD_CLI_TOKEN", token);
    command
}

fn output(command: &mut Command) -> (bool, String, String) {
    let output = command.output().expect("run ocd-cli");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// `tools/call` straight over HTTP, the reply the CLI must print.
async fn api_call(url: &str, token: &str, name: &str) -> Value {
    let response = reqwest::Client::new()
        .post(format!("{url}/mcp"))
        .bearer_auth(token)
        .json(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": {} }
        }))
        .send()
        .await
        .expect("mcp");
    assert_eq!(response.status().as_u16(), 200);
    let reply: Value = response.json().await.expect("reply");
    serde_json::from_str(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text: {reply}")),
    )
    .expect("tool json")
}

#[tokio::test(flavor = "multi_thread")]
async fn run_batch_and_stdio_mcp_are_thin_clients_of_the_box() {
    let root = std::path::Path::new("/tmp/opencode/ocd-cli");
    let _ = std::fs::create_dir_all(root);

    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let token = token(&state).await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}");
    let serving = state.clone();
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app(serving).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    // `run`: one command, the command's own JSON on stdout, nothing else.
    let (ok, stdout, stderr) =
        output(connect(&url, &token).args(["run", "--cmd", "stats_describe"]));
    assert!(ok, "run failed: {stderr}");
    let printed: Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(printed, api_call(&url, &token, "stats_describe").await);

    // `batch`: stops at the first failure and says which entry it was.
    let target = root.join("batch.json");
    std::fs::write(
        &target,
        json!([
            { "cmd": "stats_describe", "params": {} },
            { "cmd": "nope", "params": {} },
            { "cmd": "stats_describe", "params": {} }
        ])
        .to_string(),
    )
    .expect("batch file");
    let (ok, stdout, stderr) = output(connect(&url, &token).arg("batch").arg(&target));
    assert!(!ok, "a batch with a bad command must fail");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stderr.contains("2"), "index missing from {stderr}");
    assert!(stderr.contains("nope"), "command missing from {stderr}");

    // `mcp`: a stdio MCP server that forwards to the box unchanged.
    let mut child = connect(&url, &token)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let ask = |stdin: &mut std::process::ChildStdin,
               stdout: &mut BufReader<std::process::ChildStdout>,
               payload: Value|
     -> Value {
        writeln!(stdin, "{payload}").expect("write");
        stdin.flush().expect("flush");
        let mut line = String::new();
        stdout.read_line(&mut line).expect("read");
        assert!(!line.is_empty(), "the proxy closed before replying");
        serde_json::from_str(&line).expect("reply json")
    };

    let initialized = ask(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": { "name": "cli", "version": "0" } }
        }),
    );
    assert!(
        initialized["result"]["protocolVersion"].as_str().is_some(),
        "{initialized}"
    );

    let listed = ask(
        &mut stdin,
        &mut stdout,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    );
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools: {listed}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let document = app(state.clone())
        .oneshot(request("GET", "/api/openapi.json", None, None))
        .await
        .expect("openapi");
    let document = body_bytes(document).await;
    // `tools/list` is the registry filtered by the token's scopes: this token
    // has `read` and `journal`, so `ui` and `trade` rows stay hidden.
    let expected: Vec<&str> = document["x-ocd-tools"]
        .as_array()
        .expect("x-ocd-tools")
        .iter()
        .filter(|tool| matches!(tool["scope"].as_str(), Some("read" | "journal")))
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(names, expected, "the proxy must list the registry");

    let called = ask(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "stats_describe", "arguments": {} }
        }),
    );
    assert_eq!(called["id"], 3);
    assert_eq!(
        serde_json::from_str::<Value>(
            called["result"]["content"][0]["text"]
                .as_str()
                .expect("text")
        )
        .expect("json"),
        api_call(&url, &token, "stats_describe").await
    );

    drop(stdin);
    let status = child.wait().expect("wait");
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut stderr)
        .expect("read stderr");
    assert!(status.success(), "mcp exited with {status}: {stderr}");
}
