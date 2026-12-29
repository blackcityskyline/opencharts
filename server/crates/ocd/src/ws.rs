//! `/ws`: one socket per tab, JSON messages server → client (docs/BACKEND.md).
//!
//! The session cookie is checked before the upgrade. Each socket receives kv
//! changes and the upstream state, and the ticks for the symbols it asked for
//! with `{"t":"interest","symbols":[...]}`. Interest is reference-counted, so
//! two tabs on the same symbol keep it subscribed when either closes.

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::HeaderMap,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use tokio::sync::{
    broadcast::{error::RecvError, Receiver},
    mpsc, watch,
};

use crate::{
    auth,
    captures::{CaptureHub, CaptureService},
    pricing::{Interest, LinkState, Tick},
    source::SourceId,
    AppState, ServerEvent, TickBus,
};

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    // A page from another origin may not open a socket to us (29.2).
    if auth::cross_origin(&headers) {
        return auth::ApiError::new(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "cross-origin request",
        )
        .into_response();
    }
    let ip = auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
    let open = state.is_open(ip);
    let cookie = auth::cookie_token(&headers);
    // 73.17: a valid password session is the stronger credential and wins
    // even on an open network; the socket then belongs to that user.
    let session_user = match cookie.as_deref() {
        Some(token) => match auth::session_valid(&state, token).await {
            Ok(user_id) => Some(user_id),
            Err(error) if open && error.parts().2 == StatusCode::UNAUTHORIZED => None,
            Err(_) => {
                // The cookie is still sent after it expires. A 401 here would surface
                // in the browser as an opaque 1006 and it would reconnect forever, so
                // accept the upgrade and close with 4401 (24.5).
                return ws.on_upgrade(close_expired);
            }
        },
        None => None,
    };
    let mut socket_user: Option<i64>;
    if let Some(user_id) = session_user {
        socket_user = user_id;
        if socket_user.is_none() {
            // A legacy session predating user binding: the owner (69.2).
            socket_user = auth::resolve_owner(&state).await.ok().flatten();
        }
    } else if open {
        // 69.3: an open-network client with no valid cookie is the owner (29.3).
        socket_user = auth::resolve_owner(&state).await.ok().flatten();
    } else if cookie.is_some() {
        return ws.on_upgrade(close_expired);
    } else {
        // A browser never opens the socket without the gate's cookie; a plain
        // rejection keeps non-browser clients honest.
        return auth::ApiError::unauthorized().into_response();
    }
    // Subscribe before the 101 goes out, so no write between handshake and the
    // first poll is missed (the channel buffers while the callback starts).
    let events = state.subscribe();
    let ticks = state.ticks().clone();
    let interest = state.interest();
    let states = state.states();
    let idle = state.ws_idle;
    let hub = state.captures();
    let service = state.capture_service();
    let (client, capture_rx, last_active) = hub.register(socket_user);
    // 51.9: the same socket carries the requests `ui_*` relays to this tab.
    let ui_hub = state.ui();
    let (ui_client, ui_rx, ui_active) = ui_hub.register(socket_user);
    ws.on_upgrade(move |socket| {
        run(
            socket,
            events,
            ticks,
            interest,
            states,
            idle,
            Sockets {
                user_id: socket_user,
                captures: capture_rx,
                last_active,
                hub,
                client,
                service,
                ui: ui_rx,
                ui_active,
                ui_hub,
                ui_client,
            },
        )
    })
}

