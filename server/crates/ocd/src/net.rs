//! 66.2 — the one place that builds an outbound connection.
//!
//! Every HTTP client, WebSocket dial and raw socket in `ocd` starts here, so a
//! proxy is a setting rather than a code change. The factory takes the source
//! or account id and reads that row's `proxy_id`:
//!
//! - `NULL` — the global default ([`SETTINGS_KEY`], seeded once from
//!   `ALL_PROXY`/`NO_PROXY`);
//! - [`DIRECT`] — no proxy, whatever the default says;
//! - a proxy id — that profile.
//!
//! A profile that is named but gone is **not** a reason to go direct: for a
//! trading feed a silent change of exit address is a risk of its own, so a
//! broken route fails instead.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Deserialize;
use sqlx::SqlitePool;
use tokio::net::TcpStream;
use tokio_tungstenite::{client_async, client_async_tls_with_config, Connector};

use crate::{
    proxies::{Failure, Kind, Profile},
    AppState,
};

/// A row's `proxy_id` that means "no proxy", not "ask the default".
pub const DIRECT: &str = "direct";
/// The kv row holding the global default and the `NO_PROXY` seed.
pub const SETTINGS_KEY: &str = "oc_proxy";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The socket a venue keeps open and the kind of client it wants.
pub type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    /// Bounded request/response: fail in seconds instead of hanging a handler.
    Rest,
    /// A response body that never ends: only the connect is bounded.
    Stream,
}

/// Per-row memory of the last proxy failure (66.4): the class of the error,
/// keyed by source or account id. In memory only — a restart is a fresh start,
/// and a failing proxy is retried on the next dial anyway.
#[derive(Default)]
pub struct ProxyHealth {
    failures: Mutex<HashMap<String, String>>,
}

impl ProxyHealth {
    /// The class of the failure recorded for `row`, if any.
    pub fn class(&self, row: &str) -> Option<String> {
        self.failures
            .lock()
            .expect("proxy health lock")
            .get(row)
            .cloned()
    }

    pub fn note(&self, row: &str, class: &str) {
        self.failures
            .lock()
            .expect("proxy health lock")
            .insert(row.to_owned(), class.to_owned());
    }

    pub fn clear(&self, row: &str) {
        self.failures.lock().expect("proxy health lock").remove(row);
    }
}

/// Where a call goes. Built by [`route`]; `Debug` never shows the password.
#[derive(Clone)]
pub struct Route {
    proxy: Option<Profile>,
    /// Why a named profile is unusable. The route then fails rather than
    /// connecting directly.
    broken: Option<String>,
    no_proxy: String,
    /// 66.4: where a tunnel failure is recorded, the row it belongs to, and
    /// whether that row allows a direct fallback.
    health: Option<Arc<ProxyHealth>>,
    row: Option<String>,
    fallback: bool,
}

impl fmt::Debug for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.proxy, &self.broken) {
            (_, Some(reason)) => write!(f, "Route::broken({reason})"),
            (None, None) => f.write_str("Route::direct"),
            (Some(profile), None) => write!(
                f,
                "Route::proxy({}://{}:{})",
                profile.kind.as_str(),
                profile.host,
                profile.port
            ),
        }
    }
}

impl Route {
    pub fn direct() -> Self {
        Self {
            proxy: None,
            broken: None,
            no_proxy: String::new(),
            health: None,
            row: None,
            fallback: false,
        }
    }

    pub fn proxied(profile: Profile, no_proxy: impl Into<String>) -> Self {
        Self {
            proxy: Some(profile),
            broken: None,
            no_proxy: no_proxy.into(),
            health: None,
            row: None,
            fallback: false,
        }
    }

    /// A profile the owner chose that no longer exists. Every call fails.
    pub fn broken(reason: impl Into<String>) -> Self {
        Self {
            proxy: None,
            broken: Some(reason.into()),
            no_proxy: String::new(),
            health: None,
            row: None,
            fallback: false,
        }
    }

    /// Bind the route to a registry row: a failed tunnel is recorded there and,
    /// when the row allows it, the call falls back to a direct connection with
    /// a log line saying so (66.4).
    pub fn watching(
        mut self,
        health: Arc<ProxyHealth>,
        row: impl Into<String>,
        fallback: bool,
    ) -> Self {
        self.health = Some(health);
        self.row = Some(row.into());
        self.fallback = fallback;
        self
    }

