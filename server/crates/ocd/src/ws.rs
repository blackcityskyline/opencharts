//! `/ws`: one socket per tab, JSON messages server → client (docs/BACKEND.md).
//!
//! The session cookie is checked before the upgrade. Each socket receives kv
//! changes and the upstream state, and the ticks for the symbols it asked for
//! with `{"t":"interest","symbols":[...]}`. Interest is reference-counted, so
//! two tabs on the same symbol keep it subscribed when either closes.

use std::{collections::HashSet, time::Duration};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::HeaderMap,
    response::Response,
};
use serde::Deserialize;
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::{
    auth, oanda,
    pricing::{Interest, LinkState},
    AppState, ServerEvent,
};

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, auth::ApiError> {
    let token = auth::cookie_token(&headers).ok_or_else(auth::ApiError::unauthorized)?;
    auth::session_valid(&state, &token).await?;
    // Subscribe before the 101 goes out, so no write between handshake and the
    // first poll is missed (the channel buffers while the callback starts).
    let events = state.subscribe();
    let interest = state.interest();
    let oanda_state = state.oanda_state();
    Ok(ws.on_upgrade(move |socket| run(socket, events, interest, oanda_state)))
}

#[derive(Deserialize)]
struct ClientMessage {
    t: String,
    #[serde(default)]
    symbols: Vec<String>,
}

async fn run(
    mut socket: WebSocket,
    mut events: Receiver<ServerEvent>,
    interest: Interest,
    initial_state: LinkState,
) {
    let mut watched: HashSet<String> = HashSet::new();
    if !send_state(&mut socket, initial_state).await {
        return;
    }

    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    heartbeat.tick().await; // the first tick is immediate
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(Message::Ping(payload))) => {
                    if socket.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    set_interest(&interest, &mut watched, &text);
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            },
            event = events.recv() => match event {
                Ok(ServerEvent::Kv { key, rev }) => {
                    let message = serde_json::json!({ "t": "kv", "key": key, "rev": rev });
                    if !send(&mut socket, message).await {
                        break;
                    }
                }
                Ok(ServerEvent::Tick { instrument, bid, ask, ts }) => {
                    if !watched.contains(&instrument) {
                        continue;
                    }
                    let message = serde_json::json!({
                        "t": "tick",
                        "symbol": oanda::from_instrument(&instrument),
                        "bid": bid,
                        "ask": ask,
                        "ts": ts,
                    });
                    if !send(&mut socket, message).await {
                        break;
                    }
                }
                Ok(ServerEvent::State { oanda: state }) => {
                    if !send_state(&mut socket, state).await {
                        break;
                    }
                }
                Ok(ServerEvent::Alert {
                    id,
                    symbol,
                    kind,
                    price,
                    ts,
                    message,
                }) => {
                    let message = serde_json::json!({
                        "t": "alert",
                        "id": id,
                        "symbol": symbol,
                        "kind": kind,
                        "price": price,
                        "ts": ts,
                        "message": message,
                    });
                    if !send(&mut socket, message).await {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            _ = heartbeat.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            },
        }
    }

    if !watched.is_empty() {
        interest.remove(&watched.into_iter().collect::<Vec<_>>());
    }
}

/// Replace this tab's set; only the difference moves the reference counts.
fn set_interest(interest: &Interest, watched: &mut HashSet<String>, text: &str) {
    let Ok(message) = serde_json::from_str::<ClientMessage>(text) else {
        return;
    };
    if message.t != "interest" {
        return;
    }
    let next: HashSet<String> = message
        .symbols
        .iter()
        .map(|symbol| oanda::to_instrument(symbol))
        .collect();
    let added: Vec<String> = next.difference(watched).cloned().collect();
    let removed: Vec<String> = watched.difference(&next).cloned().collect();
    if !added.is_empty() {
        interest.add(&added);
    }
    if !removed.is_empty() {
        interest.remove(&removed);
    }
    *watched = next;
}

async fn send(socket: &mut WebSocket, message: serde_json::Value) -> bool {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .is_ok()
}

async fn send_state(socket: &mut WebSocket, state: LinkState) -> bool {
    send(
        socket,
        serde_json::json!({ "t": "state", "oanda": state.as_str() }),
    )
    .await
}