/// What the capture queue and its registry need while the socket lives.
struct Sockets {
    /// 69.3: the socket's user; kv/trade/alert events of anyone else are skipped.
    user_id: Option<i64>,
    captures: mpsc::Receiver<String>,
    last_active: Arc<AtomicI64>,
    hub: Arc<CaptureHub>,
    client: u64,
    service: CaptureService,
    /// The UI requests and answers for this tab (51.9).
    ui: mpsc::Receiver<String>,
    ui_active: Arc<AtomicI64>,
    ui_hub: Arc<crate::ui_bridge::UiHub>,
    ui_client: u64,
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

/// One watched symbol's latest-value receiver. `dirty` covers the moment a
/// tab subscribes: the price it will send at the next flush is not a change.
struct Followed {
    rx: watch::Receiver<Option<Tick>>,
    dirty: bool,
}

async fn run(
    mut socket: WebSocket,
    mut events: Receiver<ServerEvent>,
    ticks: TickBus,
    interest: Interest,
    initial_states: Vec<(SourceId, LinkState)>,
    idle: Duration,
    mut sockets: Sockets,
) {
    // A tab that just connected takes whatever waited for one (42.9).
    let _ = sockets.service.serve_pending().await;
    let mut watched: HashSet<String> = HashSet::new();
    let mut followed: HashMap<String, Followed> = HashMap::new();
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
                         // Ticks are conflated: each flush sends the newest value per symbol, at
                         // most ten times a second, and never queues an old one (28.1).
    let mut flush = tokio::time::interval(Duration::from_millis(100));
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    flush.tick().await;
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    'run: loop {
        tokio::select! {
            incoming = socket.recv() => {
                if incoming.is_some() {
                    last_seen = Instant::now();
                    let now = crate::now_seconds();
                    sockets.last_active.store(now, Ordering::Relaxed);
                    sockets.ui_active.store(now, Ordering::Relaxed);
                }
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        // 51.9: the tab's answer to a `ui_*` request. It is not
                        // interest, so it never falls through to the symbol set.
                        if let Some((id, reply)) = ui_result(&text) {
                            sockets.ui_hub.resolve(sockets.ui_client, id, reply).await;
                            continue;
                        }
                        match set_interest(&interest, &mut watched, &text) {
                            Some(error) => {
                                if !send(&mut socket, error).await {
                                    break;
                                }
                            }
                            None => follow(&ticks, &watched, &mut followed),
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            event = events.recv() => match outgoing(event, sockets.user_id) {
                Outgoing::Resync => {
                    // The tab missed an ordered event (kv): a bare close would
                    // read as 1006, so name the reason and let it refetch.
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: 4000,
                            reason: "resync".into(),
                        })))
                        .await;
                    break;
                }
                Outgoing::Skip => {}
                Outgoing::Send(message) => {
                    if !send(&mut socket, message).await {
                        break;
                    }
                }
            },
            // `None` means the registry dropped this socket's sender (it gave
            // up on a full queue). Ending beats re-polling a ready `None` arm
            // forever (70.3 batch D).
            requested = sockets.ui.recv() => {
                let Some(message) = requested else { break };
                if socket.send(Message::Text(message.into())).await.is_err() {
                    break;
                }
            }
            captured = sockets.captures.recv() => {
                let Some(message) = captured else { break };
                if socket.send(Message::Text(message.into())).await.is_err() {
                    break;
                }
            }
            _ = flush.tick() => {
                for followed in followed.values_mut() {
                    let changed = followed.rx.has_changed().unwrap_or(false);
                    if !changed && !followed.dirty {
                        continue;
                    }
                    followed.dirty = false;
                    // Clone out of the watch borrow before any socket write:
                    // holding it across the await would block the publisher.
                    let tick = { followed.rx.borrow_and_update().clone() };
                    if let Some(tick) = tick {
                        if !send(&mut socket, tick_message(&tick)).await {
                            break 'run;
                        }
                    }
                }
            }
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
    sockets.hub.unregister(sockets.client);
    sockets.ui_hub.unregister(sockets.ui_client);
}

/// `{"t":"ui_result","id":<u64>,…}`; the reply body is handed to the waiter.
fn ui_result(text: &str) -> Option<(u64, serde_json::Value)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value["t"].as_str() != Some("ui_result") {
        return None;
    }
    Some((value["id"].as_u64()?, value))
}

/// Keep exactly one receiver per watched symbol, created on first interest so
/// the tab gets the last known price at its first flush.
fn follow(ticks: &TickBus, watched: &HashSet<String>, followed: &mut HashMap<String, Followed>) {
    followed.retain(|symbol, _| watched.contains(symbol));
    for symbol in watched {
        followed.entry(symbol.clone()).or_insert_with(|| Followed {
            rx: ticks.watch(symbol),
            dirty: true,
        });
    }
}

