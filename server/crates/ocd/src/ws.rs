//! `/ws`: one socket per tab, JSON messages server → client (docs/BACKEND.md).
//!
//! The session cookie is checked before the upgrade. Each socket receives kv
//! changes and the upstream state, and the ticks for the symbols it asked for
//! with `{"t":"interest","symbols":[...]}`. Interest is reference-counted, so
//! two tabs on the same symbol keep it subscribed when either closes.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::{
    auth,
    pricing::{Interest, LinkState},
    source::SourceId,
    AppState, ServerEvent,
};

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let Some(token) = auth::cookie_token(&headers) else {
        // A browser never opens the socket without the gate's cookie; a plain
        // rejection keeps non-browser clients honest.
        return auth::ApiError::unauthorized().into_response();
    };
    if auth::session_valid(&state, &token).await.is_err() {
        // The cookie is still sent after it expires. A 401 here would surface
        // in the browser as an opaque 1006 and it would reconnect forever, so
        // accept the upgrade and close with 4401 (24.5).
        return ws.on_upgrade(close_expired);
    }
    // Subscribe before the 101 goes out, so no write between handshake and the
    // first poll is missed (the channel buffers while the callback starts).
    let events = state.subscribe();
    let interest = state.interest();
    let states = state.states();
    let idle = state.ws_idle;
    ws.on_upgrade(move |socket| run(socket, events, interest, states, idle))
}

/// The session is gone: tell the browser with an application close code so the
/// gate can show the login form instead of retrying the handshake (24.5).
async fn close_expired(mut socket: WebSocket) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: 4401,
            reason: "session expired".into(),
        })))
        .await;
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
    initial_states: Vec<(SourceId, LinkState)>,
    idle: Duration,
) {
    let mut watched: HashSet<String> = HashSet::new();
    if !send_state(&mut socket, &initial_states).await {
        return;
    }

    // Ping on the usual 20 s cadence, but never later than `idle`: the tick
    // that decides a socket is dead has to fire before the deadline.
    let period = Duration::from_secs(20)
        .min(idle / 3)
        .max(Duration::from_millis(1));
    let mut ticker = tokio::time::interval(period);
    ticker.tick().await; // the first tick is immediate
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                if incoming.is_some() {
                    last_seen = Instant::now();
                }
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Some(error) = set_interest(&interest, &mut watched, &text) {
                            if !send(&mut socket, error).await {
                                break;
                            }
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            event = events.recv() => match outgoing(event, &watched) {
                Outgoing::Close => break,
                Outgoing::Skip => {}
                Outgoing::Send(message) => {
                    if !send(&mut socket, message).await {
                        break;
                    }
                }
            },
            _ = ticker.tick() => {
                // Browsers answer a ping with a pong on their own; a client
                // that does not is gone, and its interest must not leak.
                if last_seen.elapsed() >= idle {
                    break;
                }
                if last_ping.elapsed() >= Duration::from_secs(20) {
                    last_ping = Instant::now();
                    if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            },
        }
    }

    if !watched.is_empty() {
        interest.remove(&watched.into_iter().collect::<Vec<_>>());
    }
}

/// What one broadcast event means for the socket.
#[derive(Debug)]
enum Outgoing {
    Send(serde_json::Value),
    /// A tick for a symbol this tab did not ask for.
    Skip,
    /// Close: the socket fell too far behind (`Lagged`) or the channel ended.
    /// The browser reconnects and resyncs instead of silently missing kv.
    Close,
}

fn outgoing(event: Result<ServerEvent, RecvError>, watched: &HashSet<String>) -> Outgoing {
    match event {
        Ok(ServerEvent::Kv { key, rev }) => {
            Outgoing::Send(serde_json::json!({ "t": "kv", "key": key, "rev": rev }))
        }
        Ok(ServerEvent::Tick {
            instrument,
            bid,
            ask,
            ts,
        }) => {
            if !watched.contains(&instrument) {
                return Outgoing::Skip;
            }
            Outgoing::Send(serde_json::json!({
                "t": "tick",
                "symbol": instrument,
                "bid": bid,
                "ask": ask,
                "ts": ts,
            }))
        }
        Ok(ServerEvent::State { sources }) => Outgoing::Send(state_message(&sources)),
        Ok(ServerEvent::Alert {
            id,
            symbol,
            kind,
            price,
            ts,
            message,
        }) => Outgoing::Send(serde_json::json!({
            "t": "alert",
            "id": id,
            "symbol": symbol,
            "kind": kind,
            "price": price,
            "ts": ts,
            "message": message,
        })),
        Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => Outgoing::Close,
    }
}

