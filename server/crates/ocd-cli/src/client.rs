//! The thin client of 51.10: `run`, `batch` and the stdio MCP proxy all speak
//! one JSON-RPC `POST /mcp` to the box and hold no logic of their own. The
//! capability registry lives on the server; this file only moves bytes.

use std::{
    future::Future,
    io::{BufRead, Write},
};

use serde_json::{json, Value};

pub struct Client {
    http: reqwest::Client,
    url: String,
    token: String,
}

impl Client {
    pub fn new(url: &str, token: &str) -> Self {
        let mut url = url.trim_end_matches('/').to_owned();
        if !url.ends_with("/mcp") {
            url.push_str("/mcp");
        }
        Self {
            http: reqwest::Client::new(),
            url,
            token: token.to_owned(),
        }
    }

    /// One JSON-RPC request. `None` is the box's 202 for a notification.
    async fn rpc(&self, payload: &Value) -> Result<Option<Value>, String> {
        let response = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(payload)
            .send()
            .await
            .map_err(|error| format!("cannot reach {}: {error}", self.url))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| format!("cannot read {}: {error}", self.url))?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        let value: Value =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", self.url))?;
        if !status.is_success() {
            return Err(format!("{}: {value}", status.as_u16()));
        }
        Ok(Some(value))
    }

    /// One registry command: its own JSON, not the envelope around it.
    pub async fn call(&self, name: &str, arguments: Value) -> Result<Value, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        let reply = self
            .rpc(&payload)
            .await?
            .ok_or_else(|| format!("{name}: the box sent no reply"))?;
        if let Some(error) = reply.get("error") {
            let message = error["message"].as_str().unwrap_or_default();
            return Err(format!("{name}: {message}"));
        }
        let result = reply
            .get("result")
            .ok_or_else(|| format!("{name}: {reply}"))?;
        let text = result["content"]
            .as_array()
            .and_then(|items| items.iter().find_map(|item| item["text"].as_str()));
        match text {
            Some(text) if result["isError"] != json!(true) => {
                serde_json::from_str(text).map_err(|error| format!("{name}: {error}: {text}"))
            }
            // An image tool or a failed tool: hand back what there is.
            _ => Ok(result.clone()),
        }
    }

    /// A stdio MCP server: one JSON-RPC message per line, the box's reply back
    /// on one line. Malformed input and transport errors become JSON-RPC
    /// errors so the client sees them, not a dead pipe.
    pub fn serve_stdio<R: BufRead, W: Write>(&self, input: R, mut output: W) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        for line in input.lines() {
            let line = line.map_err(|error| error.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            let payload: Value = match serde_json::from_str(&line) {
                Ok(payload) => payload,
                Err(error) => {
                    reply(
                        &mut output,
                        &json!({ "id": Value::Null, "error": { "code": -32700, "message": error.to_string() } }),
                    )?;
                    continue;
                }
            };
            match runtime.block_on(self.rpc(&payload)) {
                Ok(Some(answer)) => reply(&mut output, &answer)?,
                Ok(None) => {}
                Err(message) => {
                    let id = payload.get("id").cloned().unwrap_or(Value::Null);
                    reply(
                        &mut output,
                        &json!({ "id": id, "error": { "code": -32603, "message": message } }),
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn reply<W: Write>(output: &mut W, value: &Value) -> Result<(), String> {
    writeln!(output, "{value}").map_err(|error| error.to_string())?;
    output.flush().map_err(|error| error.to_string())
}

pub fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(future)
}
