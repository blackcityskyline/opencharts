//! Startup wiring: the sources the process runs (docs/ROADMAP.md → 26.1).
//!
//! One place decides which venues exist, so "registered for REST" and "spawned
//! for the stream" can never drift apart again — that drift left the OANDA
//! supervisor unspawned after 25.8 and FX ticks and FX alerts dead on the box.
//!
//! Since 50.4 the list comes from the source registry, not from the
//! environment: `Feeds::poll` rebuilds it whenever the enabled rows change, so
//! adding, re-keying or deleting a source in the settings screen takes effect
//! without a server restart.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Map, Value};
use tokio::task::JoinHandle;

use crate::{
    config::Config,
    oanda::OandaClient,
    pricing::{Backoff, PriceSource, Pricing},
    source::{MarketSource, SourceId},
    sources::SourceRow,
    AppState,
};

/// One venue, seen through both seams: REST (`/api/symbols`, `/api/candles`)
/// and the live stream (one supervisor per source).
pub struct Wired {
    pub market: Arc<dyn MarketSource>,
    pub stream: Arc<dyn PriceSource>,
    /// The registry row behind this venue, when it came from one: the feed
    /// writes its status there (`ok`, `auth failed`, `unreachable`).
    pub row: Option<String>,
}

impl Wired {
    pub fn id(&self) -> SourceId {
        self.stream.id()
    }
}

/// The REST client for the configured OANDA credentials, if any. Kept apart
/// from [`build_sources`] because the candles task needs the client itself.
/// `route` is the global default: an environment-only setup has no source row
/// to name one (66.2).
pub fn oanda_client(config: &Config, route: &crate::net::Route) -> Option<OandaClient> {
    config.oanda.as_ref().map(|credentials| {
        OandaClient::new(
            credentials.token(),
            credentials.account(),
            credentials.env(),
        )
        .with_route(route.clone())
    })
}

/// One concrete source as both seams.
fn wire<T: MarketSource + PriceSource>(source: Arc<T>) -> Wired {
    Wired {
        market: source.clone(),
        stream: source,
        row: None,
    }
}

/// OANDA first (only with a token), then the four crypto markets. A venue that
/// answers nothing leaves the others alone; the supervisor and the list fetch
/// both report it.
pub fn build_sources(config: &Config, route: &crate::net::Route) -> Vec<Wired> {
    let mut wired = Vec::new();
    if let Some(client) = oanda_client(config, route) {
        let source = Arc::new(crate::source::OandaSource::new(client));
        wired.push(Wired {
            market: source.clone(),
            stream: source,
            row: None,
        });
    }
    wired.push(wire(Arc::new(
        crate::binance::BinanceSource::spot().with_route(route.clone()),
    )));
    wired.push(wire(Arc::new(
        crate::binance::BinanceSource::perp().with_route(route.clone()),
    )));
    wired.push(wire(Arc::new(
        crate::bybit::BybitSource::spot().with_route(route.clone()),
    )));
    wired.push(wire(Arc::new(
        crate::bybit::BybitSource::linear().with_route(route.clone()),
    )));
    wired
}

/// The sources one registry row runs, built from its decrypted fields, with
/// every REST client pointed at `base` instead of the venue — the seam the
/// fake-server tests use. A venue with two markets (spot and perpetual) is two
/// sources: they stream and page independently.
pub fn sources_for_at(
    kind: &str,
    fields: Option<&Map<String, Value>>,
    base: Option<&str>,
    route: &crate::net::Route,
) -> Vec<Wired> {
    match kind {
        "oanda" => oanda_client_from_fields(fields)
            .map(|client| match base {
                Some(base) => client.with_base(base),
                None => client,
            })
            .map(|client| client.with_route(route.clone()))
            .map(|client| vec![wire(Arc::new(crate::source::OandaSource::new(client)))])
            .unwrap_or_default(),
        "binance" => vec![
            wire(Arc::new(
                crate::binance::BinanceSource::spot().with_route(route.clone()),
            )),
            wire(Arc::new(
                crate::binance::BinanceSource::perp().with_route(route.clone()),
            )),
        ],
        "bybit" => vec![
            wire(Arc::new(
                crate::bybit::BybitSource::spot().with_route(route.clone()),
            )),
            wire(Arc::new(
                crate::bybit::BybitSource::linear().with_route(route.clone()),
            )),
        ],
        // A kind with no feed yet is a row the settings screen can hold; it
        // starts nothing. cTrader needs the registry row and its state (the
        // token saver, the environment's URL), so `wired_from` builds it.
        _ => Vec::new(),
    }
}