    pub fn is_proxied(&self) -> bool {
        self.proxy.is_some()
    }

    /// Does this row allow a direct dial when its proxy fails (66.4)?
    pub fn allows_fallback(&self) -> bool {
        self.fallback
    }

    /// Record a failure the caller classified itself (a reqwest stream dial,
    /// where the error never passes through `open`). No-op without a row.
    pub fn record(&self, class: &str) {
        self.note(class);
    }

    /// The reqwest client every REST or streaming HTTP call uses.
    pub fn http(&self, kind: ClientKind) -> reqwest::Client {
        self.http_as(kind, None)
    }

    /// The same, with a `User-Agent` a venue insists on (the calendar).
    pub fn http_as(&self, kind: ClientKind, agent: Option<&str>) -> reqwest::Client {
        let mut builder = reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT);
        if let Some(agent) = agent {
            builder = builder.user_agent(agent);
        }
        if kind == ClientKind::Rest {
            builder = builder.timeout(REQUEST_TIMEOUT);
        }
        // reqwest otherwise reads `ALL_PROXY`/`HTTP_PROXY` at every build, so a
        // `direct` row would still take the environment. The stored value is the
        // only source of truth.
        builder = builder.no_proxy();
        if let Some(reason) = &self.broken {
            // Never a direct connection when the owner asked for a proxy: the
            // reserved `.invalid` name has no address, so every call fails at
            // the proxy hop with a message naming the reason.
            return unreachable(builder, reason);
        }
        // 66.4: the fallback is a per-row decision and the socket path already
        // recorded the class; a client built after that goes direct.
        if self.fallback && self.failure().is_some() {
            return builder.build().expect("http client");
        }
        if let Some(profile) = &self.proxy {
            let url = profile.url();
            let mut proxy = match reqwest::Proxy::all(&url) {
                Ok(proxy) => proxy,
                Err(error) => {
                    // A stored host the parser rejects must fail the call, not
                    // panic the handler (and not fall back to direct).
                    return unreachable(
                        builder,
                        &format!("the profile's URL is unusable: {error}"),
                    );
                }
            };
            if let Some(no_proxy) = reqwest::NoProxy::from_string(&self.no_proxy) {
                proxy = proxy.no_proxy(Some(no_proxy));
            }
            builder = builder.proxy(proxy);
        }
        builder.build().expect("http client")
    }

    /// A TCP connection to `host:port`, tunnelled through the proxy when one
    /// is selected. This is what a WebSocket or a raw TLS feed dials.
    pub async fn open(&self, host: &str, port: u16) -> Result<TcpStream, Failure> {
        if let Some(reason) = &self.broken {
            self.note("proxy");
            return Err(Failure {
                class: "proxy",
                message: reason.clone(),
            });
        }
        match &self.proxy {
            Some(profile) if !self.bypasses(host) => {
                match crate::proxies::open(profile, host, port).await {
                    Ok(stream) => {
                        self.pool();
                        Ok(stream)
                    }
                    Err(failure) => {
                        self.note(failure.class);
                        if self.fallback {
                            tracing::warn!(
                                row = self.row.as_deref().unwrap_or("-"),
                                class = failure.class,
                                %host,
                                port,
                                "the proxy failed; falling back to a direct connection (this row allows it)"
                            );
                            direct(host, port).await
                        } else {
                            Err(failure)
                        }
                    }
                }
            }
            _ => {
                // A row that is set to direct (or this host is in `NO_PROXY`)
                // has no proxy hop to fail: whatever was recorded earlier is
                // over, or the row would keep saying `proxy_error` forever.
                self.pool();
                direct(host, port).await
            }
        }
    }

    fn note(&self, class: &str) {
        let (Some(health), Some(row)) = (&self.health, &self.row) else {
            return;
        };
        health.note(row, class);
    }

    fn pool(&self) {
        let (Some(health), Some(row)) = (&self.health, &self.row) else {
            return;
        };
        health.clear(row);
    }

    /// The class of the last failure recorded for this route's row, if any.
    fn failure(&self) -> Option<String> {
        let (Some(health), Some(row)) = (&self.health, &self.row) else {
            return None;
        };
        health.class(row)
    }

    /// A WebSocket, tunnelled and then wrapped in TLS for `wss`, with the
    /// certificate checked against the real host rather than the proxy.
    pub async fn websocket(&self, url: &str) -> Result<Socket, String> {
        self.websocket_with(url, None).await
    }

    /// The same dial with `connector` replacing the default trust roots. The
    /// tests serve a certificate no public CA signed; a venue that pins its own
    /// CA would ship one here. TLS still starts **on the tunnelled socket**, and
    /// the name is still the URL's host, never the proxy's (66.3).
    pub async fn websocket_with(
        &self,
        url: &str,
        connector: Option<Connector>,
    ) -> Result<Socket, String> {
        let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
        // Never echo the URL: its userinfo or query may carry a credential.
        let host = parsed
            .host_str()
            .ok_or_else(|| format!("the {} URL has no host", parsed.scheme()))?
            .to_owned();
        let port = parsed
            .port_or_known_default()
            .ok_or_else(|| format!("the {} URL has no port", parsed.scheme()))?;
        // `open` owns the route: direct, a NO_PROXY bypass, the tunnel or a
        // broken route. A direct dial with a custom connector keeps it too.
        let stream = self
            .open(&host, port)
            .await
            .map_err(|failure| failure.message)?;
        // Only the handshake is bounded. The socket lives until either side
        // closes it and the heartbeat watchdog covers silence after it.
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            Self::upgrade(url, stream, parsed.scheme(), connector),
        )
        .await
        .map_err(|_| "the TLS/WebSocket handshake did not finish in time".to_owned())?
    }

    async fn upgrade(
        url: &str,
        stream: TcpStream,
        scheme: &str,
        connector: Option<Connector>,
    ) -> Result<Socket, String> {
        if scheme == "wss" {
            let (socket, _) = client_async_tls_with_config(url, stream, None, connector)
                .await
                .map_err(|error| error.to_string())?;
            return Ok(socket);
        }
        let (socket, _) = client_async(url, tokio_tungstenite::MaybeTlsStream::Plain(stream))
            .await
            .map_err(|error| error.to_string())?;
        Ok(socket)
    }

    /// `NO_PROXY` names are a host suffix match, the way curl reads them.
    fn bypasses(&self, host: &str) -> bool {
        let host = host.trim_start_matches('.').to_ascii_lowercase();
        self.no_proxy
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .any(|entry| {
                if entry == "*" {
                    return true;
                }
                let entry = entry
                    .trim_start_matches('*')
                    .trim_start_matches('.')
                    .to_ascii_lowercase();
                // Compose files write `host:port`; the port is not part of the
                // name, and a proxied socket has no reason to care about it.
                let entry = match entry.rsplit_once(':') {
                    Some((name, port)) if port.parse::<u16>().is_ok() => name.to_owned(),
                    _ => entry,
                };
                host == entry || host.ends_with(&format!(".{entry}"))
            })
    }
}

