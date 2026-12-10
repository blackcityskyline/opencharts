pub mod accounts;
pub mod alerts;
pub mod api_tokens;
pub mod archive;
pub mod audit;
pub mod auth;
pub mod binance;
pub mod broker;
pub mod bybit;
pub mod calendar;
pub mod candles;
pub mod captures;
pub mod config;
pub mod db;
pub mod journal;
pub mod journal_api;
pub mod journal_attachments;
pub mod journal_export;
pub mod journal_import;
pub mod kv;
pub mod manager;
pub mod market;
pub mod notifier;
pub mod oanda;
pub mod paper;
pub mod pricing;
pub mod secrets;
pub mod sessions;
pub mod source;
pub mod stats;
pub mod trading;
pub mod trading_api;
pub mod webpush;
pub mod wiring;
pub mod ws;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    middleware,
    routing::{delete, get, patch, post, put},
    Json, Router,
};
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};

use auth::FailureWindow;
use notifier::Notifier;
use oanda::OandaClient;
use pricing::{Interest, LinkState, Tick};
use source::{MarketSource, SourceId};

/// Everything a `/ws` socket can receive. `Kv`, `State` and `Alert` are rare
/// and ordered, so they share one broadcast channel; a tick does not: it is
/// the newest value per symbol and nothing else (28.1).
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
    /// Every source's link state; one venue going down leaves the rest alone.
    State {
        sources: Vec<(SourceId, LinkState)>,
    },
    Alert {
        id: i64,
        symbol: String,
        kind: String,
        price: f64,
        ts: i64,
        message: String,
    },
    /// A paper broker action: the `/ws` `trade` channel (44.2).
    Trade {
        account: String,
        event: serde_json::Value,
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
    sources: Arc<Mutex<HashMap<SourceId, Arc<dyn MarketSource>>>>,
    states: Arc<Mutex<HashMap<SourceId, LinkState>>>,
    oanda: Arc<Mutex<Option<OandaClient>>>,
    pub(crate) trusted_proxies: Arc<str>,
    /// Client networks that need no cookie (`OCD_OPEN_NETS`), empty by default.
    pub(crate) open_nets: Arc<str>,
    /// When `POST /api/notify/test` last ran, for its 10 s cooldown.
    pub(crate) last_test_notification: Arc<Mutex<i64>>,
    /// A `/ws` socket that sends nothing for this long is dropped.
    pub(crate) ws_idle: Duration,
    notifiers: Arc<Vec<Arc<dyn Notifier>>>,
    events: broadcast::Sender<ServerEvent>,
    ticks: TickBus,
    /// The archive set, its job queue and the per-source budgets (38.5).
    archive: Arc<archive::ArchiveService>,
    /// `OCD_SESSIONS`, before the kv override is applied at read time.
    sessions: oc_core::sessions::Sessions,
    /// `None` until `main` opens `OCD_MASTER_KEY_FILE` (39.1).
    secrets: Option<Arc<secrets::SecretStore>>,
    /// Builds a platform adapter for `POST /api/accounts/:id/test` (39.2).
    /// Empty until a real platform adapter exists; tests install a fake.
    adapters: Option<accounts::AdapterFactory>,
    /// Wrong-PIN throttle, separate from the login one (39.3).
    pub(crate) pin_failures: Arc<Mutex<HashMap<IpAddr, auth::FailureWindow>>>,
    /// `OCD_TRADING_IDLE_SECS`, default 900.
    trading_idle: i64,
    /// Connected tabs for the automatic trade screenshots (42.9).
    captures: Arc<captures::CaptureHub>,
    /// The live paper brokers; sqlite holds the truth (44.2).
    paper: paper::PaperDesk,
    /// Contract specs the server trades with, when no venue list is at hand
    /// (tests, and symbols a paper account already holds).
    trading_specs: Arc<Mutex<HashMap<String, oc_core::journal::SymbolSpec>>>,
}

/// The newest tick per symbol, and nothing else. Publishing overwrites, so a
/// reader that falls behind sees the latest value instead of being told it
/// lagged: a tick stream is lossy by nature and must never close a socket or
/// rebuild the alert engine (28.1). `version` wakes subscribers; they then
/// read `latest` for the symbols they care about.
#[derive(Clone)]
pub struct TickBus {
    latest: Arc<Mutex<HashMap<String, watch::Sender<Option<Tick>>>>>,
    version: watch::Sender<u64>,
}

impl Default for TickBus {
    fn default() -> Self {
        let (version, _) = watch::channel(0);
        Self {
            latest: Arc::new(Mutex::new(HashMap::new())),
            version,
        }
    }
}

