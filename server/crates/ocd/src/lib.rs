pub mod alerts;
pub mod auth;
pub mod candles;
pub mod config;
pub mod db;
pub mod kv;
pub mod market;
pub mod notifier;
pub mod oanda;
pub mod pricing;
pub mod webpush;
pub mod ws;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    middleware,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::broadcast;

use auth::FailureWindow;
use notifier::Notifier;
use oanda::OandaClient;
use pricing::{Interest, LinkState};

/// Everything a `/ws` socket can receive. One channel for kv, ticks and the
/// upstream state, so a tab sees them in the order they happened.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    Kv {
        key: String,
        rev: i64,
    },
    Tick {
        instrument: String,
        bid: f64,
        ask: f64,
        ts: i64,
    },
    State {
        oanda: LinkState,
    },
    Alert {
        id: i64,
        symbol: String,
        kind: String,
        price: f64,
        ts: i64,
        message: String,
    },
}

/// Everything a handler needs: the database, the one password, the login
/// throttle and the kv change channel. Cloned per request; internals are shared.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub(crate) password: Arc<str>,
    pub(crate) failures: Arc<Mutex<HashMap<IpAddr, FailureWindow>>>,
    interest: Interest,
    oanda_state: Arc<Mutex<LinkState>>,
    oanda: Arc<Mutex<Option<OandaClient>>>,
    pub(crate) trusted_proxies: Arc<str>,
    /// A `/ws` socket that sends nothing for this long is dropped.
    pub(crate) ws_idle: Duration,
    notifiers: Arc<Vec<Arc<dyn Notifier>>>,
    events: broadcast::Sender<ServerEvent>,
}

impl AppState {
    pub fn new(pool: SqlitePool, password: impl Into<String>) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            pool,
            password: password.into().into(),
            failures: Arc::new(Mutex::new(HashMap::new())),
            interest: Interest::default(),
            oanda_state: Arc::new(Mutex::new(LinkState::Down)),
            oanda: Arc::new(Mutex::new(None)),
            trusted_proxies: std::env::var("OCD_TRUSTED_PROXIES")
                .unwrap_or_else(|_| auth::DEFAULT_TRUSTED_PROXIES.to_owned())
                .into(),
            ws_idle: Duration::from_secs(60),
            notifiers: Arc::new(Vec::new()),
            events,
        }
    }

    /// Symbols the price stream should cover: `OCD_SYMBOLS` ∪ tab interest.
    pub fn interest(&self) -> Interest {
        self.interest.clone()
    }

    /// REST client for the proxy endpoints; absent when OANDA is not configured.
    pub fn oanda(&self) -> Option<OandaClient> {
        self.oanda.lock().expect("oanda lock").clone()
    }

    pub fn set_oanda(&self, client: OandaClient) {
        *self.oanda.lock().expect("oanda lock") = Some(client);
    }

    /// How long a websocket may go silent before the server drops it.
    pub fn with_ws_idle(mut self, idle: Duration) -> Self {
        self.ws_idle = idle;
        self
    }

    /// Override the proxy ranges trusted for `X-Real-IP` (tests, odd setups).
    pub fn with_trusted_proxies(mut self, spec: impl Into<String>) -> Self {
        self.trusted_proxies = spec.into().into();
        self
    }

    /// Configured notification channels; installed once at startup.
    pub fn with_notifiers(mut self, notifiers: Vec<Arc<dyn Notifier>>) -> Self {
        self.notifiers = Arc::new(notifiers);
        self
    }

    pub fn notifiers(&self) -> Vec<Arc<dyn Notifier>> {
        self.notifiers.as_ref().clone()
    }

    pub fn announce(&self, event: ServerEvent) {
        // No receivers is fine: every tab closed, nothing to wake.
        let _ = self.events.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }

    pub(crate) fn set_oanda_state(&self, state: LinkState) {
        *self.oanda_state.lock().expect("oanda state lock") = state;
        self.announce(ServerEvent::State { oanda: state });
    }

    pub(crate) fn oanda_state(&self) -> LinkState {
        *self.oanda_state.lock().expect("oanda state lock")
    }
}

#[derive(Serialize)]
struct Health {
    ok: bool,
    version: &'static str,
}

pub fn app(state: AppState) -> Router {
    let protected = Router::new()
        .route("/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/kv", get(kv::list))
        .route("/kv/{key}", get(kv::get).put(kv::put).delete(kv::delete))
        .route("/symbols", get(market::symbols))
        .route("/candles", get(market::candles))
        .route("/alerts/events", get(alerts::events))
        .route("/notify/test", post(notifier::test))
        .route("/push/subscribe", post(webpush::subscribe))
        .route("/push/key", get(webpush::key))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));

    Router::new()
        .route("/api/health", get(health))
        .route("/api/login", post(auth::login))
        .route("/ws", get(ws::handler))
        .nest("/api", protected)
        .with_state(state)
}

async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

pub(crate) fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}
