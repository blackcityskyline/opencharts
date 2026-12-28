pub mod accounts;
pub mod agent_trade;
pub mod agents;
pub mod alerts;
pub mod api_tokens;
pub mod archive;
pub mod audit;
pub mod auth;
pub mod backtest;
pub mod backup;
pub mod binance;
pub mod broker;
pub mod bybit;
pub mod calendar;
pub mod candles;
pub mod capabilities;
pub mod captures;
pub mod config;
pub mod costs;
pub mod ctrader;
pub mod ctrader_broker;
pub mod db;
pub mod experiments;
pub mod fixture;
pub mod gateway_broker;
pub mod history;
pub mod history_api;
pub mod history_import;
pub mod history_jobs;
pub mod history_quality;
pub mod history_read;
pub mod journal;
pub mod journal_api;
pub mod journal_attachments;
pub mod journal_export;
pub mod journal_import;
pub mod kv;
pub mod lab;
pub mod lab_api;
pub mod links;
pub mod liveness;
pub mod manager;
pub mod market;
pub mod mcp;
pub mod mcp_prompts;
pub mod mcp_resources;
pub mod migration_check;
pub mod names;
pub mod net;
pub mod notifier;
pub mod oanda;
pub mod oauth;
pub mod openapi;
pub mod paper;
pub mod pricing;
pub mod proxies;
pub mod reconcile;
pub mod robustness;
pub mod script_alerts;
pub mod scripts;
pub mod secrets;
pub mod sessions;
pub mod settings;
pub mod source;
pub mod sources;
pub mod stats;
pub mod stats_registry;
pub mod trading;
pub mod trading_api;
pub mod ui_bridge;
pub mod users;
pub mod venue;
pub mod webpush;
pub mod wiring;
pub mod ws;

/// The log filter, read from `RUST_LOG` (default `info`).
///
/// `tungstenite` prints every WebSocket frame at TRACE, and the application
/// auth frame carries the client secret. A `RUST_LOG=trace` run must not turn
/// that into a credential in the journal, so the crate's target is pinned to
/// `info` whatever the global level says.
pub fn log_filter_from(spec: &str) -> tracing_subscriber::EnvFilter {
    use tracing_subscriber::EnvFilter;
    EnvFilter::try_new(spec)
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive(
            "tungstenite=info"
                .parse()
                .expect("the tungstenite directive is valid"),
        )
}

/// [`log_filter_from`] with the environment as the spec.
pub fn log_filter() -> tracing_subscriber::EnvFilter {
    log_filter_from(&std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_owned()))
}

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{middleware, Json, Router};
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};

use auth::FailureWindow;
use notifier::Notifier;
use oanda::OandaClient;
use pricing::{Interest, LinkState, Tick};
use source::{MarketSource, SourceId};

/// Everything a `/ws` socket can receive. `Kv`, `Settings`, `State` and
/// `Alert` are rare and ordered, so they share one broadcast channel; a tick
/// does not: it is the newest value per symbol and nothing else (28.1).
#[derive(Debug, Clone)]
pub enum ServerEvent {
    Kv {
        key: String,
        rev: i64,
        /// 69.3: whose row changed. A socket only hears its own user's keys.
        user_id: i64,
    },
    /// 69.8: a settings document moved. The other devices of that user fetch
    /// it; `rev` is the counter they store.
    Settings { ns: String, rev: i64, user_id: i64 },
    Tick {
        instrument: String,
        bid: f64,
        ask: f64,
        ts: i64,
    },
    /// Every source's link state; one venue going down leaves the rest alone.
    State { sources: Vec<(SourceId, LinkState)> },
    Alert {
        id: i64,
        symbol: String,
        kind: String,
        price: f64,
        ts: i64,
        message: String,
        /// Script alerts carry the applied script version and closed-bar time.
        script_id: Option<String>,
        script_version: Option<i64>,
        bar_time: Option<i64>,
        /// 69.3: whose alert fired; only his sockets hear it.
        user_id: i64,
    },
    /// A paper broker action: the `/ws` `trade` channel (44.2).
    Trade {
        account: String,
        /// 69.3: the account's owner; only his sockets hear it.
        user_id: i64,
        event: serde_json::Value,
    },
}

