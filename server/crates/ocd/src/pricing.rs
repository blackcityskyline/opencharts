//! Always-on OANDA pricing stream (docs/BACKEND.md → WebSocket `/ws`).
//!
//! The stream covers `OCD_SYMBOLS` plus whatever the open tabs asked for. It
//! reconnects with capped exponential backoff, treats silence longer than the
//! heartbeat window as a dead connection, and announces a `state` event on
//! every transition. Ticks go into the same broadcast channel as kv changes;
//! each socket filters them by its own `interest` set.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::Deserialize;
use tokio::sync::{mpsc, watch};

use crate::{
    now_seconds, oanda,
    source::{MarketSource, SourceId},
    AppState, ServerEvent,
};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// Lines from the pricing stream; `Err` means the connection died.
pub type LineFeed = mpsc::Receiver<Result<String, String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    Reconnecting,
    Down,
}

impl LinkState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    /// OANDA instrument form (`EUR_USD`).
    pub instrument: String,
    pub bid: f64,
    pub ask: f64,
    pub ts: i64,
}

/// Reconnect delay: `base`, doubling, capped.
#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    cap: Duration,
    attempts: u32,
}

impl Backoff {
    pub fn new(base: Duration, cap: Duration) -> Self {
        Self {
            base,
            cap,
            attempts: 0,
        }
    }