/// Every call through this client fails at a hop with no address, so a route
/// that has no usable profile never silently goes direct.
fn unreachable(builder: reqwest::ClientBuilder, why: &str) -> reqwest::Client {
    tracing::warn!(%why, "a proxied call has no usable profile");
    builder
        .proxy(reqwest::Proxy::all("http://proxy.invalid:1").expect("a reserved proxy URL"))
        .build()
        .expect("http client")
}

/// A direct TCP connect, bounded like every other outbound call.
async fn direct(host: &str, port: u16) -> Result<TcpStream, Failure> {
    let address = format!("{host}:{port}");
    match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&address)).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(error)) => Err(Failure {
            class: "connect",
            message: format!("cannot reach {address}: {error}"),
        }),
        Err(_) => Err(Failure {
            class: "timeout",
            message: format!(
                "no answer from {address} in {} s",
                CONNECT_TIMEOUT.as_secs()
            ),
        }),
    }
}

/// The global default and the `NO_PROXY` seed, as the settings screen sees it.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    /// A proxy id or [`DIRECT`]; empty means direct.
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub no_proxy: String,
}

/// A stored value that cannot be read is an error, not "no default": falling
/// back to a direct connection on a corrupt row is the silent exit change the
/// route exists to prevent.
pub async fn defaults(state: &AppState) -> Result<Defaults, String> {
    match crate::kv::get_value(&state.pool, None, SETTINGS_KEY).await {
        Ok(Some(value)) => serde_json::from_str(&value).map_err(|error| error.to_string()),
        Ok(None) => Ok(Defaults::default()),
        Err(error) => Err(error.to_string()),
    }
}

