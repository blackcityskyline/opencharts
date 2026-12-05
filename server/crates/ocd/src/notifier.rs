//! Alert notifications (docs/BACKEND.md → Notifier).
//!
//! Every configured channel receives every fired alert. Telegram is the first
//! implementation: one HTTPS request to `sendMessage`, retried with backoff,
//! and a per-symbol rate limit so a whipsaw does not flood the chat.
//!
//! Message: `EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK` plus a link to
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

use crate::{webpush::WebPush, AppState};

/// Result of `POST /api/notify/test`.
#[derive(Debug, Serialize)]
pub struct TestReply {
    pub sent: usize,
}

/// Send one message through every configured channel, on demand.
pub async fn test(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> axum::Json<TestReply> {
    let notifiers = state.notifiers();
    let notification = Notification {
        symbol: "TEST".to_owned(),
        kind: "test".to_owned(),
        price: 1.0,
        ts: crate::now_seconds(),
        message: "ocd test notification".to_owned(),
        up: true,
    };
    notify_all(&notifiers, &notification).await;
    axum::Json(TestReply {
        sent: notifiers.len(),
    })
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

    pub fn allow(&self, symbol: &str, now: i64) -> bool {
        let mut sent = self.sent.lock().expect("notification rate limiter");
        let allowed = now - sent.get(symbol).copied().unwrap_or(0) >= self.seconds;
        if allowed {
            sent.insert(symbol.to_owned(), now);
        }
        allowed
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
    let arrow = if notification.up { "↗" } else { "↘" };
    let minutes = (notification.ts + 3 * 3_600).rem_euclid(86_400) / 60;
    let mut text = format!(
        "{} {arrow} crossed {} {} · {:02}:{:02} MSK",
        notification.symbol,
        notification.kind,
        notification.price,
        minutes / 60,
        minutes % 60
    );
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
            http: reqwest::Client::new(),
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
                    Ok(response) if response.status().is_success() => return Ok(()),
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
    fn credentials_are_optional() {
        assert!(Telegram::from_lookup(|_| None).is_none());
        assert!(Telegram::from_lookup(|key| {
            (key == "TELEGRAM_BOT_TOKEN").then(|| "token".to_owned())
        })
        .is_none());
    }
}
