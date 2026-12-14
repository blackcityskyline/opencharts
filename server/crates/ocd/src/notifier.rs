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
            http: crate::net::Route::direct().http(crate::net::ClientKind::Rest),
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

    /// Where this channel leaves from (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }
}

impl Telegram {
    /// 51.7: one draft prompt with Confirm/Reject buttons. One attempt, no
    /// retry: a lost prompt is still in the terminal's Drafts list.
    pub async fn send_draft(
        &self,
        id: &str,
        text: &str,
        buttons: bool,
    ) -> Result<(), NotifierError> {
        let url = format!("{}/bot{}/sendMessage", self.endpoint, self.token);
        let mut body = serde_json::json!({
            "chat_id": &self.chat_id,
            "text": text,
            "disable_web_page_preview": true,
        });
        if buttons {
            body["reply_markup"] = serde_json::json!({
                "inline_keyboard": [[
                    { "text": "Confirm", "callback_data": format!("confirm:{id}") },
                    { "text": "Reject", "callback_data": format!("reject:{id}") },
                ]]
            });
        }
        let response = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|error| NotifierError(error.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(NotifierError(format!("telegram: {}", response.status())));
        }
        Ok(())
    }

    /// Long polling for button presses. `offset` is the next update id.
    async fn poll(&self, state: &AppState, offset: &mut i64) -> Result<(), NotifierError> {
        let url = format!(
            "{}/bot{}/getUpdates?offset={}&timeout=25&allowed_updates=%5B%22callback_query%22%5D",
            self.endpoint, self.token, *offset
        );
        let response = self
            .http
            .get(&url)
            // The shared client gives up at 20 s; long polling needs longer
            // than its own `timeout` parameter.
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|error| NotifierError(error.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(NotifierError(format!("telegram: {}", response.status())));
        }
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        let updates = body["result"].as_array().cloned().unwrap_or_default();
        for update in updates {
            if let Some(id) = update["update_id"].as_i64() {
                *offset = (*offset).max(id + 1);
            }
            let callback = &update["callback_query"];
            let Some(data) = callback["data"].as_str() else {
                continue;
            };
            let chat = callback["message"]["chat"]["id"].as_i64();
            let confirm_id = callback["id"].as_str().unwrap_or_default();
            // `message` is optional in Telegram's update; a callback without a
            // chat must not confirm. Compare trimmed, the env may carry spaces.
            let ours = chat.is_some_and(|id| id.to_string() == self.chat_id.trim());
            let answer = if ours {
                crate::agent_trade::callback(state, data).await
            } else {
                "This chat does not confirm this terminal's drafts".to_owned()
            };
            self.answer(confirm_id, &answer).await;
        }
        Ok(())
    }

    async fn answer(&self, callback_id: &str, text: &str) {
        let url = format!("{}/bot{}/answerCallbackQuery", self.endpoint, self.token);
        if let Err(error) = self
            .http
            .post(&url)
            .json(&serde_json::json!({
                "callback_query_id": callback_id,
                "text": text,
            }))
            .send()
            .await
        {
            tracing::warn!("telegram answer: {}", error.without_url());
        }
    }
}

/// `confirm:<id>` / `reject:<id>`; anything else is not ours.
pub fn parse_callback(data: &str) -> Option<(&str, &str)> {
    let (action, id) = data.split_once(':')?;
    if id.is_empty() || !matches!(action, "confirm" | "reject") {
        return None;
    }
    Some((action, id))
}

/// The prompt a `confirm`-mode draft sends to Telegram.
pub struct DraftNotice<'a> {
    pub id: &'a str,
    pub account: &'a str,
    pub symbol: &'a str,
    pub side: &'a str,
    pub lots: f64,
    pub price: Option<f64>,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub expires_at: i64,
    pub note: &'a str,
}

pub fn draft_text(draft: &DraftNotice<'_>) -> String {
    let entry = draft
        .price
        .map(|price| format!("{price:.5}"))
        .unwrap_or_else(|| "market".to_owned());
    let mut text = format!(
        "Draft {} · {}\n{} {} {:.2} lots, entry {entry}",
        &draft.id[..draft.id.len().min(8)],
        draft.account,
        draft.side,
        draft.symbol,
        draft.lots,
    );
    if let Some(stop) = draft.stop {
        text.push_str(&format!(", stop {stop:.5}"));
    }
    if let Some(take) = draft.take {
        text.push_str(&format!(", take {take:.5}"));
    }
    if !draft.note.trim().is_empty() {
        text.push_str(&format!("\n{}", draft.note.trim()));
    }
    let minutes = (draft.expires_at - crate::now_seconds()).max(0) / 60;
    text.push_str(&format!("\nExpires in {minutes} minutes."));
    text
}

/// Send one prompt when an agent proposes in `confirm` mode; silent when
/// Telegram is not configured.
pub async fn draft_prompt(id: String, text: String, buttons: bool) {
    let Some(bot) = Telegram::from_env() else {
        return;
    };
    if let Err(error) = bot.send_draft(&id, &text, buttons).await {
        tracing::warn!("telegram draft prompt failed: {error}");
    }
}

/// Poll Telegram for draft button presses. Does nothing without credentials.
pub fn spawn(state: AppState) {
    let Some(bot) = Telegram::from_env() else {
        return;
    };
    tokio::spawn(async move {
        let mut offset = 0;
        loop {
            // `getUpdates` holds the request for up to 25 s; sleeping after a
            // successful poll would only add latency. A failure backs off.
            if let Err(error) = bot.poll(&state, &mut offset).await {
                tracing::warn!("telegram poll: {error}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    });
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

/// Every configured channel; empty when nothing is set up. `route` is the
/// global default, since a channel belongs to no single source (66.2).
pub fn from_env(pool: SqlitePool, route: &crate::net::Route) -> Vec<Arc<dyn Notifier>> {
    let mut channels: Vec<Arc<dyn Notifier>> = Vec::new();
    if let Some(telegram) = Telegram::from_env() {
        channels.push(Arc::new(telegram.with_route(route.clone())));
    }
    if let Some(push) = WebPush::from_env(pool) {
        channels.push(Arc::new(push.with_route(route.clone())));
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
    fn a_button_press_names_an_action_and_a_draft() {
        assert_eq!(parse_callback("confirm:abc"), Some(("confirm", "abc")));
        assert_eq!(parse_callback("reject:abc"), Some(("reject", "abc")));
        assert_eq!(parse_callback("confirm:"), None);
        assert_eq!(parse_callback("delete:abc"), None);
        assert_eq!(parse_callback("confirm"), None);
    }

    #[test]
    fn the_draft_prompt_names_the_order_and_the_note() {
        let text = draft_text(&DraftNotice {
            id: "0123456789abcdef",
            account: "Paper",
            symbol: "EURUSD",
            side: "buy",
            lots: 0.1,
            price: Some(1.1),
            stop: Some(1.09),
            take: None,
            expires_at: crate::now_seconds() + 900,
            note: "break of the box\nsecond line",
        });
        assert!(text.starts_with("Draft 01234567 · Paper\nbuy EURUSD 0.10 lots, entry 1.10000"));
        assert!(text.contains("stop 1.09000"));
        assert!(text.contains("break of the box\nsecond line"));
        assert!(text.ends_with("Expires in 15 minutes."));
        assert!(!text.contains("take"));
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