/// The route a call for `row` (a source or account id) takes. `None` is the
/// global default — a notifier, the calendar, the heartbeat.
pub async fn route(state: &AppState, row: Option<&str>) -> Route {
    let defaults = match defaults(state).await {
        Ok(defaults) => defaults,
        Err(error) => {
            tracing::warn!(%error, "the global proxy setting is unreadable");
            return Route::broken("the global proxy setting (kv oc_proxy) is unreadable");
        }
    };
    let (chosen, fallback, row_user) = match row {
        Some(id) => match attached(&state.pool, id).await {
            Ok(Some((choice, fallback, user_id))) => (choice, fallback, user_id),
            Ok(None) => (Some(defaults.default.clone()), false, None),
            Err(error) => {
                // An unreadable column is not "no choice": guessing could move
                // the feed to another exit address.
                tracing::warn!(%error, "a row's proxy column is unreadable");
                return Route::broken("the row's proxy column (proxy_id) is unreadable");
            }
        },
        None => (Some(defaults.default.clone()), false, None),
    };
    let chosen = chosen.unwrap_or_else(|| defaults.default.clone());
    // The row's user loads its own proxy; a global route loads the owner's.
    let route_user = match row_user {
        Some(id) => Some(id),
        None => crate::users::resolve_owner_id(&state.pool).await,
    };
    let route = if is_direct(&chosen) {
        Route::direct()
    } else {
        match route_user {
            Some(user_id) => match load(state, user_id, &chosen).await {
                Some(profile) => Route::proxied(profile, defaults.no_proxy.clone()),
                None => Route::broken(format!(
                    "the proxy {chosen:?} this row points at no longer exists"
                )),
            },
            None => Route::broken(format!(
                "the proxy {chosen:?} this row points at no longer exists"
            )),
        }
    };
    // Every row-bound route reports into the 66.4 status map; a global route
    // (heartbeat, calendar) has no row to show.
    let health = state.proxy_health();
    let route = match row {
        Some(id) => route.watching(health.clone(), id, fallback),
        None => route,
    };
    // The owner moved this row to a direct route: nothing is failing at a
    // proxy hop any more, so a recorded class must not outlive the choice.
    if let (Some(id), false) = (row, route.is_proxied() || route.broken.is_some()) {
        health.clear(id);
    }
    route
}

/// A stored choice that means "no proxy": the empty string or `direct`, in any
/// case. The writer normalises both, but a hand-edited row must not become a
/// lookup for a profile named `Direct`.
fn is_direct(choice: &str) -> bool {
    let choice = choice.trim();
    choice.is_empty() || choice.eq_ignore_ascii_case(DIRECT)
}

/// The proxy names a settings page needs, read once for a whole list.
pub struct Labels {
    default: String,
    names: HashMap<String, String>,
    unreadable: bool,
}

/// Read the global default and every profile name in two queries.
pub async fn labels(state: &AppState) -> Labels {
    let (default, unreadable) = match defaults(state).await {
        Ok(defaults) => (defaults.default, false),
        Err(_) => (String::new(), true),
    };
    let names = match crate::users::resolve_owner_id(&state.pool).await {
        Some(owner_id) => crate::proxies::rows(&state.pool, owner_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.id, format!("{} ({})", row.name, row.kind)))
            .collect(),
        None => HashMap::new(),
    };
    Labels {
        default,
        names,
        unreadable,
    }
}

/// How a row leaves, for the Sources page (66.4): a label a human reads and
/// the id of the profile it actually uses (`None` for a direct route).
pub fn describe(labels: &Labels, proxy_id: Option<&str>) -> (String, Option<String>) {
    if labels.unreadable {
        return ("Unreadable proxy setting".to_owned(), None);
    }
    let (chosen, global) = match proxy_id {
        // Both the route and this label read a stored `""` as "direct".
        Some("") => (String::new(), false),
        Some(choice) => (choice.trim().to_owned(), false),
        None => (labels.default.clone(), true),
    };
    if is_direct(&chosen) {
        return (
            if global {
                "Direct (global default)".to_owned()
            } else {
                "Direct".to_owned()
            },
            None,
        );
    }
    match labels.names.get(&chosen) {
        Some(name) => (
            if global {
                format!("Global default — {name}")
            } else {
                name.clone()
            },
            Some(chosen),
        ),
        None => (format!("Missing proxy — {chosen}"), Some(chosen)),
    }
}

