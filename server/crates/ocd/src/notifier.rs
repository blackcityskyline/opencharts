//! Alert notifications (docs/BACKEND.md → Notifier).
//!
//! Every configured channel receives every fired alert. Telegram is the first
//! implementation: one HTTPS request to `sendMessage`, retried with backoff,
//! and a per-symbol rate limit so a whipsaw does not flood the chat.
//!
//! Message: the alert's own text when the drawing has one, otherwise
//! `EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK`, plus a link to
//! `OCD_PUBLIC_URL/?symbol=EURUSD`.

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Serialize;
use sqlx::SqlitePool;

use crate::{auth::ApiError, webpush::WebPush, AppState};

/// One test notification per this many seconds (29.2).
const TEST_COOLDOWN_SECONDS: i64 = 10;

/// Result of `POST /api/notify/test`.
#[derive(Debug, Serialize)]
pub struct TestReply {
    pub sent: usize,
}

/// Send one message through every configured channel, on demand.
pub async fn test(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<axum::Json<TestReply>, ApiError> {
    let now = crate::now_seconds();
    {
        let mut last = state
            .last_test_notification
            .lock()
            .expect("test notification lock");
        if now - *last < TEST_COOLDOWN_SECONDS {
            return Err(ApiError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                "one test notification per 10 s",
            ));
        }
        *last = now;
    }
    let notifiers = state.notifiers();
    let notification = Notification {
        symbol: "TEST".to_owned(),
        kind: "test".to_owned(),
        price: 1.0,
        ts: crate::now_seconds(),
        message: "ocd test notification".to_owned(),
        up: true,
        decimals: 2,
    };
    notify_all(&notifiers, &notification).await;
    Ok(axum::Json(TestReply {
        sent: notifiers.len(),
    }))
}

/// What a channel is told about a fired alert.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub symbol: String,
    pub kind: String,
    pub price: f64,
    pub ts: i64,
    pub message: String,
    /// `true` when the price crossed upwards (the arrow in the message).
    pub up: bool,
    /// Instrument price decimals, for the message built when `message` is empty.
    pub decimals: u32,
}

#[derive(Debug)]
pub struct NotifierError(pub String);

impl fmt::Display for NotifierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotifierError {}

pub type SendFuture<'a> = Pin<Box<dyn Future<Output = Result<(), NotifierError>> + Send + 'a>>;

/// One delivery channel. Object-safe, so `ocd` can hold a list of them.
pub trait Notifier: Send + Sync {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a>;

    fn name(&self) -> &'static str {
        "notifier"
    }

    /// The VAPID public key, for channels the browser has to subscribe to.
    fn public_key(&self) -> Option<&str> {
        None
    }
}

/// Per-symbol cooldown shared by the delivery channels: a whipsaw fires the
/// same drawing twice, the chat and the phone should see it once.
pub struct RateLimiter {
    seconds: i64,
    sent: Mutex<HashMap<String, i64>>,
}

impl RateLimiter {
    pub fn new(seconds: i64) -> Self {
        Self {
            seconds,
            sent: Mutex::new(HashMap::new()),
        }
    }

    /// Whether the symbol's cooldown has passed. Does not start one: only a
    /// delivered message does, so a failed attempt can be retried immediately.
    pub fn allow(&self, symbol: &str, now: i64) -> bool {
        let sent = self.sent.lock().expect("notification rate limiter");
        now - sent.get(symbol).copied().unwrap_or(0) >= self.seconds
    }

    pub fn record(&self, symbol: &str, now: i64) {
        self.sent
            .lock()
            .expect("notification rate limiter")
            .insert(symbol.to_owned(), now);
    }
}

/// Deliver to every configured channel; a broken one never blocks the others.
pub async fn notify_all(notifiers: &[Arc<dyn Notifier>], notification: &Notification) {
    for notifier in notifiers {
        if let Err(error) = notifier.send(notification).await {
            tracing::warn!(%error, channel = notifier.name(), "notification failed");
        }
    }
}

/// Telegram's message text, including the terminal link when configured.
pub fn format_message(notification: &Notification, public_url: &str) -> String {
    let mut text = if notification.message.is_empty() {
        let arrow = if notification.up { "↗" } else { "↘" };
        let minutes = (notification.ts + 3 * 3_600).rem_euclid(86_400) / 60;
        let price = format!(
            "{:.decimals$}",
            notification.price,
            decimals = notification.decimals as usize
        );
        format!(
            "{} {arrow} crossed {} {} · {:02}:{:02} MSK",
            notification.symbol,
            notification.kind,
            price,
            minutes / 60,
            minutes % 60
        )
    } else {
        notification.message.clone()
    };
    let base = public_url.trim().trim_end_matches('/');
    if !base.is_empty() {
        text.push_str(&format!("\n{base}/?symbol={}", notification.symbol));
    }
    text
}

#[derive(Serialize)]
struct TelegramBody<'a> {
    chat_id: &'a str,
    text: String,
    disable_web_page_preview: bool,
}

/// Telegram Bot API. Absent credentials mean the channel is off.
pub struct Telegram {
    http: reqwest::Client,
    endpoint: String,
    token: String,
    chat_id: String,
    public_url: String,
    retry_delay: Duration,
    attempts: usize,
    limiter: RateLimiter,
}