    pub fn delay(&mut self) -> Duration {
        let factor = 1u32 << self.attempts.min(10);
        self.attempts = self.attempts.saturating_add(1);
        (self.base * factor).min(self.cap)
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

// ── Interest ──────────────────────────────────────────────

/// What the instrument lists say about one tradable symbol.
#[derive(Clone)]
struct Known {
    source: SourceId,
    /// The venue's own spelling (`EUR_USD`, `BTCUSDT`): what REST and the
    /// stream take.
    native: String,
    /// The terminal id (`EURUSD`, `binance:BTCUSDT.P`): what clients send and
    /// what ticks carry.
    id: String,
    decimals: u32,
}

#[derive(Default)]
struct InterestInner {
    base: BTreeSet<String>,
    /// Terminal id → number of tabs/alert engines holding it.
    clients: HashMap<String, usize>,
    /// Client symbol or instrument name → source, from the fetched lists.
    /// Empty until they land: without them nothing resolves (no naming rule).
    known: HashMap<String, Known>,
    /// Venues whose list has landed, even an empty one (26.2). Startup work
    /// that needs OANDA must not mistake a fast crypto venue for readiness.
    loaded: HashSet<SourceId>,
    /// The last good list per venue: `/api/symbols` serves these instead of
    /// refetching every venue on every request (26.7).
    lists: HashMap<SourceId, Vec<oanda::Instrument>>,
}

impl InterestInner {
    /// The source and native symbol for a terminal symbol, or `None` when the
    /// fetched lists do not contain it. There is no naming-rule fallback:
    /// without the lists a guess would make the venue reject the stream (24.4).
    fn resolve(&self, symbol: &str) -> Option<Known> {
        self.known.get(&symbol.to_uppercase()).cloned()
    }
}

/// `OCD_SYMBOLS` ∪ every open tab's `interest`, in OANDA form.
#[derive(Clone)]
pub struct Interest {
    inner: Arc<Mutex<InterestInner>>,
    /// Bumped whenever the effective set may have changed. A `watch` channel
    /// rather than `Notify`: a change before the supervisor starts must not
    /// look like a change after it did.
    version: watch::Sender<u64>,
}

impl Default for Interest {
    fn default() -> Self {
        let (version, _) = watch::channel(0);
        Self {
            inner: Arc::new(Mutex::new(InterestInner::default())),
            version,
        }
    }
}

impl Interest {
    /// Raw terminal symbols; resolution happens on every `all()`, so a list
    /// that arrives after startup (the fetch retried) still picks them up.
    pub fn set_base(&self, instruments: impl IntoIterator<Item = String>) {
        {
            let mut inner = self.inner.lock().expect("interest lock");
            inner.base = instruments
                .into_iter()
                .map(|symbol| symbol.to_uppercase())
                .collect();
        }
        self.bump();
    }

    /// Add to the base set without dropping what is there: a venue's own
    /// default watchlist, so its feed streams before a tab asks (31.4).
    pub fn add_base(&self, instruments: impl IntoIterator<Item = String>) {
        {
            let mut inner = self.inner.lock().expect("interest lock");
            inner
                .base
                .extend(instruments.into_iter().map(|symbol| symbol.to_uppercase()));
        }
        self.bump();
    }

    /// Add only what the base set lacks, and tell the stream only when
    /// something was new. The paper desk asks on every tick for a converter
    /// (70.16), so a repeat must not restart every subscription.
    pub fn ensure_base(&self, instruments: impl IntoIterator<Item = String>) {
        let mut added = false;
        {
            let mut inner = self.inner.lock().expect("interest lock");
            for symbol in instruments {
                added |= inner.base.insert(symbol.to_uppercase());
            }
        }
        if added {
            self.bump();
        }
    }

    /// Teach the set an OANDA universe. Called once at startup, so a symbol
    /// such as `DE30EUR` maps to `DE30_EUR` instead of passing through and
    /// making OANDA reject the whole stream request.
    pub fn set_instruments(&self, instruments: &[oanda::Instrument]) {
        self.set_source_instruments(SourceId::Oanda, instruments);
    }

    /// Teach the set one venue's universe. OANDA answers to its bare names
    /// (`EURUSD`, `EUR_USD`, display name); crypto is reachable only by its
    /// terminal id, because `BTCUSDT` alone is both Binance and Bybit.
    pub fn set_source_instruments(&self, source: SourceId, instruments: &[oanda::Instrument]) {
        {
            let mut inner = self.inner.lock().expect("interest lock");
            for instrument in instruments {
                let id = if source == SourceId::Oanda {
                    // OANDA's terminal id drops the underscore (`EUR_USD` →
                    // `EURUSD`); its stream already speaks the native form.
                    oanda::from_instrument(&instrument.name)
                } else {
                    crate::source::VenueSymbol {
                        source,
                        symbol: instrument.name.clone(),
                    }
                    .format()
                };
                let known = Known {
                    source,
                    native: instrument.name.clone(),
                    id: id.clone(),
                    decimals: instrument.display_precision,
                };
                let mut keys = vec![id];
                if source == SourceId::Oanda {
                    keys.push(instrument.name.to_uppercase());
                    let display = instrument
                        .display_name
                        .replace(['/', ' '], "")
                        .to_uppercase();
                    if !display.is_empty() {
                        keys.push(display);
                    }
                }
                for key in keys {
                    inner.known.insert(key.to_uppercase(), known.clone());
                }
            }
            inner.loaded.insert(source);
            inner.lists.insert(source, instruments.to_vec());
        }
        self.bump();
    }

    /// The cached list of one venue, or `None` until its first fetch lands.
    pub fn cached_instruments(&self, source: SourceId) -> Option<Vec<oanda::Instrument>> {
        self.inner
            .lock()
            .expect("interest lock")
            .lists
            .get(&source)
            .cloned()
    }

    /// Whether any instrument list has landed. Kept for callers that only need
    /// *a* mapping; per-source work must use [`Interest::has_source`] (26.2).
    pub fn has_instruments(&self) -> bool {
        !self.inner.lock().expect("interest lock").known.is_empty()
    }

    /// Whether this venue's list has landed. A venue with an empty list is
    /// loaded too, so a waiter never hangs on it.
    pub fn has_source(&self, source: SourceId) -> bool {
        self.inner
            .lock()
            .expect("interest lock")
            .loaded
            .contains(&source)
    }

    /// The source and its native symbol for a terminal symbol, or `None` when
    /// the fetched lists do not contain it (no naming-rule guessing).
    pub fn source_of(&self, symbol: &str) -> Option<(SourceId, String)> {
        self.inner
            .lock()
            .expect("interest lock")
            .resolve(symbol)
            .map(|known| (known.source, known.native))
    }

    /// Source, native symbol and terminal id, in one resolution.
    pub fn entry(&self, symbol: &str) -> Option<(SourceId, String, String)> {
        self.inner
            .lock()
            .expect("interest lock")
            .resolve(symbol)
            .map(|known| (known.source, known.native, known.id))
    }

    /// The venue's spelling of a terminal symbol, or `None` when it is not
    /// tradable (not in a fetched list, or halted there).
    pub fn instrument(&self, symbol: &str) -> Option<String> {
        self.source_of(symbol).map(|(_, instrument)| instrument)
    }

    /// The terminal id for any accepted spelling; this is what ticks carry.
    pub fn id_of(&self, symbol: &str) -> Option<String> {
        self.inner
            .lock()
            .expect("interest lock")
            .resolve(symbol)
            .map(|known| known.id)
    }

    /// Price decimals for a symbol, from the instrument list.
    pub fn decimals(&self, symbol: &str) -> Option<u32> {
        self.inner
            .lock()
            .expect("interest lock")
            .resolve(symbol)
            .map(|known| known.decimals)
    }

    /// Reference-counted so one tab closing does not unsub the other.
    pub fn add(&self, instruments: &[String]) {
        {
            let mut inner = self.inner.lock().expect("interest lock");
            for symbol in instruments {
                match inner.resolve(symbol) {
                    Some(known) => {
                        *inner.clients.entry(known.id).or_default() += 1;
                    }
                    // A suspended listing (Binance `BREAK`, Bybit `Closed`) is
                    // not in the list, so it lands here too.
                    None => tracing::warn!(%symbol, "unknown or halted symbol ignored"),
                }
            }
        }
        self.bump();
    }

    pub fn remove(&self, instruments: &[String]) {
        {
            let mut inner = self.inner.lock().expect("interest lock");
            for symbol in instruments {
                let Some(key) = inner.resolve(symbol).map(|known| known.id) else {
                    continue;
                };
                match inner.clients.get_mut(&key) {
                    Some(count) if *count > 1 => *count -= 1,
                    _ => {
                        inner.clients.remove(&key);
                    }
                }
            }
        }
        self.bump();
    }

    /// Every wanted instrument, native spelling, across sources.
    pub fn all(&self) -> Vec<String> {
        let inner = self.inner.lock().expect("interest lock");
        let mut all = BTreeSet::new();
        for raw in &inner.base {
            if let Some(known) = inner.resolve(raw) {
                all.insert(known.native);
            }
        }
        for key in inner.clients.keys() {
            if let Some(known) = inner.resolve(key) {
                all.insert(known.native);
            }
        }
        all.into_iter().collect()
    }

    /// The wanted instruments of one source, native spelling. Each venue gets
    /// its own supervisor, so a Bybit outage cannot touch Binance's stream.
    pub fn all_for(&self, source: SourceId) -> Vec<String> {
        let inner = self.inner.lock().expect("interest lock");
        let mut all = BTreeSet::new();
        for raw in &inner.base {
            if let Some(known) = inner.resolve(raw) {
                if known.source == source {
                    all.insert(known.native);
                }
            }
        }
        for key in inner.clients.keys() {
            if let Some(known) = inner.resolve(key) {
                if known.source == source {
                    all.insert(known.native);
                }
            }
        }
        all.into_iter().collect()
    }

    /// Whether `OCD_SYMBOLS`/`OCD_CRYPTO_SYMBOLS` asked for this instrument
    /// (the M1 cache set).
    pub fn is_base(&self, symbol: &str) -> bool {
        let inner = self.inner.lock().expect("interest lock");
        let Some(known) = inner.resolve(symbol) else {
            return false;
        };
        inner
            .base
            .iter()
            .any(|raw| inner.resolve(raw).is_some_and(|base| base.id == known.id))
    }

    /// A receiver whose `changed()` fires only for later changes.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    fn bump(&self) {
        self.version.send_modify(|version| *version += 1);
    }
}

/// Keep one source's list fresh (26.7). A failed refresh leaves the cache
/// alone, so the last good list keeps serving until the venue answers again.
pub async fn refresh_instruments(
    source: &dyn MarketSource,
    interest: &Interest,
    every: Duration,
    retry: Duration,
) {
    let mut backoff = Backoff::new(retry, Duration::from_secs(60));
    loop {
        match source.instruments().await {
            Ok(instruments) => {
                interest.set_source_instruments(source.id(), &instruments);
                backoff.reset();
                tokio::time::sleep(every).await;
            }
            Err(error) => {
                let delay = backoff.delay();
                tracing::warn!(
                    source = source.id().venue(),
                    market = source.id().market(),
                    %error,
                    retry_in_secs = delay.as_secs(),
                    "instrument list refresh failed"
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
}

/// Fetch one source's instrument list until it succeeds, with capped backoff.
/// Until it lands `Interest` resolves nothing from that source, so no guessed
/// symbol reaches the venue (24.4).
pub async fn learn_instruments(
    source: &dyn MarketSource,
    interest: &Interest,
    base: Duration,
    cap: Duration,
) {
    let mut backoff = Backoff::new(base, cap);
    loop {
        match source.instruments().await {
            Ok(instruments) => {
                interest.set_source_instruments(source.id(), &instruments);
                return;
            }
            Err(error) => {
                let delay = backoff.delay();
                tracing::warn!(
                    source = source.id().venue(),
                    market = source.id().market(),
                    %error,
                    retry_in_secs = delay.as_secs(),
                    "instrument list unavailable"
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
}

// ── Stream source ─────────────────────────────────────────

pub trait PriceSource: Send + Sync + 'static {
    /// Which venue this stream belongs to: one supervisor per source.
    fn id(&self) -> SourceId;
    /// Shown in the reconnect warnings.
    fn name(&self) -> &'static str;
    fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>>;
    /// One wire line → a tick, or `None` for heartbeats and other chatter.
    fn parse(&self, line: &str) -> Option<Tick>;
    /// The row status for a failure no reconnect can cure, or `None` for the
    /// usual flapping socket. The supervisor reports it and stops instead of
    /// retrying forever (31.4).
    fn fatal(&self, _error: &str) -> Option<&'static str> {
        None
    }
    /// Change the live set on the open socket (50.9). `None` means the venue
    /// has no delta message: the supervisor reconnects with the new set.
    fn resubscribe(&self, _instruments: Vec<String>) -> Option<BoxFuture<Result<(), String>>> {
        None
    }
}

/// A stream request that waits this long for response headers is dead; the
/// supervisor reconnects instead of hanging on the old socket (24.7).
pub(crate) const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Real OANDA `/pricing/stream`.
pub struct OandaPricing {
    /// The client is rebuilt per dial: an HTTP/reqwest stream cannot re-route a
    /// client that was built before its proxy failed (66.4).
    route: crate::net::Route,
    base: String,
    token: String,
    account: String,
    /// How long the request may wait for response headers before a reconnect.
    connect_timeout: Duration,
}

impl OandaPricing {
    pub fn new(token: impl Into<String>, account: impl Into<String>, env: oanda::OandaEnv) -> Self {
        Self {
            route: crate::net::Route::direct(),
            base: env.stream_base_url().to_owned(),
            token: token.into(),
            account: account.into(),
            connect_timeout: STREAM_CONNECT_TIMEOUT,
        }
    }

    /// The stream leaves the way its REST client does: the row's proxy (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.route = route;
        self
    }

    pub fn from_env() -> Result<Self, oanda::OandaError> {
        let credentials = oanda::Credentials::from_env()?;
        Ok(Self::new(
            credentials.token(),
            credentials.account(),
            credentials.env(),
        ))
    }

    /// The same credentials as a REST client, so one source holds both.
    pub fn from_client(client: &oanda::OandaClient) -> Self {
        Self::new(client.token(), client.account(), client.env()).with_route(client.route().clone())
    }

    /// Tests point this at a local mock and shorten the header wait.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }
}

impl PriceSource for OandaPricing {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }

    fn name(&self) -> &'static str {
        "OANDA"
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        parse_line(line)
    }

    fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        let route = self.route.clone();
        let http = route.http(crate::net::ClientKind::Stream);
        let token = self.token.clone();
        let account = self.account.clone();
        let base = self.base.clone();
        let connect_timeout = self.connect_timeout;
        Box::pin(async move {
            let url = format!(
                "{base}/v3/accounts/{account}/pricing/stream?instruments={}",
                instruments.join(",")
            );
            // A TCP connect is not a stream: without this, a server that
            // accepts and never answers parks the supervisor forever (24.7).
            let response =
                tokio::time::timeout(connect_timeout, http.get(url).bearer_auth(token).send())
                    .await
                    .map_err(|_| {
                        // A proxy the stream never got through is a proxy
                        // failure, not a venue one (66.4).
                        if route.is_proxied() {
                            route.record("timeout");
                        }
                        format!("OANDA pricing stream: no headers within {connect_timeout:?}")
                    })?
                    .map_err(|error| {
                        // Only a hop failure says anything about the proxy; a
                        // decode or status error is the venue's business.
                        if route.is_proxied() {
                            if error.is_timeout() {
                                route.record("timeout");
                            } else if error.is_connect() {
                                route.record("connect");
                            }
                        }
                        error.to_string()
                    })?;
            if !response.status().is_success() {
                return Err(format!("OANDA pricing stream: {}", response.status()));
            }
            let (sender, receiver) = mpsc::channel(256);
            tokio::spawn(read_lines(response, sender));
            Ok(receiver)
        })
    }
}

/// A pricing message is a small JSON object; a stream that sends a megabyte
/// without a newline is not a price, and buffering it would grow forever.
const MAX_LINE_BYTES: usize = 64 * 1024;

async fn read_lines(mut response: reqwest::Response, sender: mpsc::Sender<Result<String, String>>) {
    let mut buffer = String::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                buffer.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(position) = buffer.find('\n') {
                    if position + 1 > MAX_LINE_BYTES {
                        let _ = sender
                            .send(Err("OANDA pricing stream: line too long".to_owned()))
                            .await;
                        return;
                    }
                    let line: String = buffer.drain(..=position).collect();
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if sender.send(Ok(line.to_owned())).await.is_err() {
                        return;
                    }
                }
                if buffer.len() > MAX_LINE_BYTES {
                    let _ = sender
                        .send(Err("OANDA pricing stream: line too long".to_owned()))
                        .await;
                    return;
                }
            }
            Ok(None) => break,
            Err(error) => {
                let _ = sender.send(Err(error.to_string())).await;
                break;
            }
        }
    }
}