impl TickBus {
    pub fn publish(&self, tick: Tick) {
        // Clone the sender out before sending: a reader stuck in a socket
        // write must not hold the map.
        let sender = {
            let mut latest = self.latest.lock().expect("tick bus lock");
            latest
                .entry(tick.instrument.clone())
                .or_insert_with(|| watch::channel(None).0)
                .clone()
        };
        sender.send_replace(Some(tick));
        self.version
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    pub fn latest(&self, symbol: &str) -> Option<Tick> {
        self.latest
            .lock()
            .expect("tick bus lock")
            .get(symbol)
            .and_then(|sender| sender.borrow().clone())
    }

    /// A receiver for one symbol, created on first interest so a fresh tab
    /// gets the last known price at its first flush.
    pub fn watch(&self, symbol: &str) -> watch::Receiver<Option<Tick>> {
        self.latest
            .lock()
            .expect("tick bus lock")
            .entry(symbol.to_owned())
            .or_insert_with(|| watch::channel(None).0)
            .subscribe()
    }

    /// Wake-up only: any change means "read `latest` again".
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
}

impl AppState {
    pub fn new(pool: SqlitePool, password: impl Into<String>) -> Self {
        // kv/state/alert only: a lag here means the tab missed an ordered
        // event, so the socket resyncs (close 4000). Ticks are elsewhere.
        let (events, _) = broadcast::channel(1024);
        Self {
            pool,
            password: password.into().into(),
            failures: Arc::new(Mutex::new(HashMap::new())),
            interest: Interest::default(),
            sources: Arc::new(Mutex::new(HashMap::new())),
            states: Arc::new(Mutex::new(HashMap::new())),
            oanda: Arc::new(Mutex::new(None)),
            trusted_proxies: std::env::var("OCD_TRUSTED_PROXIES")
                .unwrap_or_else(|_| auth::DEFAULT_TRUSTED_PROXIES.to_owned())
                .into(),
            open_nets: std::env::var("OCD_OPEN_NETS").unwrap_or_default().into(),
            last_test_notification: Arc::new(Mutex::new(0)),
            ws_idle: Duration::from_secs(60),
            notifiers: Arc::new(Vec::new()),
            events,
            ticks: TickBus::default(),
            archive: Arc::new(archive::ArchiveService::new(
                archive::BackfillConfig::default(),
            )),
            sessions: oc_core::sessions::Sessions::defaults(),
            secrets: None,
            adapters: None,
            pin_failures: Arc::new(Mutex::new(HashMap::new())),
            trading_idle: 900,
            captures: Arc::new(captures::CaptureHub::new()),
            paper: paper::PaperDesk::default(),
            trading_specs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn paper(&self) -> paper::PaperDesk {
        self.paper.clone()
    }

    /// A contract spec the paper routes value orders with. Tests stub it;
    /// `main` leaves the map empty and uses `/api/symbols`.
    pub fn with_symbol_spec(self, symbol: &str, spec: oc_core::journal::SymbolSpec) -> Self {
        self.trading_specs
            .lock()
            .expect("trading specs lock")
            .insert(symbol.to_owned(), spec);
        self
    }

    pub(crate) fn symbol_spec(&self, symbol: &str) -> Option<oc_core::journal::SymbolSpec> {
        self.trading_specs
            .lock()
            .expect("trading specs lock")
            .get(symbol)
            .copied()
    }

    pub fn captures(&self) -> Arc<captures::CaptureHub> {
        self.captures.clone()
    }

    pub fn capture_service(&self) -> captures::CaptureService {
        captures::CaptureService::new(self.pool.clone(), self.captures.clone())
    }

    /// `OCD_ARCHIVE_SYMBOLS` / `OCD_ARCHIVE_DAYS`, resolved by `main`.
    pub fn with_archive(mut self, config: archive::BackfillConfig) -> Self {
        self.archive = Arc::new(archive::ArchiveService::new(config));
        self
    }

    pub fn archive_config(&self) -> archive::BackfillConfig {
        self.archive.config()
    }

    pub fn archive(&self) -> Arc<archive::ArchiveService> {
        self.archive.clone()
    }

    /// `OCD_SESSIONS`; the kv key `oc_sessions` wins at read time.
    pub fn with_sessions(mut self, sessions: oc_core::sessions::Sessions) -> Self {
        self.sessions = sessions;
        self
    }

    pub fn sessions_config(&self) -> oc_core::sessions::Sessions {
        self.sessions.clone()
    }

    /// The encrypted store, when `OCD_MASTER_KEY_FILE` is configured.
    pub fn with_secrets(mut self, secrets: Option<Arc<secrets::SecretStore>>) -> Self {
        self.secrets = secrets;
        self
    }

    pub fn secrets(&self) -> Option<Arc<secrets::SecretStore>> {
        self.secrets.clone()
    }

    pub fn with_adapters(mut self, adapters: Option<accounts::AdapterFactory>) -> Self {
        self.adapters = adapters;
        self
    }

    pub fn adapters(&self) -> Option<accounts::AdapterFactory> {
        self.adapters.clone()
    }

    /// `OCD_TRADING_IDLE_SECS`: how long an unlocked session may sit unused.
    pub fn with_trading_idle(mut self, seconds: i64) -> Self {
        self.trading_idle = seconds.max(1);
        self
    }

    /// `OCD_DATA_DIR`, where attachments live; `/data` matches the image.
    pub fn data_dir(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(
            std::env::var("OCD_DATA_DIR")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "/data".to_owned()),
        )
    }

    /// `OCD_SHOTS_MAX_GB`, the attachment budget, default 5 GB (42.6).
    pub fn shots_max_gb(&self) -> f64 {
        std::env::var("OCD_SHOTS_MAX_GB")
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|gb| *gb > 0.0)
            .unwrap_or(5.0)
    }