impl Telegram {
    /// `None` when `TELEGRAM_BOT_TOKEN` or `TELEGRAM_CHAT_ID` is empty.
    pub fn from_env() -> Option<Self> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Test seam, same shape as `Config::from_lookup`.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let token = lookup("TELEGRAM_BOT_TOKEN").filter(|value| !value.is_empty())?;
        let chat_id = lookup("TELEGRAM_CHAT_ID").filter(|value| !value.is_empty())?;
        Some(Self {
            http: crate::http_client(),
            endpoint: "https://api.telegram.org".to_owned(),
            token,
            chat_id,
            public_url: lookup("OCD_PUBLIC_URL").unwrap_or_default(),
            retry_delay: Duration::from_millis(500),
            attempts: 3,
            limiter: RateLimiter::new(5),
        })
    }

    /// Point the client at a mock server in tests.
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }
}

impl Notifier for Telegram {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a> {
        Box::pin(async move {
            if !self
                .limiter
                .allow(&notification.symbol, crate::now_seconds())
            {
                return Ok(());
            }

            let url = format!("{}/bot{}/sendMessage", self.endpoint, self.token);
            let body = TelegramBody {
                chat_id: &self.chat_id,
                text: format_message(notification, &self.public_url),
                disable_web_page_preview: true,
            };

            let mut delay = self.retry_delay;
            let mut last_error = String::from("telegram: no attempt made");
            for attempt in 0..self.attempts {
                match self.http.post(&url).json(&body).send().await {
                    Ok(response) if response.status().is_success() => {
                        self.limiter
                            .record(&notification.symbol, crate::now_seconds());
                        return Ok(());
                    }
                    Ok(response) if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS => {
                        // Telegram says how long to wait; retrying sooner only
                        // deepens the block. Nothing else is retried on 4xx.
                        last_error = "telegram: 429".to_owned();
                        let wait = retry_after(response).await;
                        if attempt + 1 < self.attempts {
                            tokio::time::sleep(wait).await;
                        }
                        continue;
                    }
                    Ok(response) if response.status().is_client_error() => {
                        return Err(NotifierError(format!("telegram: {}", response.status())));
                    }
                    Ok(response) => last_error = format!("telegram: {}", response.status()),
                    // `Display` for a reqwest error includes the URL, and the URL
                    // contains `/bot<TOKEN>/`.
                    Err(error) => last_error = error.without_url().to_string(),
                }
                if attempt + 1 < self.attempts {
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                }
            }
            Err(NotifierError(last_error))
        })
    }

    fn name(&self) -> &'static str {
        "telegram"
    }
}

/// Telegram's `retry_after`, from the header or the JSON error body, capped so
/// a hostile or wrong value cannot park the notifier for hours.
async fn retry_after(response: reqwest::Response) -> Duration {
    const MAX_WAIT: Duration = Duration::from_secs(30);
    let header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    if let Some(seconds) = header {
        return Duration::from_secs(seconds).min(MAX_WAIT);
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    let seconds = body
        .get("parameters")
        .and_then(|parameters| parameters.get("retry_after"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    Duration::from_secs(seconds).min(MAX_WAIT)
}

/// Every configured channel; empty when nothing is set up.
pub fn from_env(pool: SqlitePool) -> Vec<Arc<dyn Notifier>> {
    let mut channels: Vec<Arc<dyn Notifier>> = Vec::new();
    if let Some(telegram) = Telegram::from_env() {
        channels.push(Arc::new(telegram));
    }
    if let Some(push) = WebPush::from_env(pool) {
        channels.push(Arc::new(push));
    }
    channels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(up: bool) -> Notification {
        Notification {
            symbol: "EURUSD".to_owned(),
            kind: "trendline".to_owned(),
            price: 1.08452,
            // 11:32 UTC = 14:32 MSK.
            ts: 11 * 3_600 + 32 * 60,
            message: String::new(),
            up,
            decimals: 5,
        }
    }

    #[test]
    fn the_message_has_the_arrow_time_and_link() {
        assert_eq!(
            format_message(&notification(true), "https://box:3443/"),
            "EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK\nhttps://box:3443/?symbol=EURUSD"
        );
        assert!(format_message(&notification(false), "").starts_with("EURUSD ↘"));
    }

    #[test]
    fn the_alert_message_wins_over_the_built_text() {
        let mut alert = notification(true);
        alert.message = "EURUSD crossed trendline at 1.08452".to_owned();
        assert_eq!(
            format_message(&alert, "https://box:3443/"),
            "EURUSD crossed trendline at 1.08452\nhttps://box:3443/?symbol=EURUSD"
        );
    }

    #[test]
    fn the_built_text_rounds_to_the_instrument_precision() {
        let mut alert = notification(true);
        alert.decimals = 3;
        assert!(format_message(&alert, "").contains("1.085"));
        alert.decimals = 2;
        assert!(format_message(&alert, "").contains("1.08"));
        alert.decimals = 5;
        assert!(format_message(&alert, "").contains("1.08452"));
    }

    #[test]
    fn credentials_are_optional() {
        assert!(Telegram::from_lookup(|_| None).is_none());
        assert!(Telegram::from_lookup(|key| {
            (key == "TELEGRAM_BOT_TOKEN").then(|| "token".to_owned())
        })
        .is_none());
    }
}
