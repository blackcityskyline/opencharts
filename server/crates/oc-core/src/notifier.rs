//! Notification models, formatting and rate limiting (docs/BACKEND.md -> Notifier, 67.5).

use std::{collections::HashMap, fmt, future::Future, pin::Pin, sync::Mutex};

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

pub fn draft_text_at(draft: &DraftNotice<'_>, now_secs: i64) -> String {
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
    let minutes = (draft.expires_at - now_secs).max(0) / 60;
    text.push_str(&format!("\nExpires in {minutes} minutes."));
    text
}
