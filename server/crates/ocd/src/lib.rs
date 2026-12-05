pub mod auth;
pub mod config;
pub mod db;
pub mod kv;
pub mod oanda;
pub mod ws;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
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
use kv::Event;

/// Everything a handler needs: the database, the one password, the login
/// throttle and the kv change channel. Cloned per request; internals are shared.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub(crate) password: Arc<str>,
    pub(crate) failures: Arc<Mutex<HashMap<IpAddr, FailureWindow>>>,
    events: broadcast::Sender<Event>,
}

impl AppState {
    pub fn new(pool: SqlitePool, password: impl Into<String>) -> Self {
        let (events, _) = broadcast::channel(64);
        Self {
            pool,
            password: password.into().into(),
            failures: Arc::new(Mutex::new(HashMap::new())),
            events,
        }
    }

    pub(crate) fn announce(&self, event: Event) {
        // No receivers is fine: every tab closed, nothing to wake.
        let _ = self.events.send(event);
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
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