/// More symbols than this in one `interest` is a bug in the caller: every
/// venue streams them all, and one tab must not decide the server's load (26.4).
const MAX_INTEREST: usize = 100;

/// Replace this tab's set; only the difference moves the reference counts.
/// Returns the error to send back when the request is refused as a whole.
fn set_interest(
    interest: &Interest,
    watched: &mut HashSet<String>,
    text: &str,
) -> Option<serde_json::Value> {
    let Ok(message) = serde_json::from_str::<ClientMessage>(text) else {
        return None;
    };
    if message.t != "interest" {
        return None;
    }
    if message.symbols.len() > MAX_INTEREST {
        // Untouched: a refused request must not half-subscribe the tab.
        return Some(serde_json::json!({
            "t": "error",
            "code": "interest_too_large",
            "message": format!(
                "at most {MAX_INTEREST} symbols per socket, got {}",
                message.symbols.len()
            ),
        }));
    }
    let next: HashSet<String> = message
        .symbols
        .iter()
        .filter_map(|symbol| {
            let id = interest.id_of(symbol);
            if id.is_none() {
                // Unknown, or a listing the venue has suspended: same answer
                // as a symbol that does not exist, and it is not streamed.
                tracing::warn!(%symbol, "interest ignored: symbol is not tradable");
            }
            id
        })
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
    None
}

async fn send(socket: &mut WebSocket, message: serde_json::Value) -> bool {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .is_ok()
}

/// `oanda` stays for the client that only knows one venue; `sources` is keyed
/// `venue:market` and covers both venues once crypto is on (25.9).
fn state_message(states: &[(SourceId, LinkState)]) -> serde_json::Value {
    let mut sources = serde_json::Map::new();
    for (id, state) in states {
        sources.insert(
            format!("{}:{}", id.venue(), id.market()),
            state.as_str().into(),
        );
    }
    let oanda = states
        .iter()
        .find(|(id, _)| *id == SourceId::Oanda)
        .map_or(LinkState::Down, |(_, state)| *state);
    serde_json::json!({
        "t": "state",
        "oanda": oanda.as_str(),
        "sources": sources,
    })
}

async fn send_state(socket: &mut WebSocket, states: &[(SourceId, LinkState)]) -> bool {
    send(socket, state_message(states)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oanda;

    #[tokio::test]
    async fn a_lagged_receiver_closes_instead_of_skipping() {
        let (sender, mut receiver) = tokio::sync::broadcast::channel(1);
        sender
            .send(ServerEvent::Kv {
                key: "one".to_owned(),
                rev: 1,
            })
            .expect("first");
        sender
            .send(ServerEvent::Kv {
                key: "two".to_owned(),
                rev: 2,
            })
            .expect("second");

        let event = receiver.recv().await;
        assert!(matches!(event, Err(RecvError::Lagged(_))));
        assert!(matches!(outgoing(event, &HashSet::new()), Outgoing::Close));
    }

    fn instrument(name: &str, display_name: &str) -> oanda::Instrument {
        oanda::Instrument {
            name: name.to_owned(),
            kind: "CFD".to_owned(),
            display_name: display_name.to_owned(),
            display_precision: 1,
            margin_rate: 0.05,
        }
    }

    #[test]
    fn a_tab_symbol_is_resolved_through_the_instrument_list() {
        let interest = Interest::default();
        interest.set_instruments(&[
            instrument("DE30_EUR", "Germany 40"),
            instrument("WTICO_USD", "West Texas Oil"),
        ]);
        let mut watched = HashSet::new();

        assert_eq!(
            set_interest(
                &interest,
                &mut watched,
                r#"{"t":"interest","symbols":["DE30EUR","WTICOUSD"]}"#,
            ),
            None
        );

        // Sockets hold terminal ids; the venue spelling is REST/stream only.
        assert!(watched.contains("DE30EUR"), "DE30EUR resolves");
        assert!(watched.contains("WTICOUSD"), "WTICOUSD resolves");
        assert_eq!(interest.all(), ["DE30_EUR", "WTICO_USD"]);
    }

    #[test]
    fn only_watched_ticks_are_sent() {
        let watched: HashSet<String> = ["EUR_USD".to_owned()].into();
        let tick = |instrument: &str| {
            Ok(ServerEvent::Tick {
                instrument: instrument.to_owned(),
                bid: 1.0,
                ask: 1.1,
                ts: 1,
            })
        };

        assert!(matches!(
            outgoing(tick("EUR_USD"), &watched),
            Outgoing::Send(_)
        ));
        assert!(matches!(
            outgoing(tick("XAU_USD"), &watched),
            Outgoing::Skip
        ));
    }
}