    pub fn trading_idle(&self) -> i64 {
        self.trading_idle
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
        *self.oanda.lock().expect("oanda lock") = Some(client.clone());
        self.add_source(Arc::new(source::OandaSource::new(client)));
    }

    /// Register a REST source; `/api/symbols` and `/api/candles` route by it.
    pub fn add_source(&self, source: Arc<dyn MarketSource>) {
        self.sources
            .lock()
            .expect("sources lock")
            .insert(source.id(), source);
    }

    pub fn source(&self, id: SourceId) -> Option<Arc<dyn MarketSource>> {
        self.sources.lock().expect("sources lock").get(&id).cloned()
    }

    /// Installed sources in a stable order: OANDA, then the venues.
    pub fn sources(&self) -> Vec<Arc<dyn MarketSource>> {
        let sources = self.sources.lock().expect("sources lock");
        let mut all: Vec<Arc<dyn MarketSource>> = sources.values().cloned().collect();
        all.sort_by_key(|source| ORDER.iter().position(|id| *id == source.id()));
        all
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

    /// Override the cookie-free client networks (tests, odd setups).
    pub fn with_open_nets(mut self, spec: impl Into<String>) -> Self {
        self.open_nets = spec.into().into();
        self
    }

    /// A client from one of `OCD_OPEN_NETS` is authenticated without a cookie.
    pub(crate) fn is_open(&self, ip: IpAddr) -> bool {
        auth::nets_contain(&self.open_nets, ip)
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
        // Ticks never join the ordered channel: there is one newest value per
        // symbol, and no reader may be dropped for missing an older one.
        if let ServerEvent::Tick {
            instrument,
            bid,
            ask,
            ts,
        } = &event
        {
            self.ticks.publish(Tick {
                instrument: instrument.clone(),
                bid: *bid,
                ask: *ask,
                ts: *ts,
            });
            return;
        }
        // No receivers is fine: every tab closed, nothing to wake.
        let _ = self.events.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }

    pub fn ticks(&self) -> &TickBus {
        &self.ticks
    }

    pub(crate) fn set_state(&self, source: SourceId, state: LinkState) {
        let mut states = self.states.lock().expect("states lock");
        if states.get(&source).copied() == Some(state) {
            return;
        }
        states.insert(source, state);
        let snapshot = Self::snapshot(&states);
        drop(states);
        self.announce(ServerEvent::State { sources: snapshot });
    }

    pub(crate) fn states(&self) -> Vec<(SourceId, LinkState)> {
        Self::snapshot(&self.states.lock().expect("states lock"))
    }

    fn snapshot(states: &HashMap<SourceId, LinkState>) -> Vec<(SourceId, LinkState)> {
        let mut snapshot: Vec<(SourceId, LinkState)> =
            states.iter().map(|(id, state)| (*id, *state)).collect();
        snapshot.sort_by_key(|(id, _)| ORDER.iter().position(|order| *order == *id));
        snapshot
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
        .route("/accounts", get(accounts::list).post(accounts::create))
        .route(
            "/accounts/{id}",
            get(accounts::get_one)
                .patch(accounts::patch)
                .delete(accounts::remove),
        )
        .route("/accounts/{id}/test", post(accounts::test))
        .route("/calendar", get(calendar::list))
        .route("/trading/pin", post(trading::set_pin))
        .route("/trading/unlock", post(trading::unlock))
        .route("/trading/lock", post(trading::lock))
        .route("/trading/kill", post(trading::kill))
        .route("/trading/state", get(trading::state_of))
        .route("/trading/orders", post(trading_api::place))
        .route("/trading/manager", get(trading_api::manager))
        .route(
            "/trading/orders/{id}",
            patch(trading_api::modify).delete(trading_api::cancel),
        )
        .route("/trading/positions/{id}/close", post(trading_api::close))
        .route(
            "/trading/accounts/{id}/positions",
            get(trading_api::positions),
        )
        .route("/trading/accounts/{id}/orders", get(trading_api::orders))
        .route("/trading/accounts/{id}/balance", get(trading_api::balance))
        .route("/symbols", get(market::symbols))
        .route("/candles", get(market::candles))
        .route("/archive/candles", get(archive::candles))
        .route("/archive/gaps", get(archive::gaps))
        .route("/archive/status", get(archive::status))
        .route("/archive/symbols", put(archive::put_symbols))
        .route("/archive/backfill", post(archive::backfill))
        .route("/stats/range", get(stats::range))
        .route(
            "/journal/trades",
            get(journal_api::list_trades).post(journal_api::create_trade),
        )
        .route(
            "/journal/trades/{id}",
            get(journal_api::get_trade)
                .patch(journal_api::patch_trade)
                .delete(journal_api::delete_trade),
        )
        .route("/journal/trades/{id}/notes", post(journal_api::add_note))
        .route("/journal/notes/{id}", delete(journal_api::delete_note))
        .route("/journal/stats", get(journal_api::stats))
        .route(
            "/journal/trades/{id}/attachments",
            post(journal_attachments::upload),
        )
        .route(
            "/journal/attachments/{id}",
            get(journal_attachments::download)
                .patch(journal_attachments::patch)
                .delete(journal_attachments::delete),
        )
        .route("/journal/storage", get(journal_attachments::storage))
        .route(
            "/journal/captures/{id}",
            post(journal_attachments::upload_capture),
        )
        .route(
            "/journal/captures/{id}/fail",
            post(journal_attachments::fail_capture),
        )
        .route("/journal/export", post(journal_export::export))
        .route("/journal/import", post(journal_import::import))
        .route("/journal/import/preview", post(journal_import::preview))
        .route(
            "/journal/tags",
            get(journal_api::list_tags).post(journal_api::create_tag),
        )
        .route("/journal/tags/{id}", delete(journal_api::delete_tag))
        .route("/audit", get(audit::list))
        .route(
            "/api-tokens",
            get(api_tokens::list).post(api_tokens::create),
        )
        .route("/api-tokens/{id}", delete(api_tokens::revoke))
        .route("/quotes", get(market::quotes))
        .route("/alerts/events", get(alerts::events))
        .route("/notify/test", post(notifier::test))
        .route("/push/subscribe", post(webpush::subscribe))
        .route("/push/key", get(webpush::key))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            api_tokens::require,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));