/// The route settings of a source or an account: the proxy choice (`None`
/// takes the default) and whether that row allows a direct fallback. `None`
/// overall means the id names no row.
async fn attached(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<(Option<String>, bool, Option<i64>)>, sqlx::Error> {
    // The row's own user_id travels back (69.3): the proxy loaded for it must
    // be that user's, never the configured owner's by accident.
    for query in [
        "SELECT proxy_id, fallback_direct, user_id FROM sources WHERE id = ?",
        "SELECT proxy_id, fallback_direct, user_id FROM accounts WHERE id = ?",
    ] {
        let row: Option<(Option<String>, i64, Option<i64>)> =
            sqlx::query_as(query).bind(id).fetch_optional(pool).await?;
        if let Some(row) = row {
            return Ok(Some((row.0, row.1 != 0, row.2)));
        }
    }
    Ok(None)
}

/// One profile with its password read from the store. The value never leaves
/// this struct: `Profile`'s `Debug` redacts it.
async fn load(state: &AppState, user_id: i64, id: &str) -> Option<Profile> {
    let row = match crate::proxies::one(&state.pool, user_id, id).await {
        Ok(Some(row)) => row,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(%error, "a proxy row is unreadable");
            return None;
        }
    };
    let kind = Kind::parse(&row.kind)?;
    let password = match (row.password_ref.as_deref(), state.secrets()) {
        (Some(reference), Some(store)) => store
            .get(row.user_id, reference)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        _ => String::new(),
    };
    Some(Profile {
        kind,
        host: row.host,
        port: row.port,
        username: row.username,
        password,
    })
}

/// Read `ALL_PROXY`/`NO_PROXY` once, as every other first-run seed does.
pub async fn seed(state: &AppState) {
    crate::proxies::seed_from_env(state).await;
}

/// The message half of a failed dial: `AsyncRead` callers want a `String`.
pub fn reason(failure: Failure) -> String {
    failure.message
}

/// The factory's client for a unit test that needs a failed request without a
/// configured route; kept here because 66.2 allows `reqwest::Client` only in
/// this file.
#[cfg(test)]
pub(crate) fn test_client() -> reqwest::Client {
    reqwest::Client::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxied(no_proxy: &str) -> Route {
        Route::proxied(
            Profile {
                kind: Kind::Http,
                host: "127.0.0.1".to_owned(),
                port: 8080,
                username: String::new(),
                password: String::new(),
            },
            no_proxy,
        )
    }

    /// `Route::open` formats `host:port` by hand, so an IPv6 literal must keep
    /// the brackets `Url` gives it, or the address has too many colons.
    #[test]
    fn an_ipv6_host_stays_addressable() {
        let url = reqwest::Url::parse("ws://[::1]:9000/x").expect("url");
        assert_eq!(url.host_str(), Some("[::1]"));
        assert_eq!(
            format!(
                "{}:{}",
                url.host_str().expect("host"),
                url.port().expect("port")
            ),
            "[::1]:9000"
        );
    }

    /// A stored `""` is a direct route everywhere: the feed must not exit one
    /// way and the Sources page claim another.
    #[test]
    fn an_empty_proxy_id_is_direct_in_the_label_too() {
        let labels = Labels {
            default: "pxy-1".to_owned(),
            names: HashMap::from([("pxy-1".to_owned(), "box (socks5h)".to_owned())]),
            unreadable: false,
        };
        assert_eq!(describe(&labels, Some("")), ("Direct".to_owned(), None));
        assert_eq!(
            describe(&labels, None),
            (
                "Global default — box (socks5h)".to_owned(),
                Some("pxy-1".to_owned())
            )
        );
        assert_eq!(
            describe(&labels, Some("gone")),
            ("Missing proxy — gone".to_owned(), Some("gone".to_owned()))
        );
    }

    /// `NO_PROXY` is the suffix rule curl uses, not a substring: a lookalike
    /// host must still take the proxy.
    #[test]
    fn no_proxy_matches_suffixes_not_substrings() {
        let route = proxied("example.com, 127.0.0.1, *.corp");
        assert!(route.bypasses("example.com"));
        assert!(route.bypasses("api.example.com"));
        assert!(route.bypasses("127.0.0.1"));
        assert!(route.bypasses("box.corp"));
        assert!(proxied("*").bypasses("anything.example"));
        assert!(!proxied("example.com").bypasses("evilexample.com"));
        assert!(!proxied("127.0.0.1").bypasses("127.0.0.10"));
        assert!(proxied("localhost:8080").bypasses("localhost"));
    }
}