// ── Line parsing ──────────────────────────────────────────

#[derive(Deserialize)]
struct StreamMessage {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    instrument: Option<String>,
    #[serde(default)]
    bids: Option<Vec<PriceSide>>,
    #[serde(default)]
    asks: Option<Vec<PriceSide>>,
}

#[derive(Deserialize)]
struct PriceSide {
    price: String,
}

/// `PRICE` lines become ticks; `HEARTBEAT` and anything unknown are ignored.
pub fn parse_line(line: &str) -> Option<Tick> {
    let message: StreamMessage = serde_json::from_str(line).ok()?;
    if message.kind != "PRICE" {
        return None;
    }
    let instrument = message.instrument?;
    let bid = message.bids?.first()?.price.parse::<f64>().ok()?;
    let ask = message.asks?.first()?.price.parse::<f64>().ok()?;
    if !(bid.is_finite() && ask.is_finite() && bid > 0.0 && ask > 0.0 && bid <= ask) {
        return None;
    }
    Some(Tick {
        instrument,
        bid,
        ask,
        ts: message
            .time
            .as_deref()
            .and_then(oanda::to_epoch_seconds)
            .unwrap_or_else(now_seconds),
    })
}

// ── Supervisor ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamEnd {
    /// Subscriptions changed; reconnect with the new set.
    SetChanged,
    /// The connection died or went silent; back off.
    Dropped(DropReason),
}