/// The cTrader source one registry row runs. The environment lives in the row,
/// not among the fields, and a refreshed token is written back into the same
/// row, so a restart keeps it (31.2).
async fn ctrader_wired(
    state: &AppState,
    row: &SourceRow,
    fields: Option<&Map<String, Value>>,
    route: &crate::net::Route,
) -> Vec<Wired> {
    let Some(fields) = fields else {
        return Vec::new();
    };
    let mut fields = fields.clone();
    fields.insert("environment".to_owned(), json!(row.environment));
    let credentials = match crate::ctrader::Credentials::from_fields(&fields) {
        Ok(credentials) => credentials,
        Err(error) => {
            tracing::warn!(source = %row.label, %error, "the cTrader row has no usable credential");
            return Vec::new();
        }
    };
    let url = state.ctrader_url(credentials.environment);
    let save = crate::sources::token_saver(state.clone(), row.user_id.unwrap_or(0), row.id.clone());
    let source = Arc::new(
        crate::ctrader::CtraderSource::new(credentials, url)
            .with_save(save)
            .with_route(route.clone()),
    );
    vec![Wired {
        market: source.clone(),
        stream: source,
        row: None,
    }]
}

/// The OANDA client one row's fields describe. `None` when the row has no
/// token: a half-filled row must not build a client that answers 401 forever.
pub fn oanda_client_from_fields(fields: Option<&Map<String, Value>>) -> Option<OandaClient> {
    let text = |key: &str| {
        fields
            .and_then(|fields| fields.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    let token = text("token");
    let account = text("account");
    if token.is_empty() || account.is_empty() {
        return None;
    }
    let credentials =
        crate::oanda::Credentials::new(token, account, crate::oanda::OandaEnv::Practice);
    Some(OandaClient::new(
        credentials.token(),
        credentials.account(),
        credentials.env(),
    ))
}

/// The symbols a row streams when its own list is empty (50.9): the env list
/// for OANDA and crypto, the venue's five for cTrader.
fn defaults_for(kind: &str, config: &Config) -> Vec<String> {
    match kind {
        "oanda" => config.symbols.clone(),
        "binance" | "bybit" => config.crypto_symbols.clone(),
        "ctrader" => crate::ctrader::default_watchlist(),
        _ => Vec::new(),
    }
}

/// How often `main` asks the registry whether the feed set changed.
pub const POLL: Duration = Duration::from_secs(5);

/// The running feed tasks, rebuilt whole when the enabled rows change. A
/// rebuild is rare (a settings edit), so aborting every task and starting fresh
/// is simpler than diffing — and it is what a changed token needs anyway.
pub struct Feeds {
    handles: Vec<JoinHandle<()>>,
    fingerprint: Vec<String>,
    /// The base set the last poll installed, so a quiet poll writes nothing.
    base: Vec<String>,
    /// Test seam: the REST host every built client talks to.
    oanda_base: Option<String>,
}

impl Default for Feeds {
    fn default() -> Self {
        Self::new()
    }
}

impl Feeds {
    pub fn new() -> Self {
        Self {
            handles: Vec::new(),
            fingerprint: vec!["<never polled>".to_owned()],
            base: Vec::new(),
            oanda_base: None,
        }
    }

    /// Point the built OANDA clients at a local mock (tests only).
    pub fn with_oanda_base(mut self, base: impl Into<String>) -> Self {
        self.oanda_base = Some(base.into());
        self
    }

    /// The venues the last poll started.
    pub fn running(&self) -> usize {
        self.handles.len()
    }

    /// One poll: rebuild every feed when the enabled rows changed, otherwise
    /// do nothing. Returns the sources now installed.
    ///
    /// With no rows at all the environment is still the source of venues (a
    /// first start before the import, or a deployment without a master key);
    /// rows that exist but are disabled are respected and start nothing.
    pub async fn poll(&mut self, state: &AppState, config: &Config) -> Vec<SourceId> {
        let all = match crate::users::resolve_owner_id(state.reader()).await {
            Some(owner_id) => match crate::sources::rows(state.reader(), owner_id).await {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::warn!(%error, "reading source rows failed; keeping the running feeds");
                    return self.installed(state);
                }
            },
            None => Vec::new(),
        };
        let enabled: Vec<SourceRow> = all.iter().filter(|row| row.enabled).cloned().collect();
        // 50.9: the base set is the enabled rows' own lists, or the kind's
        // defaults when a list is empty. Recomputing it every poll is what
        // lets a symbols-only edit reach a running feed without a rebuild:
        // the supervisor sees the new set and resubscribes in place.
        let base: Vec<String> = match all.is_empty() {
            true => config
                .symbols
                .iter()
                .chain(config.crypto_symbols.iter())
                .cloned()
                .collect(),
            false => enabled
                .iter()
                .flat_map(|row| match row.symbols.is_empty() {
                    true => defaults_for(&row.kind, config),
                    false => row.symbols.clone(),
                })
                .collect(),
        };
        if base != self.base {
            state.interest().set_base(base.clone());
            self.base = base;
        }
        let fingerprint: Vec<String> = all
            .iter()
            .filter(|row| row.enabled)
            .map(|row| {
                format!(
                    "{}:{}:{}:{}:{}:{}",
                    row.id,
                    row.kind,
                    row.environment,
                    row.secret_id.as_deref().unwrap_or("-"),
                    row.proxy_id.as_deref().unwrap_or("-"),
                    row.fallback_direct
                )
            })
            .collect();
        let fingerprint = match (all.is_empty(), fingerprint.is_empty()) {
            (true, _) => vec!["env".to_owned()],
            (false, true) => vec!["<all disabled>".to_owned()],
            (false, false) => fingerprint,
        };
        // 54.2: the browser run drives the real router against a fixed market
        // and no network. The fixture replaces the venue list wholesale, so a
        // stray row in the data directory cannot start a real socket.
        let fingerprint = match crate::fixture::enabled() {
            true => vec!["fixture".to_owned()],
            false => fingerprint,
        };
        if fingerprint == self.fingerprint {
            return self.installed(state);
        }
        self.fingerprint = fingerprint;

        for handle in self.handles.drain(..) {
            handle.abort();
        }

        let (wired, oanda) = match (crate::fixture::enabled(), all.is_empty()) {
            (true, _) => {
                let source: Arc<dyn MarketSource> = Arc::new(crate::fixture::FixtureSource::new());
                let stream: Arc<dyn PriceSource> = Arc::new(crate::fixture::FixtureSource::new());
                (
                    vec![Wired {
                        market: source,
                        stream,
                        row: None,
                    }],
                    None,
                )
            }
            (false, true) => {
                // No registry rows: the environment's venues take the global
                // default, which is the only route they have (66.2).
                let global = crate::net::route(state, None).await;
                (
                    build_sources(config, &global),
                    oanda_client_from(&config.oanda).map(|client| client.with_route(global)),
                )
            }
            (false, false) => self.wired_from(state, &enabled).await,
        };

        let markets: Vec<Arc<dyn MarketSource>> =
            wired.iter().map(|wired| wired.market.clone()).collect();
        state.replace_sources(markets);
        match oanda {
            Some(client) => {
                let client = match self.oanda_base.as_deref() {
                    Some(base) => client.with_base(base),
                    None => client,
                };
                state.set_oanda(client);
            }
            None => state.clear_oanda(),
        }

        let owner_id = crate::users::resolve_owner_id(&state.pool)
            .await
            .unwrap_or(0);
        for wired in &wired {
            let market = wired.market.clone();
            let interest = state.interest();
            let status = wired
                .row
                .clone()
                .map(|row| (state.pool.clone(), owner_id, row));
            self.handles.push(tokio::spawn(refresh_and_report(
                market,
                interest,
                status,
                state.proxy_health(),
            )));
            let supervisor = Pricing::new(
                wired.stream.clone(),
                state.clone(),
                Duration::from_secs(30),
                Backoff::new(Duration::from_secs(1), Duration::from_secs(60)),
            )
            .with_row(wired.row.clone());
            self.handles.push(tokio::spawn(supervisor.run()));
        }
        // The candle cache (`candles::spawn`) is started once by `main`: it
        // backfills a long history and keeps the client it was given until the
        // process restarts. ponytail: a re-keyed OANDA token reaches the proxy
        // routes at once and the cache after a restart; rebuild the task if that
        // ever matters.
        state.sources().iter().map(|source| source.id()).collect()
    }

    /// The venues the current handles serve. Read from the state, not the rows:
    /// a rebuild is what installs a source, so the two always agree.
    fn installed(&self, state: &AppState) -> Vec<SourceId> {
        state.sources().iter().map(|source| source.id()).collect()
    }

    async fn wired_from(
        &self,
        state: &AppState,
        rows: &[SourceRow],
    ) -> (Vec<Wired>, Option<OandaClient>) {
        let mut wired = Vec::new();
        let mut oanda = None;
        for row in rows {
            let fields = match crate::sources::credential(state, row).await {
                Ok(fields) => fields,
                Err(error) => {
                    tracing::warn!(
                        source = %row.label,
                        kind = %row.kind,
                        %error,
                        "a source row cannot start its feed"
                    );
                    continue;
                }
            };
            let route = crate::net::route(state, Some(&row.id)).await;
            if row.kind == "oanda" {
                oanda = oanda_client_from_fields(fields.as_ref())
                    .map(|client| client.with_route(route.clone()));
            }
            if row.kind == "ctrader" {
                wired.extend(ctrader_wired(state, row, fields.as_ref(), &route).await);
            }
            for source in sources_for_at(
                &row.kind,
                fields.as_ref(),
                self.oanda_base.as_deref(),
                &route,
            ) {
                wired.push(Wired {
                    row: Some(row.id.clone()),
                    ..source
                });
            }
        }
        (wired, oanda)
    }
}

/// Instruments on a loop, with the registry row kept honest (50.5).
///
/// A credential the venue refuses cannot be fixed by waiting: the row says
/// `auth failed` and the loop ends, so a wrong key never becomes a retry storm.
/// The next poll (a changed row) starts it again. Anything else is transient and
/// backs off exactly as `pricing::refresh_instruments` does.
async fn refresh_and_report(
    source: Arc<dyn MarketSource>,
    interest: crate::pricing::Interest,
    status: Option<(sqlx::SqlitePool, i64, String)>,
    health: Arc<crate::net::ProxyHealth>,
) {
    let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
    loop {
        match source.instruments().await {
            Ok(instruments) => {
                interest.set_source_instruments(source.id(), &instruments);
                backoff.reset();
                if let Some((pool, owner, row)) = status.as_ref() {
                    // A row running on its direct fallback still has a broken
                    // proxy: the success is not proof the route recovered
                    // (66.4).
                    match health.class(row) {
                        Some(class) => {
                            crate::sources::report_proxy_failure(pool, *owner, row, &class).await
                        }
                        None => crate::sources::report_status(pool, *owner, row, "ok").await,
                    }
                }
                tokio::time::sleep(Duration::from_secs(600)).await;
            }
            Err(error) => {
                let refused = is_auth_failure(&error);
                let fatal = crate::sources::fatal_status(&error);
                if let Some((pool, owner, row)) = status.as_ref() {
                    if fatal.is_some() || refused {
                        crate::sources::report_status(
                            pool,
                            *owner,
                            row,
                            fatal.unwrap_or("auth failed"),
                        )
                        .await;
                    } else {
                        // A dial the proxy refused is not a venue fault: the
                        // row says `proxy_error` and the class (66.4).
                        match health.class(row) {
                            Some(class) => {
                                crate::sources::report_proxy_failure(pool, *owner, row, &class)
                                    .await
                            }
                            None => {
                                crate::sources::report_status(pool, *owner, row, "unreachable")
                                    .await
                            }
                        }
                    }
                }
                tracing::warn!(
                    source = source.id().venue(),
                    market = source.id().market(),
                    %error,
                    "instrument list refresh failed"
                );
                if refused || fatal.is_some() {
                    return;
                }
                tokio::time::sleep(backoff.delay()).await;
            }
        }
    }
}

/// A credential the venue refused: `OANDA 401 Unauthorized`, `cTrader
/// CH_ACCESS_TOKEN_INVALID`. Waiting cannot fix it.
fn is_auth_failure(message: &str) -> bool {
    [" 401", " 403", "AUTH"]
        .iter()
        .any(|code| message.contains(code))
}

fn oanda_client_from(credentials: &Option<crate::oanda::Credentials>) -> Option<OandaClient> {
    credentials.as_ref().map(|credentials| {
        OandaClient::new(
            credentials.token(),
            credentials.account(),
            credentials.env(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(oanda: Option<crate::oanda::Credentials>) -> Config {
        Config {
            bind: "0.0.0.0:8787".to_owned(),
            db: "/data/ocd.sqlite".into(),
            password: "secret".to_owned(),
            symbols: Vec::new(),
            crypto_symbols: Vec::new(),
            sessions: oc_core::sessions::Sessions::defaults(),
            master_key: None,
            trading_idle_secs: 900,
            conversion_ttl_secs: 120,
            calendar: true,
            oanda,
        }
    }

    fn ids(config: &Config) -> Vec<&'static str> {
        build_sources(config, &crate::net::Route::direct())
            .iter()
            .map(|wired| wired.id().venue())
            .collect()
    }

    #[test]
    fn oanda_is_the_first_stream_when_it_is_configured() {
        let credentials =
            crate::oanda::Credentials::new("token", "account", crate::oanda::OandaEnv::Practice);
        let wired = build_sources(&config(Some(credentials)), &crate::net::Route::direct());
        assert_eq!(wired.len(), 5);
        assert_eq!(wired[0].id(), SourceId::Oanda);
        assert_eq!(
            ids(&config(Some(crate::oanda::Credentials::new(
                "t",
                "a",
                crate::oanda::OandaEnv::Practice
            )))),
            ["oanda", "binance", "binance", "bybit", "bybit"]
        );
    }

    #[test]
    fn without_a_token_the_crypto_venues_are_still_there() {
        let wired = build_sources(&config(None), &crate::net::Route::direct());
        assert_eq!(wired.len(), 4);
        assert!(wired.iter().all(|wired| wired.id() != SourceId::Oanda));
    }
}
