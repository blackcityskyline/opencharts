//! Shared plumbing for the crypto venues (docs/ROADMAP.md → 70.31).

use crate::{net::Route, source::SourceId};

pub use oc_core::venue::decimals;
pub(crate) use oc_core::venue::{
    crypto_instrument, crypto_symbols, kline, label, number, VenueFuture,
};

/// One venue's REST client/source: base URL, proxy route and shared GET.
#[derive(Clone)]
pub struct RestClient<M> {
    http: reqwest::Client,
    base: String,
    pub(crate) route: Route,
    pub(crate) source: SourceId,
    pub(crate) market: M,
}

impl<M> RestClient<M> {
    pub(crate) fn new(market: M, source: SourceId, base: &str) -> Self {
        Self {
            http: Route::direct().http(crate::net::ClientKind::Rest),
            base: base.to_owned(),
            route: Route::direct(),
            source,
            market,
        }
    }

    /// Where this client leaves from (66.2).
    pub fn with_route(mut self, route: Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self.route = route;
        self
    }

    /// Tests point this at a mock instead of the real host.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    pub(crate) async fn get(&self, path: &str) -> Result<String, String> {
        let label = self.source.venue();
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .map_err(|error| format!("{label}: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("{label} {status}: {body}"));
        }
        response
            .text()
            .await
            .map_err(|error| format!("{label}: {error}"))
    }
}