/// Why a stream ended, in the one vocabulary an operator greps for (28.3).
/// The diagnosis could not tell a venue close from our own heartbeat timeout,
/// so every reconnect now says which one it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropReason {
    /// No line within the heartbeat window.
    Heartbeat,
    /// The body ended (or a close frame arrived): the venue closed us.
    ServerClose,
    /// The stream task reported a transport error.
    Socket,
    /// `connect` failed before the stream opened.
    Connect,
}

impl DropReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Heartbeat => "heartbeat",
            Self::ServerClose => "server_close",
            Self::Socket => "socket",
            Self::Connect => "connect",
        }
    }
}

fn reset_backoff_when_healthy(backoff: &mut Backoff, lived: Duration, after: Duration) {
    if lived >= after {
        backoff.reset();
    }
}

/// Wait until interest stops changing for `quiet`.
async fn settle(changes: &mut watch::Receiver<u64>, quiet: Duration) {
    loop {
        tokio::select! {
            _ = tokio::time::sleep(quiet) => return,
            changed = changes.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Coalesce a burst of interest changes: reconnect only after this quiet gap.
const SETTLE: Duration = Duration::from_secs(2);
/// A stream that lived this long was healthy; the next failure starts at the
/// base delay again instead of inheriting a flapping connection's backoff.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);

pub struct Pricing {
    source: std::sync::Arc<dyn PriceSource>,
    state: AppState,
    heartbeat: Duration,
    backoff: Backoff,
    settle: Duration,
    healthy_after: Duration,
    /// The registry row behind this feed, when it came from one: a fatal
    /// failure writes its status here.
    row: Option<String>,
}

impl Pricing {
    pub fn new(
        source: std::sync::Arc<dyn PriceSource>,
        state: AppState,
        heartbeat: Duration,
        backoff: Backoff,
    ) -> Self {
        Self {
            source,
            state,
            heartbeat,
            backoff,
            settle: SETTLE,
            healthy_after: HEALTHY_AFTER,
            row: None,
        }
    }

    /// Report a fatal failure on this registry row.
    pub fn with_row(mut self, row: Option<String>) -> Self {
        self.row = row;
        self
    }

    /// Test knobs: the production defaults are 2 s and 60 s.
    pub fn with_settle(mut self, settle: Duration) -> Self {
        self.settle = settle;
        self
    }

    pub fn with_healthy_after(mut self, healthy_after: Duration) -> Self {
        self.healthy_after = healthy_after;
        self
    }

    pub async fn run(mut self) {
        let interest = self.state.interest();
        let source_id = self.source.id();
        let mut changes = interest.watch();
        loop {
            let mut instruments = interest.all_for(source_id);
            if instruments.is_empty() {
                self.state.set_state(source_id, LinkState::Down);
                let _ = changes.changed().await;
                continue;
            }

            // The proxy may have failed on an earlier attempt; a successful
            // dial clears the map and must clear the row's `proxy_error` too
            // (66.4). Read before `connect`: the dial itself clears the entry.
            let was_failing = self
                .row
                .as_deref()
                .and_then(|row| self.state.proxy_health().class(row));
            match self.source.connect(instruments.clone()).await {
                Ok(mut feed) => {
                    // The ops signal that a venue really streamed, not just
                    // that it was configured: `docker logs` shows this line
                    // and the `/ws` state follows from it.
                    tracing::info!(
                        source = self.source.name(),
                        venue = source_id.venue(),
                        market = source_id.market(),
                        instruments = instruments.len(),
                        "pricing stream connected"
                    );
                    self.state.set_state(source_id, LinkState::Connected);
                    if let Some(row) = self.row.as_deref() {
                        match self.state.proxy_health().class(row) {
                            // The fallback carried this connection: the feed is
                            // up, the proxy is still broken, and the row keeps
                            // saying so (66.4).
                            Some(class) => {
                                crate::sources::report_proxy_failure(
                                    &self.state.pool,
                                    crate::users::resolve_owner_id(&self.state.pool)
                                        .await
                                        .unwrap_or(0),
                                    row,
                                    &class,
                                )
                                .await;
                            }
                            None if was_failing.is_some() => {
                                crate::sources::report_status(
                                    &self.state.pool,
                                    crate::users::resolve_owner_id(&self.state.pool)
                                        .await
                                        .unwrap_or(0),
                                    row,
                                    "ok",
                                )
                                .await;
                            }
                            None => {}
                        }
                    }
                    let opened = Instant::now();
                    let end = self
                        .consume(&mut feed, &mut changes, &mut instruments)
                        .await;
                    reset_backoff_when_healthy(
                        &mut self.backoff,
                        opened.elapsed(),
                        self.healthy_after,
                    );
                    let lived = opened.elapsed();
                    if end == StreamEnd::SetChanged {
                        // A symbol was added or removed: wait for the burst to
                        // finish, then reconnect with the new set. The stream
                        // itself was fine, so no backoff.
                        tracing::info!(
                            source = self.source.name(),
                            venue = source_id.venue(),
                            market = source_id.market(),
                            reason = "set_change",
                            since_connect_secs = lived.as_secs(),
                            "pricing stream reconnected for a new set"
                        );
                        self.state.set_state(source_id, LinkState::Reconnecting);
                        settle(&mut changes, self.settle).await;
                        continue;
                    }
                    if let StreamEnd::Dropped(reason) = end {
                        tracing::warn!(
                            source = self.source.name(),
                            venue = source_id.venue(),
                            market = source_id.market(),
                            reason = reason.as_str(),
                            since_connect_secs = lived.as_secs(),
                            "pricing stream dropped"
                        );
                    }
                }
                Err(error) => {
                    // A credential the venue refused is a fact about the
                    // venue: it must beat any proxy class left on the row.
                    if let Some(status) = self.source.fatal(&error) {
                        if let Some(row) = self.row.as_deref() {
                            crate::sources::report_status(
                                &self.state.pool,
                                crate::users::resolve_owner_id(&self.state.pool)
                                    .await
                                    .unwrap_or(0),
                                row,
                                status,
                            )
                            .await;
                        }
                        self.state.set_state(source_id, LinkState::Down);
                        return;
                    }
                    let proxy = self
                        .row
                        .as_deref()
                        .and_then(|row| self.state.proxy_health().class(row));
                    tracing::warn!(
                        source = self.source.name(),
                        venue = source_id.venue(),
                        market = source_id.market(),
                        reason = DropReason::Connect.as_str(),
                        since_connect_secs = 0,
                        proxy = proxy.as_deref().unwrap_or("-"),
                        %error,
                        "pricing stream dropped"
                    );
                    if let (Some(row), Some(class)) = (self.row.as_deref(), proxy.as_deref()) {
                        crate::sources::report_proxy_failure(
                            &self.state.pool,
                            crate::users::resolve_owner_id(&self.state.pool)
                                .await
                                .unwrap_or(0),
                            row,
                            class,
                        )
                        .await;
                    }
                }
            }

            self.state.set_state(source_id, LinkState::Reconnecting);
            let delay = self.backoff.delay();
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = changes.changed() => {}
            }
        }
    }

    /// Native stream name → terminal id, falling back to the native name for
    /// anything the list does not know yet.
    fn identify(&self, native: &str) -> String {
        if let Some(id) = self.state.interest().id_of(native) {
            return id;
        }
        crate::source::VenueSymbol {
            source: self.source.id(),
            symbol: native.to_owned(),
        }
        .format()
    }

    async fn consume(
        &self,
        feed: &mut LineFeed,
        changes: &mut watch::Receiver<u64>,
        current: &mut Vec<String>,
    ) -> StreamEnd {
        loop {
            tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        return StreamEnd::Dropped(DropReason::Socket);
                    }
                    let next = self.state.interest().all_for(self.source.id());
                    // A refcount update can leave the effective set untouched;
                    // reconnecting then would churn the shared stream.
                    if next == *current {
                        continue;
                    }
                    // 50.9: a venue that speaks a delta stays on its socket.
                    let Some(future) = self.source.resubscribe(next.clone()) else {
                        return StreamEnd::SetChanged;
                    };
                    if let Err(error) = future.await {
                        tracing::warn!(source = self.source.name(), %error, "pricing stream resubscribe failed");
                        return StreamEnd::SetChanged;
                    }
                    *current = next;
                    tracing::info!(
                        source = self.source.name(),
                        venue = self.source.id().venue(),
                        market = self.source.id().market(),
                        instruments = current.len(),
                        "pricing stream re-subscribed for a new set"
                    );
                }
                line = tokio::time::timeout(self.heartbeat, feed.recv()) => match line {
                    Ok(Some(Ok(line))) => {
                        if let Some(tick) = self.source.parse(&line) {
                            // The row id when this feed came from one (53.5):
                            // two cTrader accounts share `ctrader:EURUSD`.
                            self.state.record_tick(
                                self.row.as_deref().unwrap_or(self.source.id().venue()),
                            );
                            // Ticks carry the terminal id; native names are
                            // not unique across venues (`BTCUSDT`).
                            self.state.announce(ServerEvent::Tick {
                                instrument: self.identify(&tick.instrument),
                                bid: tick.bid,
                                ask: tick.ask,
                                ts: tick.ts,
                            });
                        }
                    }
                    Ok(Some(Err(error))) => {
                        tracing::warn!(source = self.source.name(), %error, "pricing stream error");
                        return StreamEnd::Dropped(DropReason::Socket);
                    }
                    Ok(None) => return StreamEnd::Dropped(DropReason::ServerClose),
                    Err(_) => return StreamEnd::Dropped(DropReason::Heartbeat),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, time::Duration};

    use tokio::{sync::broadcast, time::timeout};

    use super::*;

    #[test]
    fn backoff_doubles_and_stops_at_the_cap() {
        let mut backoff = Backoff::new(Duration::from_millis(100), Duration::from_millis(800));
        let delays: Vec<u64> = (0..5).map(|_| backoff.delay().as_millis() as u64).collect();
        assert_eq!(delays, [100, 200, 400, 800, 800]);
        backoff.reset();
        assert_eq!(backoff.delay(), Duration::from_millis(100));
    }

    #[test]
    fn the_pricing_stream_uses_the_stream_host() {
        // The REST host answers 404 for `/pricing/stream`, so the supervisor
        // would reconnect forever without ever seeing a tick.
        let source = OandaPricing::new("token", "account", oanda::OandaEnv::Practice);
        assert_eq!(source.base, "https://stream-fxpractice.oanda.com");
    }

    #[test]
    fn parses_price_lines_and_ignores_heartbeats() {
        let price = r#"{"type":"PRICE","time":"2024-01-01T00:00:00.123456789Z","instrument":"EUR_USD","bids":[{"price":"1.10000"}],"asks":[{"price":"1.10020"}]}"#;
        assert_eq!(
            parse_line(price),
            Some(Tick {
                instrument: "EUR_USD".to_owned(),
                bid: 1.1,
                ask: 1.1002,
                ts: 1_704_067_200,
            })
        );
        assert_eq!(
            parse_line(r#"{"type":"HEARTBEAT","time":"2024-01-01T00:00:00Z"}"#),
            None
        );
    }

    #[test]
    fn a_tick_must_be_finite_positive_and_uncrossed() {
        for (bid, ask) in [
            ("NaN", "1.2"),
            ("1.2", "inf"),
            ("0", "1.2"),
            ("1.2", "0"),
            ("1.3", "1.2"),
        ] {
            let line = format!(
                r#"{{"type":"PRICE","instrument":"EUR_USD","bids":[{{"price":"{bid}"}}],"asks":[{{"price":"{ask}"}}]}}"#
            );
            assert_eq!(parse_line(&line), None, "bid={bid} ask={ask}");
        }
    }

    #[test]
    fn interest_unions_the_base_and_every_tab() {
        let interest = Interest::default();
        interest.set_instruments(&[
            instrument("EUR_USD", "EUR/USD"),
            instrument("XAU_USD", "Gold/USD"),
        ]);
        interest.set_base(["EUR_USD".to_owned()]);
        interest.add(&["XAUUSD".to_owned(), "eurusd".to_owned()]);
        interest.add(&["EURUSD".to_owned()]);
        assert_eq!(interest.all(), ["EUR_USD", "XAU_USD"]);

        interest.remove(&["EURUSD".to_owned()]);
        assert_eq!(interest.all(), ["EUR_USD", "XAU_USD"]);
        interest.remove(&["EURUSD".to_owned()]);
        assert_eq!(interest.all(), ["EUR_USD", "XAU_USD"]);
        interest.remove(&["XAUUSD".to_owned()]);
        assert_eq!(interest.all(), ["EUR_USD"]);
    }

    fn instrument(name: &str, display_name: &str) -> oanda::Instrument {
        oanda::Instrument {
            market_hours: None,
            name: name.to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: display_name.to_owned(),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.05,
        }
    }

    #[test]
    fn without_the_instrument_list_nothing_resolves() {
        let interest = Interest::default();
        interest.set_base(["EURUSD".to_owned()]);
        // No list yet: a guess could be rejected by OANDA as a whole request.
        assert!(interest.all().is_empty());
        assert_eq!(interest.instrument("EURUSD"), None);

        // The retried fetch arrives: the base stored at startup resolves.
        interest.set_instruments(&[instrument("EUR_USD", "EUR/USD")]);
        assert_eq!(interest.all(), ["EUR_USD"]);
    }

    #[test]
    fn the_resolver_reports_the_source_and_the_native_symbol() {
        let interest = Interest::default();
        assert_eq!(interest.source_of("EURUSD"), None);
        interest.set_instruments(&[instrument("EUR_USD", "EUR/USD")]);
        assert_eq!(
            interest.source_of("eurusd"),
            Some((crate::source::SourceId::Oanda, "EUR_USD".to_owned()))
        );
    }

    #[tokio::test]
    async fn unknown_symbols_never_reach_the_stream() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.interest().set_instruments(&[
            instrument("EUR_USD", "EUR/USD"),
            instrument("DE30_EUR", "Germany 40"),
        ]);
        state.interest().set_base(["EURUSD".to_owned()]);
        state
            .interest()
            .add(&["DE30EUR".to_owned(), "WTICOUSD".to_owned()]);

        assert_eq!(state.interest().all(), ["DE30_EUR", "EUR_USD"]);

        let mut events = state.subscribe();
        let (source, _first, _second) = fake();
        let calls = source.calls.clone();
        let running = tokio::spawn(
            Pricing::new(
                std::sync::Arc::new(source),
                state,
                Duration::from_millis(200),
                Backoff::new(Duration::from_millis(1), Duration::from_millis(5)),
            )
            .run(),
        );

        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        assert_eq!(calls.lock().expect("calls")[0], ["DE30_EUR", "EUR_USD"]);
        running.abort();
    }

    #[test]
    fn backoff_resets_only_after_a_healthy_stream() {
        let mut backoff = Backoff::new(Duration::from_millis(100), Duration::from_millis(800));
        let _ = backoff.delay();
        let _ = backoff.delay();

        reset_backoff_when_healthy(
            &mut backoff,
            Duration::from_secs(59),
            Duration::from_secs(60),
        );
        assert_eq!(backoff.delay(), Duration::from_millis(400));

        reset_backoff_when_healthy(
            &mut backoff,
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        assert_eq!(backoff.delay(), Duration::from_millis(100));
    }

    #[tokio::test]
    async fn an_interest_change_that_leaves_the_set_alone_keeps_the_stream() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.interest().set_instruments(&[
            instrument("EUR_USD", "EUR/USD"),
            instrument("XAU_USD", "Gold/USD"),
        ]);
        state.interest().set_base(["EUR_USD".to_owned()]);
        let mut events = state.subscribe();
        let (source, _first, _second) = fake();
        let calls = source.calls.clone();

        let running = tokio::spawn(
            Pricing::new(
                std::sync::Arc::new(source),
                state.clone(),
                Duration::from_millis(200),
                Backoff::new(Duration::from_millis(1), Duration::from_millis(5)),
            )
            .with_settle(Duration::from_millis(5))
            .run(),
        );

        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        // The second tab opens and closes the same symbol: the set is unchanged.
        state.interest().add(&["EURUSD".to_owned()]);
        state.interest().remove(&["EURUSD".to_owned()]);
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(calls.lock().expect("calls").len(), 1);
        running.abort();
    }

    #[tokio::test]
    async fn a_changed_set_reconnects_once_after_the_burst() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.interest().set_instruments(&[
            instrument("EUR_USD", "EUR/USD"),
            instrument("XAU_USD", "Gold/USD"),
        ]);
        state.interest().set_base(["EUR_USD".to_owned()]);
        let mut events = state.subscribe();
        let (source, _first, _second) = fake();
        let calls = source.calls.clone();

        let running = tokio::spawn(
            Pricing::new(
                std::sync::Arc::new(source),
                state.clone(),
                Duration::from_millis(200),
                Backoff::new(Duration::from_millis(1), Duration::from_millis(5)),
            )
            .with_settle(Duration::from_millis(20))
            .run(),
        );

        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        // A burst: the real change plus a refcount blip that cancels out.
        state.interest().add(&["XAUUSD".to_owned()]);
        state.interest().add(&["EURUSD".to_owned()]);
        state.interest().remove(&["EURUSD".to_owned()]);

        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        let calls = calls.lock().expect("calls");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1], ["EUR_USD", "XAU_USD"]);
        drop(calls);
        running.abort();
    }

    // A fake stream lets the reconnect loop be tested without OANDA.
    struct FakeSource {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        feeds: Arc<Mutex<VecDeque<LineFeed>>>,
    }

    impl PriceSource for FakeSource {
        fn id(&self) -> SourceId {
            SourceId::Oanda
        }

        fn name(&self) -> &'static str {
            "fake"
        }

        fn parse(&self, line: &str) -> Option<Tick> {
            parse_line(line)
        }

        fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
            let calls = self.calls.clone();
            let feeds = self.feeds.clone();
            Box::pin(async move {
                calls.lock().expect("calls").push(instruments);
                feeds
                    .lock()
                    .expect("feeds")
                    .pop_front()
                    .ok_or_else(|| "no more fake streams".to_owned())
            })
        }
    }

    type FeedSender = mpsc::Sender<Result<String, String>>;

    fn fake() -> (FakeSource, FeedSender, FeedSender) {
        let (first_sender, first_feed) = mpsc::channel(8);
        let (second_sender, second_feed) = mpsc::channel(8);
        let source = FakeSource {
            calls: Arc::new(Mutex::new(Vec::new())),
            feeds: Arc::new(Mutex::new(VecDeque::from([first_feed, second_feed]))),
        };
        (source, first_sender, second_sender)
    }

    async fn next_matching(
        events: &mut broadcast::Receiver<ServerEvent>,
        mut predicate: impl FnMut(&ServerEvent) -> bool,
    ) -> ServerEvent {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .expect("event in time")
                .expect("channel open");
            if predicate(&event) {
                return event;
            }
        }
    }

    #[tokio::test]
    async fn reconnects_with_the_same_instruments_after_the_stream_drops() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state
            .interest()
            .set_instruments(&[instrument("EUR_USD", "EUR/USD")]);
        state.interest().set_base(["EUR_USD".to_owned()]);
        let mut events = state.subscribe();
        let mut bus = state.ticks().subscribe();
        let ticks = state.ticks().clone();
        let watched = state.clone();
        let (source, first, _second) = fake();
        let calls = source.calls.clone();

        let running = tokio::spawn(
            Pricing::new(
                std::sync::Arc::new(source),
                state,
                Duration::from_millis(200),
                Backoff::new(Duration::from_millis(1), Duration::from_millis(5)),
            )
            .run(),
        );

        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        first
            .send(Ok(r#"{"type":"PRICE","time":"2024-01-01T00:00:00Z","instrument":"EUR_USD","bids":[{"price":"1.1"}],"asks":[{"price":"1.2"}]}"#.to_owned()))
            .await
            .expect("tick");
        timeout(Duration::from_secs(2), async {
            while bus.changed().await.is_ok() {
                if ticks.latest("EURUSD").is_some() {
                    return;
                }
            }
        })
        .await
        .expect("tick in time");
        assert_eq!(ticks.latest("EURUSD").expect("tick").bid, 1.1);
        // 53.5 — OANDA ticks are bare (`EURUSD`), so the clock is keyed by the
        // venue, not by splitting the instrument.
        assert!(watched.last_tick("oanda").is_some());

        // Dropping the sender closes the feed, as a dropped connection would.
        drop(first);
        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Reconnecting
                    })
            )
        })
        .await;
        next_matching(&mut events, |event| {
            matches!(
                event,
                ServerEvent::State { sources }
                    if sources.iter().any(|(id, state)| {
                        *id == SourceId::Oanda && *state == LinkState::Connected
                    })
            )
        })
        .await;

        let calls = calls.lock().expect("calls");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], ["EUR_USD"]);
        assert_eq!(calls[0], calls[1]);
        running.abort();
    }

    /// Collects `tracing` output so a drop can be asserted.
    #[derive(Clone, Default)]
    struct Logs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Logs {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("logs")).into_owned()
        }
    }

    impl std::io::Write for Logs {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("logs").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
        type Writer = Logs;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    async fn dropped_log(logs: &Logs) -> String {
        loop {
            let text = logs.text();
            if text.contains("pricing stream dropped") {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_dropped_stream_logs_its_reason_and_age() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state
            .interest()
            .set_instruments(&[instrument("EUR_USD", "EUR/USD")]);
        state.interest().set_base(["EUR_USD".to_owned()]);

        let logs = Logs::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let mut events = state.subscribe();
        let (source, first, _second) = fake();

        // Same task as the subscriber: `set_default` is thread-local, and the
        // supervisor must run where the log is collected.
        let watched = async {
            next_matching(&mut events, |event| {
                matches!(
                    event,
                    ServerEvent::State { sources }
                        if sources.iter().any(|(id, state)| {
                            *id == SourceId::Oanda && *state == LinkState::Connected
                        })
                )
            })
            .await;
            // A dropped upstream feed: the line has to name the cause and how
            // long the connection had lived (28.3).
            drop(first);
            dropped_log(&logs).await
        };

        let text = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                _ = Pricing::new(
                    std::sync::Arc::new(source),
                    state,
                    Duration::from_millis(200),
                    Backoff::new(Duration::from_millis(1), Duration::from_millis(5)),
                )
                .run() => panic!("the supervisor must keep retrying"),
                text = watched => text,
            }
        })
        .await
        .expect("a drop is logged");

        assert!(
            text.contains("reason=\"server_close\""),
            "the reason class is missing: {text}"
        );
        assert!(
            text.contains("source=\"fake\""),
            "the source is missing: {text}"
        );
        assert!(
            text.contains("since_connect_secs="),
            "the connection age is missing: {text}"
        );
    }
}