fn tick_message(tick: &Tick) -> serde_json::Value {
    serde_json::json!({
        "t": "tick",
        "symbol": tick.instrument,
        "bid": tick.bid,
        "ask": tick.ask,
        "ts": tick.ts,
    })
}

/// What one ordered event means for the socket.
#[derive(Debug)]
enum Outgoing {
    Send(serde_json::Value),
    /// An event this socket must not see: another user's, or a tick that only
    /// the followed-symbol flush carries.
    Skip,
    /// The socket fell behind the ordered channel. The browser reconnects and
    /// resyncs instead of silently missing kv.
    Resync,
}

fn outgoing(event: Result<ServerEvent, RecvError>, user_id: Option<i64>) -> Outgoing {
    match event {
        Ok(ServerEvent::Kv {
            key,
            rev,
            user_id: owner,
        }) => {
            if user_id == Some(owner) {
                Outgoing::Send(serde_json::json!({ "t": "kv", "key": key, "rev": rev }))
            } else {
                Outgoing::Skip
            }
        }
        // Ticks are on the tick bus; this variant never reaches the channel.
        Ok(ServerEvent::Tick { .. }) => Outgoing::Skip,
        Ok(ServerEvent::State { sources }) => Outgoing::Send(state_message(&sources)),
        // 69.8: the device fetches the document itself; the event only says
        // which namespace and rev. Another user's sockets never hear it.
        Ok(ServerEvent::Settings {
            ns,
            rev,
            user_id: owner,
        }) => {
            if user_id == Some(owner) {
                Outgoing::Send(serde_json::json!({ "t": "settings.changed", "ns": ns, "rev": rev }))
            } else {
                Outgoing::Skip
            }
        }
        Ok(ServerEvent::Trade {
            account,
            event,
            user_id: owner,
        }) => {
            if user_id == Some(owner) {
                Outgoing::Send(serde_json::json!({
                    "t": "trade",
                    "account": account,
                    "event": event,
                }))
            } else {
                Outgoing::Skip
            }
        }
        Ok(ServerEvent::Alert {
            id,
            symbol,
            kind,
            price,
            ts,
            message,
            script_id,
            script_version,
            bar_time,
            user_id: owner,
        }) => {
            if user_id != Some(owner) {
                return Outgoing::Skip;
            }
            let mut payload = serde_json::json!({
                "t": "alert",
                "id": id,
                "symbol": symbol,
                "kind": kind,
                "price": price,
                "ts": ts,
                "message": message,
            });
            if let Some(script_id) = script_id {
                payload["scriptId"] = serde_json::json!(script_id);
            }
            if let Some(script_version) = script_version {
                payload["scriptVersion"] = serde_json::json!(script_version);
            }
            if let Some(bar_time) = bar_time {
                payload["barTime"] = serde_json::json!(bar_time);
            }
            Outgoing::Send(payload)
        }
        Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => Outgoing::Resync,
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
    async fn a_lagged_control_receiver_resyncs() {
        let (sender, mut receiver) = tokio::sync::broadcast::channel(1);
        sender
            .send(ServerEvent::Kv {
                key: "one".to_owned(),
                rev: 1,
                user_id: 1,
            })
            .expect("first");
        sender
            .send(ServerEvent::Kv {
                key: "two".to_owned(),
                rev: 2,
                user_id: 1,
            })
            .expect("second");

        let event = receiver.recv().await;
        assert!(matches!(event, Err(RecvError::Lagged(_))));
        assert!(matches!(outgoing(event, Some(1)), Outgoing::Resync));
    }

    fn instrument(name: &str, display_name: &str) -> oanda::Instrument {
        oanda::Instrument {
            market_hours: None,
            name: name.to_owned(),
            kind: "CFD".to_owned(),
            display_name: display_name.to_owned(),
            display_precision: 1,
            quote_currency: String::new(),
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
    fn a_tick_names_its_instrument_and_keeps_its_timestamp() {
        let tick = Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.0,
            ask: 1.1,
            ts: 42,
        };
        let message = tick_message(&tick);
        assert_eq!(message["t"], "tick");
        assert_eq!(message["symbol"], "EURUSD");
        assert_eq!(message["bid"], 1.0);
        assert_eq!(message["ask"], 1.1);
        assert_eq!(message["ts"], 42);
    }
}