/// Everything a handler needs: the database, the one password, the login
/// throttle and the kv change channel. Cloned per request; internals are shared.
#[derive(Clone)]
pub struct AppState {
    /// Every write goes here (49.1).
    pub pool: SqlitePool,
    /// Heavy reads (statistics, archive candles, export, calendar). Tests that
    /// do not build a read pool get the writer, which is one connection.
    read: SqlitePool,
    pub(crate) password: Arc<str>,
    /// 69.2: the owner's row id, bound at startup. `None` in a test that never
    /// bound one; admission then resolves the owner by name (auth.rs).
    pub(crate) owner_id: Option<i64>,
    pub(crate) failures: Arc<Mutex<HashMap<IpAddr, FailureWindow>>>,
    interest: Interest,
    sources: Arc<Mutex<HashMap<SourceId, Arc<dyn MarketSource>>>>,
    states: Arc<Mutex<HashMap<SourceId, LinkState>>>,
    oanda: Arc<Mutex<Option<OandaClient>>>,
    /// Test seam: the cTrader WebSocket host, when a fake venue stands in for
    /// `wss://demo.ctraderapi.com:5036` (50.1). `None` uses the real one.
    ctrader_url: Arc<Mutex<Option<String>>>,
    /// Test seam for the OAuth token endpoint (50.3).
    ctrader_token_url: Arc<Mutex<Option<String>>>,
    /// Pending cTrader authorisations, state → account (50.3).
    oauth: Arc<oauth::States>,
    pub(crate) trusted_proxies: Arc<str>,
    /// Client networks that need no cookie (`OCD_OPEN_NETS`), empty by default.
    pub(crate) open_nets: Arc<str>,
    /// Hosts allowed plaintext `ws://` gateway URLs (`OCD_GATEWAY_PLAIN_NETS`).
    pub(crate) gateway_plain_nets: Arc<str>,
    /// Test seam: an explicit data dir instead of the process-wide
    /// `OCD_DATA_DIR`, so parallel tests never race on the environment.
    data_dir: Option<Arc<std::path::PathBuf>>,
    /// When `POST /api/notify/test` last ran, for its 10 s cooldown.
    pub(crate) last_test_notification: Arc<Mutex<i64>>,
    /// A `/ws` socket that sends nothing for this long is dropped.
    pub(crate) ws_idle: Duration,
    notifiers: Arc<Vec<Arc<dyn Notifier>>>,
    events: broadcast::Sender<ServerEvent>,
    /// MCP resource subscriptions and their notifications (51.2).
    pub(crate) resources: Arc<mcp_resources::ResourceHub>,
    ticks: TickBus,
    /// Receive time of the newest tick, per source namespace (`oanda:`), for
    /// the outage monitor and the Sources page (53.5). In memory: a restart
    /// starts the clock again, which is what a liveness signal is.
    tick_times: Arc<Mutex<HashMap<String, i64>>>,
    /// The archive set, its job queue and the per-source budgets (38.5).
    archive: Arc<archive::ArchiveService>,
    /// The backtest queue and its one running job (56.7).
    backtest: Arc<backtest::Service>,
    /// The experiment records, one git repository under `/data/lab` (56.8).
    lab: experiments::Store,
    /// The separate deep-history store under `/data/history` (65.2).
    history: history::HistoryStore,
    /// The background history download jobs (65.3a).
    history_jobs: Arc<history_jobs::Service>,
    /// Test seam / registry of history sources; no real vendor lives here.
    history_sources: Arc<Mutex<HashMap<String, Arc<dyn history_import::HistorySource>>>>,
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
    /// `OCD_CONVERSION_TTL_SECS`, default 120 (70.23).
    conversion_ttl: i64,
    /// The wall clock trading routes measure converter freshness against.
    /// Zero reads the system clock; tests pin it so time can pass without
    /// sleeping.
    clock: Arc<AtomicI64>,
    /// Connected tabs for the automatic trade screenshots (42.9).
    captures: Arc<captures::CaptureHub>,
    /// Connected tabs that can run UI commands over MCP (51.9).
    ui: Arc<ui_bridge::UiHub>,
    /// The class of the last proxy failure per source or account row (66.4).
    proxy_health: Arc<net::ProxyHealth>,
    /// The live paper brokers; sqlite holds the truth (44.2).
    paper: paper::PaperDesk,
    /// The live venue adapters for the trade routes, one per account (72.1).
    broker_adapters: trading_api::AdapterDesk,
    /// Contract specs the server trades with, when no venue list is at hand
    /// (tests, and symbols a paper account already holds).
    trading_specs: Arc<Mutex<HashMap<String, oc_core::journal::SymbolSpec>>>,
    /// Per-request budget for statistics and export (49.1), default 30 s.
    query_timeout: Duration,
    /// Test hook: a read that sleeps before touching SQLite, so the timeout
    /// path is exercised without a slow query. Off in production.
    #[cfg(test)]
    pub(crate) test_read_delay_ms: Arc<std::sync::atomic::AtomicU64>,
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

