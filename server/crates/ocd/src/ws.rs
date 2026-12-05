//! `/ws`: one socket per tab, JSON messages server → client (docs/BACKEND.md).
//!
//! The session cookie is checked before the upgrade; after that the socket is
//! fed from the kv broadcast channel (18.2) and later the price/alert events.
//! The client sends `interest`, which this step accepts and ignores.

use std::time::Duration;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::HeaderMap,
    response::Response,
};
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::{auth, kv, AppState};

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
    Ok(ws.on_upgrade(move |socket| run(socket, events)))
}

async fn run(mut socket: WebSocket, mut events: Receiver<kv::Event>) {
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
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            },
            event = events.recv() => match event {
                Ok(event) => {
                    let message = serde_json::json!({
                        "t": "kv",
                        "key": event.key,
                        "rev": event.rev,
                    });
                    if socket.send(Message::Text(message.to_string().into())).await.is_err() {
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
}
