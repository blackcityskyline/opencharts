//! Liveness (docs/ROADMAP.md → 53.5).
//!
//! Two independent tasks, both driven by `oc_watch` in the kv store so the
//! Settings screen owns the configuration:
//!
//! - **heartbeat**: once a minute, GET the URL the owner set (healthchecks.io
//!   or any dead-man's-switch). Empty means off. A dead endpoint is a log line
//!   and nothing more: the task is separate from every request path.
//! - **source outage**: every few seconds, compare each enabled source's newest
//!   tick with `sourceTimeoutSeconds` (default 120). One message when it goes
//!   silent and one when ticks are back — not one per poll.
//!
//! The tick clock is in memory (`AppState::last_tick`), written by the pricing
//! feed under its registry row id; a restart starts it again, which is the
//! honest behaviour for a liveness check.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde::Deserialize;

use crate::{notifier::Notification, AppState};

/// The kv row the Settings screen writes: `{"heartbeatUrl": "...",
/// "sourceTimeoutSeconds": 120, "conversionTtlSeconds": 120}`.
pub const SETTINGS_KEY: &str = "oc_watch";
pub const DEFAULT_TIMEOUT_SECONDS: i64 = 120;
/// Default cap for one script source (ROADMAP 73.1): 200 KB.
pub const DEFAULT_SCRIPT_MAX_BYTES: usize = 200 * 1024;
/// How many newest versions a script keeps unless named or applied.
pub const DEFAULT_SCRIPT_MAX_VERSIONS: usize = 50;
/// Server script alerts per user and across the box (73.13).
pub const DEFAULT_SCRIPT_ARMED_PER_USER: usize = 20;
pub const DEFAULT_SCRIPT_ARMED_TOTAL: usize = 100;
pub const HEARTBEAT_SECONDS: u64 = 60;
const POLL_SECONDS: u64 = 5;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Empty means the dead-man's-switch is off.
    #[serde(default)]
    pub heartbeat_url: String,
    /// `None` or non-positive means [`DEFAULT_TIMEOUT_SECONDS`].
    #[serde(default)]
    pub source_timeout_seconds: Option<i64>,
    /// `None` or non-positive means the server's `OCD_CONVERSION_TTL_SECS`
    /// default (70.23).
    #[serde(default)]
    pub conversion_ttl_seconds: Option<i64>,
    /// Per-source script size cap in bytes (73.1); default 200 KB.
    #[serde(default)]
    pub script_max_bytes: Option<i64>,
    /// Newest versions kept per script (73.1); default 50. Named and applied
    /// versions survive pruning regardless.
    #[serde(default)]
    pub script_max_versions: Option<i64>,
    /// Maximum server-armed scripts per user (73.13); default 20.
    #[serde(default, alias = "scriptArmPerUser")]
    pub script_armed_per_user: Option<i64>,
    /// Maximum server-armed scripts across all users (73.13); default 100.
    #[serde(default, alias = "scriptArmTotal")]
    pub script_armed_total: Option<i64>,
}

impl Settings {
    pub fn timeout_seconds(&self) -> i64 {
        match self.source_timeout_seconds {
            Some(seconds) if seconds > 0 => seconds,
            _ => DEFAULT_TIMEOUT_SECONDS,
        }
    }

    pub fn conversion_ttl_seconds(&self, default: i64) -> i64 {
        match self.conversion_ttl_seconds {
            Some(seconds) if seconds > 0 => seconds,
            _ => default,
        }
    }

    pub fn script_max_bytes(&self) -> usize {
        match self.script_max_bytes {
            Some(bytes) if bytes > 0 => bytes as usize,
            _ => DEFAULT_SCRIPT_MAX_BYTES,
        }
    }

    pub fn script_max_versions(&self) -> usize {
        match self.script_max_versions {
            Some(versions) if versions > 0 => versions as usize,
            _ => DEFAULT_SCRIPT_MAX_VERSIONS,
        }
    }

    pub fn script_armed_per_user(&self) -> usize {
        match self.script_armed_per_user {
            Some(limit) if limit > 0 => limit as usize,
            _ => DEFAULT_SCRIPT_ARMED_PER_USER,
        }
    }

    pub fn script_armed_total(&self) -> usize {
        match self.script_armed_total {
            Some(limit) if limit > 0 => limit as usize,
            _ => DEFAULT_SCRIPT_ARMED_TOTAL,
        }
    }
}