    Router::new()
        .route("/api/health", get(health))
        .route("/api/login", post(auth::login))
        .route("/ws", get(ws::handler))
        .nest("/api", protected)
        // Everything: a page from another origin may not write, and may not
        // open the socket (29.2). GET reads are unchanged.
        .layer(middleware::from_fn(auth::require_same_origin))
        .with_state(state)
}

/// Source order everywhere a client sees a list.
const ORDER: [SourceId; 5] = [
    SourceId::Oanda,
    SourceId::BinanceSpot,
    SourceId::BinancePerp,
    SourceId::BybitSpot,
    SourceId::BybitLinear,
];

async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// Outbound REST/notifier HTTP: fail in seconds instead of hanging a handler.
pub fn http_client() -> reqwest::Client {
    build_http_client(Duration::from_secs(5), Some(Duration::from_secs(20)))
}

/// The price stream: connecting must not hang, but the response body never
/// ends, so only the connect is bounded (the heartbeat watchdog covers silence).
pub fn stream_client() -> reqwest::Client {
    build_http_client(Duration::from_secs(5), None)
}

fn build_http_client(connect: Duration, total: Option<Duration>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder().connect_timeout(connect);
    if let Some(total) = total {
        builder = builder.timeout(total);
    }
    builder.build().expect("http client")
}

pub(crate) fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    async fn silent_server() -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _connection = listener.accept().await;
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        addr
    }

    #[tokio::test]
    async fn a_request_without_an_answer_times_out() {
        let addr = silent_server().await;
        let client =
            build_http_client(Duration::from_millis(200), Some(Duration::from_millis(200)));

        let started = Instant::now();
        let error = client
            .get(format!("http://{addr}/"))
            .send()
            .await
            .expect_err("timeout");

        assert!(error.is_timeout());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn the_stream_client_has_no_total_timeout() {
        let addr = silent_server().await;
        let client = build_http_client(Duration::from_millis(200), None);

        let pending = tokio::time::timeout(
            Duration::from_millis(500),
            client.get(format!("http://{addr}/")).send(),
        )
        .await;

        assert!(pending.is_err(), "the stream request must still be waiting");
    }
}