    /// Every symbol with a quote, for the spread sampler (56.2). The map only
    /// holds symbols something asked for, so this is the watched set.
    pub fn symbols(&self) -> Vec<String> {
        self.latest
            .lock()
            .expect("tick bus lock")
            .keys()
            .cloned()
            .collect()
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
        let read = pool.clone();
        Self {
            pool,
            read,
            password: password.into().into(),
            owner_id: None,
            failures: Arc::new(Mutex::new(HashMap::new())),
            interest: Interest::default(),
            sources: Arc::new(Mutex::new(HashMap::new())),
            states: Arc::new(Mutex::new(HashMap::new())),
            oanda: Arc::new(Mutex::new(None)),
            ctrader_url: Arc::new(Mutex::new(None)),
            ctrader_token_url: Arc::new(Mutex::new(None)),
            oauth: Arc::new(oauth::States::default()),
            trusted_proxies: std::env::var("OCD_TRUSTED_PROXIES")
                .unwrap_or_else(|_| auth::DEFAULT_TRUSTED_PROXIES.to_owned())
                .into(),
            open_nets: std::env::var("OCD_OPEN_NETS").unwrap_or_default().into(),
            gateway_plain_nets: std::env::var("OCD_GATEWAY_PLAIN_NETS")
                .unwrap_or_default()
                .into(),
            data_dir: None,
            last_test_notification: Arc::new(Mutex::new(0)),
            ws_idle: Duration::from_secs(60),
            notifiers: Arc::new(Vec::new()),
            events,
            resources: Arc::new(mcp_resources::ResourceHub::new()),
            ticks: TickBus::default(),
            tick_times: Arc::new(Mutex::new(HashMap::new())),
            archive: Arc::new(archive::ArchiveService::new(
                archive::BackfillConfig::default(),
            )),
            backtest: {
                // A test binary never writes the real `/data/lab`: a release
                // build (the box) records by default, a debug build opts in
                // with `OCD_LAB_DIR`, which is also what the tests set.
                let service = backtest::Service::new(backtest::memory_cap_from_env());
                let recording = std::env::var("OCD_LAB_DIR").is_ok() || !cfg!(debug_assertions);
                let service = if recording {
                    let lab = experiments::Store::from_env();
                    let recorder: backtest::Recorder = Arc::new(move |user_id, request, report| {
                        lab.record(user_id, request, report)
                    });
                    service.with_recorder(recorder)
                } else {
                    service
                };
                Arc::new(service)
            },
            lab: experiments::Store::from_env(),
            history: history::HistoryStore::from_env(),
            history_jobs: Arc::new(history_jobs::Service::default()),
            history_sources: Arc::new(Mutex::new(HashMap::new())),
            sessions: oc_core::sessions::Sessions::defaults(),
            secrets: None,
            adapters: None,
            pin_failures: Arc::new(Mutex::new(HashMap::new())),
            trading_idle: 900,
            conversion_ttl: 120,
            clock: Arc::new(AtomicI64::new(0)),
            captures: Arc::new(captures::CaptureHub::new()),
            ui: Arc::new(ui_bridge::UiHub::new()),
            proxy_health: Arc::new(net::ProxyHealth::default()),
            paper: paper::PaperDesk::default(),
            broker_adapters: trading_api::AdapterDesk::default(),
            trading_specs: Arc::new(Mutex::new(HashMap::new())),
            query_timeout: Duration::from_secs(30),
            #[cfg(test)]
            test_read_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    /// The backtest queue (56.7).
    pub fn backtest(&self) -> Arc<backtest::Service> {
        self.backtest.clone()
    }

    /// The experiment record repository (56.8).
    pub fn lab(&self) -> experiments::Store {
        self.lab.clone()
    }

    /// The separate history store (65.2).
    pub fn history(&self) -> history::HistoryStore {
        self.history.clone()
    }

    /// Test seam: use this history directory instead of `OCD_HISTORY_DIR`.
    pub fn with_history_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.history = history::HistoryStore::new(dir);
        self
    }

    /// The background history download jobs (65.3a).
    pub fn history_jobs(&self) -> Arc<history_jobs::Service> {
        self.history_jobs.clone()
    }

    /// Test seam: use a specific disk budget for history jobs.
    pub fn with_history_budget(mut self, bytes: u64) -> Self {
        self.history_jobs = Arc::new(history_jobs::Service::new(bytes));
        self
    }

    /// Register a history source for jobs (fixture/tests; no real vendor).
    pub fn with_history_source(self, source: Arc<dyn history_import::HistorySource>) -> Self {
        self.history_sources
            .lock()
            .expect("history sources lock")
            .insert(source.kind().to_owned(), source);
        self
    }

    /// Resolve a source kind: registered fake/test sources first, then the
    /// local fixture when `OCD_HISTORY_FIXTURE_DIR` is configured.
    pub(crate) fn history_source(
        &self,
        kind: &str,
    ) -> Option<Arc<dyn history_import::HistorySource>> {
        if let Some(source) = self
            .history_sources
            .lock()
            .expect("history sources lock")
            .get(kind)
        {
            return Some(source.clone());
        }
        if kind == "fixture" {
            let dir = std::env::var("OCD_HISTORY_FIXTURE_DIR")
                .ok()
                .filter(|value| !value.trim().is_empty())?;
            return Some(Arc::new(history_import::FixtureSource::new(dir)));
        }
        None
    }

    pub fn paper(&self) -> paper::PaperDesk {
        self.paper.clone()
    }

    pub(crate) fn broker_adapters(&self) -> &trading_api::AdapterDesk {
        &self.broker_adapters
    }

    /// The read pool for heavy reads (49.1). Never used for a write: the pool
    /// is `query_only`, so SQLite refuses one.
    pub fn reader(&self) -> &SqlitePool {
        &self.read
    }

    /// `main` passes the pool [`db::open`] built; a test that does not care
    /// keeps the writer, where a read is no worse than before 49.1.
    pub fn with_reader(mut self, read: SqlitePool) -> Self {
        self.read = read;
        self
    }

    /// 69.2: the owner's user id, once startup has bound his password.
    /// 70.29: pre-account lab records and legacy strategy files move to him
    /// here, once, before any route can read them.
    pub fn with_owner(mut self, owner_id: i64) -> Self {
        if let Err(error) = self.lab.backfill_owner(owner_id) {
            tracing::warn!("lab owner backfill failed: {error}");
        }
        self.owner_id = Some(owner_id);
        self
    }

    pub fn with_query_timeout(mut self, timeout: Duration) -> Self {
        self.query_timeout = timeout;
        self
    }

    /// Run a heavy read under the per-request budget; `503 query_too_slow` when
    /// it overruns. Dropping the future returns the connection to the pool.
    pub async fn within_query_budget<T>(
        &self,
        future: impl std::future::Future<Output = Result<T, auth::ApiError>>,
    ) -> Result<T, auth::ApiError> {
        tokio::time::timeout(self.query_timeout, future)
            .await
            .map_err(|_| auth::ApiError::too_slow(self.query_timeout.as_secs()))?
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

    pub fn ui(&self) -> Arc<ui_bridge::UiHub> {
        self.ui.clone()
    }

    /// The class of the last proxy failure per row (66.4); a successful dial
    /// clears the entry, so the Sources page can show a recovered route.
    pub fn proxy_health(&self) -> Arc<net::ProxyHealth> {
        self.proxy_health.clone()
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

    /// `OCD_CONVERSION_TTL_SECS`: default quote age limit for converter
    /// freshness when the settings screen has not overridden it.
    pub fn with_conversion_ttl(mut self, seconds: i64) -> Self {
        self.conversion_ttl = seconds.max(1);
        self
    }

    pub fn conversion_ttl(&self) -> i64 {
        self.conversion_ttl
    }

    /// Test seam: pin the wall clock trading routes measure quote freshness
    /// against, so a test can let time pass without sleeping.
    pub fn with_clock(mut self, seconds: i64) -> Self {
        self.clock = Arc::new(AtomicI64::new(seconds.max(0)));
        self
    }

    /// Move the pinned test clock forward.
    pub fn set_clock(&self, seconds: i64) {
        self.clock.store(seconds.max(0), Ordering::Relaxed);
    }

    /// The wall clock trading routes measure converter freshness against.
    pub(crate) fn clock_now(&self) -> i64 {
        let pinned = self.clock.load(Ordering::Relaxed);
        if pinned > 0 {
            pinned
        } else {
            now_seconds()
        }
    }

    /// `OCD_DATA_DIR`, where attachments live; `/data` matches the image.
    pub fn data_dir(&self) -> std::path::PathBuf {
        if let Some(dir) = &self.data_dir {
            return (**dir).clone();
        }
        std::path::PathBuf::from(
            std::env::var("OCD_DATA_DIR")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "/data".to_owned()),
        )
    }

    /// Test seam: use this data dir instead of `OCD_DATA_DIR`.
    pub fn with_data_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.data_dir = Some(Arc::new(dir.into()));
        self
    }

    /// Test seam: use this lab repository and record backtests there.
    pub fn with_lab_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        let lab = experiments::Store::new(dir);
        let recorder_lab = lab.clone();
        let recorder: backtest::Recorder =
            Arc::new(move |user_id, request, report| recorder_lab.record(user_id, request, report));
        self.lab = lab;
        self.backtest = Arc::new(
            backtest::Service::new(backtest::memory_cap_from_env()).with_recorder(recorder),
        );
        self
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

    pub fn clear_oanda(&self) {
        *self.oanda.lock().expect("oanda lock") = None;
    }

    /// Point the cTrader handshake at a local fake (tests only).
    pub fn set_ctrader_url(&self, url: impl Into<String>) {
        *self.ctrader_url.lock().expect("ctrader lock") = Some(url.into());
    }

    /// Where the handshake goes: the override, or the venue for this
    /// environment.
    pub fn ctrader_url(&self, environment: ctrader::Env) -> String {
        self.ctrader_url
            .lock()
            .expect("ctrader lock")
            .clone()
            .unwrap_or_else(|| environment.url().to_owned())
    }

    /// Point the OAuth code exchange at a local fake (tests only).
    pub fn set_ctrader_token_url(&self, url: impl Into<String>) {
        *self.ctrader_token_url.lock().expect("ctrader lock") = Some(url.into());
    }

    /// The token endpoint: the override, or cTrader's own.
    pub fn ctrader_token_url(&self) -> String {
        self.ctrader_token_url
            .lock()
            .expect("ctrader lock")
            .clone()
            .unwrap_or_else(|| oauth::TOKEN_URL.to_owned())
    }

    /// The pending-authorisation map of 50.3.
    pub fn oauth_states(&self) -> &oauth::States {
        &self.oauth
    }

    /// Register a REST source; `/api/symbols` and `/api/candles` route by it.
    pub fn add_source(&self, source: Arc<dyn MarketSource>) {
        self.sources
            .lock()
            .expect("sources lock")
            .insert(source.id(), source);
    }

    /// Swap the whole set (a settings change restarts the feeds). Sources of a
    /// kind that is gone disappear from `/api/symbols` and `/api/candles` with
    /// the rows that carried them.
    pub fn replace_sources(&self, sources: Vec<Arc<dyn MarketSource>>) {
        let mut installed = self.sources.lock().expect("sources lock");
        installed.clear();
        for source in sources {
            installed.insert(source.id(), source);
        }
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

    /// Override the plaintext gateway allowlist (tests, odd setups).
    pub fn with_gateway_plain_nets(mut self, spec: impl Into<String>) -> Self {
        self.gateway_plain_nets = spec.into().into();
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

    /// One addressable object changed (51.2). Fire once per write, after the
    /// write commits, so a subscriber is told to re-read and nothing else.
    pub fn resource_changed(&self, uri: impl Into<String>) {
        self.resources
            .publish(mcp_resources::ResourceEvent::Updated(uri.into()));
    }

    /// The set `resources/list` returns changed: an object was added or
    /// removed.
    pub fn resource_list_changed(&self) {
        self.resources
            .publish(mcp_resources::ResourceEvent::ListChanged);
    }

    pub fn ticks(&self) -> &TickBus {
        &self.ticks
    }

    /// Note that `key` ticked, for the outage monitor (53.5). `key` is the
    /// registry row id when the feed came from one, otherwise the venue: a
    /// tick id alone cannot name the row (`ctrader:EURUSD` is every cTrader
    /// account at once).
    pub fn record_tick(&self, key: &str) {
        self.tick_times
            .lock()
            .expect("tick times lock")
            .insert(key.to_owned(), crate::now_seconds());
    }

    /// When the newest tick of `key` arrived, in the server's seconds. `None`
    /// means no tick since this process started.
    pub fn last_tick(&self, key: &str) -> Option<i64> {
        self.tick_times
            .lock()
            .expect("tick times lock")
            .get(key)
            .copied()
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

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Health {
    ok: bool,
    version: &'static str,
}

pub fn app(state: AppState) -> Router {
    let protected = openapi::router(openapi::protected_routes())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            api_tokens::require,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));

    openapi::router(openapi::public_routes())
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

pub(crate) fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        sync::{Arc, Mutex},
    };

    use super::*;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("log").clone()).into_owned()
        }
    }

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log").extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
        type Writer = Buffer;
        fn make_writer(&'a self) -> Buffer {
            self.clone()
        }
    }

    /// 31.2: a WebSocket frame must not reach the log, even at `RUST_LOG=trace`.
    #[test]
    fn a_websocket_frame_is_never_logged_even_at_trace() {
        let buffer = Buffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(buffer.clone())
            .with_env_filter(log_filter_from("trace"))
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        tracing::trace!(
            target: "tungstenite::protocol",
            "Sending frame: clientSecret={}",
            "THE-SECRET"
        );
        tracing::debug!(target: "ocd::stats", "stats query rows=28620");

        let text = buffer.text();
        assert!(!text.contains("THE-SECRET"), "{text}");
        assert!(!text.contains("Sending frame"), "{text}");
        // The rest of the crate keeps its level: only the frames are pinned.
        assert!(text.contains("stats query rows=28620"), "{text}");
    }
}