/// The live converter quote limit: the settings row wins over the process
/// default, so a change applies without a restart (70.23).
pub async fn conversion_ttl(state: &AppState) -> i64 {
    let default = state.conversion_ttl();
    settings(state).await.conversion_ttl_seconds(default)
}

/// The script source size cap from the settings row, default 200 KB (73.1).
pub async fn script_max_bytes(state: &AppState) -> usize {
    settings(state).await.script_max_bytes()
}

/// The per-script version retention limit (73.1).
pub async fn script_max_versions(state: &AppState) -> usize {
    settings(state).await.script_max_versions()
}

/// Per-user and box-wide server script-alert limits (73.13).
pub async fn script_arm_limits(state: &AppState) -> (usize, usize) {
    let settings = settings(state).await;
    (
        settings.script_armed_per_user(),
        settings.script_armed_total(),
    )
}

/// Warn once about a row that does not parse: falling back to the default
/// every five seconds would either spam the log or hide the typo forever.
static WARNED: AtomicBool = AtomicBool::new(false);

/// Read the settings; a missing or malformed row is the default (off, 2 min),
/// never an error the task has to handle.
pub async fn settings(state: &AppState) -> Settings {
    match crate::kv::get_value(&state.pool, None, SETTINGS_KEY).await {
        Ok(Some(value)) => match serde_json::from_str(&value) {
            Ok(settings) => settings,
            Err(error) => {
                if !WARNED.swap(true, Ordering::Relaxed) {
                    tracing::warn!(%error, "oc_watch does not parse; liveness uses the defaults");
                }
                Settings::default()
            }
        },
        _ => Settings::default(),
    }
}

/// Start both tasks. Called once by `main`.
pub fn spawn(state: AppState) {
    tokio::spawn(run_heartbeat(
        state.clone(),
        Duration::from_secs(HEARTBEAT_SECONDS),
    ));
    tokio::spawn(run_outages(state, Duration::from_secs(POLL_SECONDS)));
}

/// One HTTPS GET per `every`, whenever `oc_watch.heartbeatUrl` is set. A failed
/// beat is never retried early and never touches the server.
pub async fn run_heartbeat(state: AppState, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        let url = settings(&state).await.heartbeat_url.trim().to_owned();
        if url.is_empty() {
            continue;
        }
        // Resolved per beat: a changed default reaches the dead-man's-switch
        // without a restart (66.2).
        let http = crate::net::route(&state, None)
            .await
            .http(crate::net::ClientKind::Rest);
        let Ok(parsed) = reqwest::Url::parse(&url) else {
            tracing::warn!("the heartbeat URL is not a URL");
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            tracing::warn!("the heartbeat URL is not http(s)");
            continue;
        }
        // The ping URL is the credential: log its host, never the path.
        let host = parsed.host_str().unwrap_or("?").to_owned();
        match http.get(parsed).timeout(HTTP_TIMEOUT).send().await {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => {
                tracing::warn!(%host, status = %response.status(), "the heartbeat was refused")
            }
            Err(error) => {
                // reqwest formats the URL into Display, so log the class only.
                let class = match (error.is_timeout(), error.is_connect()) {
                    (true, _) => "timeout",
                    (_, true) => "connect",
                    _ => "request",
                };
                tracing::warn!(%host, class, "the heartbeat failed")
            }
        }
    }
}

