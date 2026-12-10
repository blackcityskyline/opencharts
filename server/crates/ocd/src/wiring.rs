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

use serde_json::{Map, Value};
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
}

impl Wired {
    pub fn id(&self) -> SourceId {
        self.stream.id()
    }
}

/// The REST client for the configured OANDA credentials, if any. Kept apart
/// from [`build_sources`] because the candles task needs the client itself.
pub fn oanda_client(config: &Config) -> Option<OandaClient> {
    config.oanda.as_ref().map(|credentials| {
        OandaClient::new(
            credentials.token(),
            credentials.account(),
            credentials.env(),
        )
    })
}

/// One concrete source as both seams.
fn wire<T: MarketSource + PriceSource>(source: Arc<T>) -> Wired {
    Wired {
        market: source.clone(),
        stream: source,
    }
}

/// OANDA first (only with a token), then the four crypto markets. A venue that
/// answers nothing leaves the others alone; the supervisor and the list fetch
/// both report it.
pub fn build_sources(config: &Config) -> Vec<Wired> {
    let mut wired = Vec::new();
    if let Some(client) = oanda_client(config) {
        let source = Arc::new(crate::source::OandaSource::new(client));
        wired.push(Wired {
            market: source.clone(),
            stream: source,
        });
    }
    wired.push(wire(Arc::new(crate::binance::BinanceSource::spot())));
    wired.push(wire(Arc::new(crate::binance::BinanceSource::perp())));
    wired.push(wire(Arc::new(crate::bybit::BybitSource::spot())));
    wired.push(wire(Arc::new(crate::bybit::BybitSource::linear())));
    wired
}

/// The sources one registry row runs, built from its decrypted fields. A venue
/// with two markets (spot and perpetual) is two sources: they stream and page
/// independently.
pub fn sources_for(kind: &str, fields: Option<&Map<String, Value>>) -> Vec<Wired> {
    match kind {
        "oanda" => oanda_client_from_fields(fields)
            .map(|client| vec![wire(Arc::new(crate::source::OandaSource::new(client)))])
            .unwrap_or_default(),
        "binance" => vec![
            wire(Arc::new(crate::binance::BinanceSource::spot())),
            wire(Arc::new(crate::binance::BinanceSource::perp())),
        ],
        "bybit" => vec![
            wire(Arc::new(crate::bybit::BybitSource::spot())),
            wire(Arc::new(crate::bybit::BybitSource::linear())),
        ],
        // A kind with no feed yet (ctrader waits for 31.2–31.4) is a row the
        // settings screen can hold; it starts nothing.
        _ => Vec::new(),
    }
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

/// How often `main` asks the registry whether the feed set changed.
pub const POLL: Duration = Duration::from_secs(5);

/// The running feed tasks, rebuilt whole when the enabled rows change. A
/// rebuild is rare (a settings edit), so aborting every task and starting fresh
/// is simpler than diffing — and it is what a changed token needs anyway.
pub struct Feeds {
    handles: Vec<JoinHandle<()>>,
    fingerprint: Vec<String>,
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
        }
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
        let all = crate::sources::rows(state.reader())
            .await
            .unwrap_or_default();
        let fingerprint: Vec<String> = all
            .iter()
            .filter(|row| row.enabled)
            .map(|row| {
                format!(
                    "{}:{}:{}:{}:{}",
                    row.id,
                    row.kind,
                    row.environment,
                    row.secret_id.as_deref().unwrap_or("-"),
                    row.id
                )
            })
            .collect();
        let fingerprint = match (all.is_empty(), fingerprint.is_empty()) {
            (true, _) => vec!["env".to_owned()],
            (false, true) => vec!["<all disabled>".to_owned()],
            (false, false) => fingerprint,
        };
        if fingerprint == self.fingerprint {
            return self.installed(state);
        }
        self.fingerprint = fingerprint;

        for handle in self.handles.drain(..) {
            handle.abort();
        }

        let enabled: Vec<SourceRow> = all.iter().filter(|row| row.enabled).cloned().collect();
        let (wired, oanda) = match all.is_empty() {
            true => (build_sources(config), oanda_client_from(&config.oanda)),
            false => self.wired_from(state, &enabled).await,
        };

        let markets: Vec<Arc<dyn MarketSource>> =
            wired.iter().map(|wired| wired.market.clone()).collect();
        state.replace_sources(markets);
        if let Some(client) = oanda {
            state.set_oanda(client);
        }

        for wired in &wired {
            let market = wired.market.clone();
            let interest = state.interest();
            self.handles.push(tokio::spawn(async move {
                crate::pricing::refresh_instruments(
                    market.as_ref(),
                    &interest,
                    Duration::from_secs(600),
                    Duration::from_secs(1),
                )
                .await;
            }));
            let supervisor = Pricing::new(
                wired.stream.clone(),
                state.clone(),
                Duration::from_secs(30),
                Backoff::new(Duration::from_secs(1), Duration::from_secs(60)),
            );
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
            if row.kind == "oanda" {
                oanda = oanda_client_from_fields(fields.as_ref());
            }
            wired.extend(sources_for(&row.kind, fields.as_ref()));
        }
        (wired, oanda)
    }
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
            calendar: true,
            oanda,
        }
    }

    fn ids(config: &Config) -> Vec<&'static str> {
        build_sources(config)
            .iter()
            .map(|wired| wired.id().venue())
            .collect()
    }

    #[test]
    fn oanda_is_the_first_stream_when_it_is_configured() {
        let credentials =
            crate::oanda::Credentials::new("token", "account", crate::oanda::OandaEnv::Practice);
        let wired = build_sources(&config(Some(credentials)));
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
        let wired = build_sources(&config(None));
        assert_eq!(wired.len(), 4);
        assert!(wired.iter().all(|wired| wired.id() != SourceId::Oanda));
    }
}
