pub mod auth;
pub mod config;
pub mod db;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

use axum::{
    middleware,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize;
use sqlx::SqlitePool;

use auth::FailureWindow;

/// Everything a handler needs: the database, the one password, the login
/// throttle. Cloned per request; the internals are shared.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub(crate) password: Arc<str>,
    pub(crate) failures: Arc<Mutex<HashMap<IpAddr, FailureWindow>>>,
}

impl AppState {
    pub fn new(pool: SqlitePool, password: impl Into<String>) -> Self {
        Self {
            pool,
            password: password.into().into(),
            failures: Arc::new(Mutex::new(HashMap::new())),
        }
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
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));

    Router::new()
        .route("/api/health", get(health))
        .route("/api/login", post(auth::login))
        .nest("/api", protected)
        .with_state(state)
}

async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}