/// Watch every enabled source's newest tick. The set of `down` namespaces is
/// the "already told the owner" state: an insert that was already there sends
/// nothing, so a silent source does not flood the chat once per poll.
pub async fn run_outages(state: AppState, every: Duration) {
    let started = crate::now_seconds();
    // The namespaces already reported, and how many polls in a row have shown
    // a tick: one poll is a flapping feed, two is recovery (53.5).
    let mut down: HashSet<String> = HashSet::new();
    let mut live: HashMap<String, u8> = HashMap::new();
    loop {
        tokio::time::sleep(every).await;
        let settings = settings(&state).await;
        let timeout = settings.timeout_seconds();
        let rows = match crate::users::resolve_owner_id(&state.pool).await {
            Some(owner_id) => match crate::sources::enabled(&state.pool, owner_id).await {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::warn!(%error, "the outage monitor cannot read the sources");
                    continue;
                }
            },
            None => Vec::new(),
        };
        let now = crate::now_seconds();
        for row in &rows {
            let namespace = crate::sources::namespace(&rows, row);
            let last = state.last_tick(&row.id).unwrap_or(started);
            let silent = now - last > timeout;
            if silent {
                live.remove(&row.id);
                if down.insert(namespace.clone()) {
                    let minutes = (now - last).max(0) / 60;
                    let message = outage_message(&namespace, minutes, row);
                    notify(&state, namespace.clone(), message);
                }
            } else {
                let streak = live.entry(row.id.clone()).or_default();
                *streak = streak.saturating_add(1);
                if *streak >= 2 && down.remove(&namespace) {
                    notify(
                        &state,
                        namespace.clone(),
                        format!("{namespace} ticks are back"),
                    );
                }
            }
        }
        // A row removed (or disabled) while down leaves no stale state and no
        // recovery message: there is nothing to recover.
        let live_names: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        down.retain(|namespace| {
            rows.iter()
                .any(|row| &crate::sources::namespace(&rows, row) == namespace)
        });
        live.retain(|id, _| live_names.contains(id.as_str()));
    }
}

/// "eurusd no tick for 3 min (proxy connect failed)": a row whose proxy is
/// down says so, so the owner does not hunt a venue fault (66.4).
fn outage_message(namespace: &str, minutes: i64, row: &crate::sources::SourceRow) -> String {
    if row.status != "proxy_error" {
        return format!("{namespace} no tick for {minutes} min");
    }
    match row.status_detail.as_str() {
        "" => format!("{namespace} no tick for {minutes} min (proxy failed)"),
        class => format!("{namespace} no tick for {minutes} min (proxy {class} failed)"),
    }
}

/// One message through every configured channel, off the monitor's own loop:
/// a Telegram retry backlog must not delay the next source check.
fn notify(state: &AppState, symbol: String, message: String) {
    let notifiers = state.notifiers();
    if notifiers.is_empty() {
        tracing::warn!(%message, "source outage (no channel configured)");
        return;
    }
    let notification = Notification {
        symbol,
        kind: "source".to_owned(),
        price: 0.0,
        ts: crate::now_seconds(),
        message,
        up: true,
        decimals: 2,
    };
    tokio::spawn(async move {
        crate::notifier::notify_all(&notifiers, &notification).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outage_names_a_failed_proxy() {
        let mut row = crate::sources::SourceRow {
            id: "row".to_owned(),
            kind: "oanda".to_owned(),
            label: "OANDA".to_owned(),
            environment: "practice".to_owned(),
            enabled: true,
            secret_id: None,
            status: "unreachable".to_owned(),
            updated_at: 0,
            symbols: Vec::new(),
            proxy_id: None,
            status_detail: String::new(),
            fallback_direct: false,
            user_id: None,
        };
        assert_eq!(
            outage_message("eurusd", 3, &row),
            "eurusd no tick for 3 min"
        );
        row.status = "proxy_error".to_owned();
        row.status_detail = "connect".to_owned();
        assert_eq!(
            outage_message("eurusd", 3, &row),
            "eurusd no tick for 3 min (proxy connect failed)"
        );
    }

    #[test]
    fn the_timeout_defaults_to_two_minutes_and_ignores_zero() {
        assert_eq!(
            Settings::default().timeout_seconds(),
            DEFAULT_TIMEOUT_SECONDS
        );
        assert_eq!(
            Settings {
                heartbeat_url: String::new(),
                source_timeout_seconds: Some(0),
                ..Settings::default()
            }
            .timeout_seconds(),
            DEFAULT_TIMEOUT_SECONDS
        );
        assert_eq!(
            Settings {
                heartbeat_url: String::new(),
                source_timeout_seconds: Some(45),
                ..Settings::default()
            }
            .timeout_seconds(),
            45
        );
        assert_eq!(Settings::default().conversion_ttl_seconds(120), 120);
        assert_eq!(
            Settings {
                conversion_ttl_seconds: Some(300),
                ..Settings::default()
            }
            .conversion_ttl_seconds(120),
            300
        );
        assert_eq!(
            Settings {
                conversion_ttl_seconds: Some(0),
                ..Settings::default()
            }
            .conversion_ttl_seconds(120),
            120
        );
    }
}
