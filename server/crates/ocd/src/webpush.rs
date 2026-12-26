//! Web Push as the second notification channel (docs/BACKEND.md → Notifier).
//!
//! Each subscription is a browser endpoint plus its `p256dh`/`auth` keys. The
//! payload is encrypted and signed by the `web-push` crate (RFC 8291/8292); the
//! HTTP request itself goes through the same `reqwest` client as the rest of
//! `ocd`, so there is one TLS stack. A `404`/`410` from the push service means
//! the browser dropped the subscription, so the row is deleted.

use std::time::Duration;

use serde::Serialize;
use sqlx::SqlitePool;
use web_push::{
    request_builder::build_request, ContentEncoding, SubscriptionInfo, VapidSignature,
    VapidSignatureBuilder, WebPushMessageBuilder,
};

use crate::{
    notifier::{format_message, Notification, Notifier, NotifierError, RateLimiter, SendFuture},
    now_seconds,
};

/// The message the service worker shows; kept tiny, the body is the alert.
#[derive(Serialize)]
struct Payload {
    title: String,
    body: String,
    tag: String,
    url: String,
}

/// The alert as the phone reads it. A drawing without its own message gets the
/// one the Telegram channel builds, never an empty body (70.3 batch D).
fn payload(notification: &Notification) -> Payload {
    Payload {
        title: format!("{} alert", notification.symbol),
        body: format_message(notification, ""),
        tag: notification.symbol.clone(),
        url: format!("/?symbol={}", notification.symbol),
    }
}

/// One push service endpoint as the browser registered it.
struct Subscription {
    endpoint: String,
    p256dh: String,
    auth: String,
}

pub struct WebPush {
    pool: SqlitePool,
    http: reqwest::Client,
    private_key: String,
    public_key: String,
    subject: String,
    retry_delay: Duration,
    attempts: usize,
    limiter: RateLimiter,
}

impl WebPush {
    /// `None` when either VAPID key is absent: push is then simply off.
    pub fn from_env(pool: SqlitePool) -> Option<Self> {
        Self::from_lookup(pool, |key| std::env::var(key).ok())
    }

    /// Test seam, same shape as `Config::from_lookup`.
    pub fn from_lookup(pool: SqlitePool, lookup: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let private_key = lookup("VAPID_PRIVATE_KEY").filter(|value| !value.is_empty())?;
        let public_key = lookup("VAPID_PUBLIC_KEY").filter(|value| !value.is_empty())?;
        Some(Self {
            pool,
            http: crate::net::Route::direct().http(crate::net::ClientKind::Rest),
            // Secrets often arrive as one env line with escaped newlines.
            private_key: private_key.replace("\\n", "\n"),
            public_key,
            subject: lookup("VAPID_SUBJECT")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "mailto:ocd@localhost".to_owned()),
            retry_delay: Duration::from_millis(500),
            attempts: 3,
            limiter: RateLimiter::new(5),
            // ponytail: one subscription row per browser, a 5 s window per symbol
            // is enough to stop a whipsaw; raise if two devices both need it.
        })
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    /// Where push leaves from (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self
    }

    /// The VAPID public key the browser passes to `pushManager.subscribe`.
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    fn signature(&self, info: &SubscriptionInfo) -> Result<VapidSignature, NotifierError> {
        let mut builder = if self.private_key.starts_with("-----BEGIN") {
            VapidSignatureBuilder::from_pem(self.private_key.as_bytes(), info)
        } else {
            VapidSignatureBuilder::from_base64(&self.private_key, info)
        }
        .map_err(|error| NotifierError(error.to_string()))?;
        builder.add_claim("sub", self.subject.clone());
        builder
            .build()
            .map_err(|error| NotifierError(error.to_string()))
    }

    async fn subscriptions(
        &self,
        user_id: Option<i64>,
    ) -> Result<Vec<Subscription>, NotifierError> {
        // Drawings belong to the owner; script alerts carry their own user id so
        // one user's symbols and settings never reach another user's devices.
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT endpoint, p256dh, auth FROM push_subscriptions WHERE user_id IS ?",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| NotifierError(error.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|(endpoint, p256dh, auth)| Subscription {
                endpoint,
                p256dh,
                auth,
            })
            .collect())
    }

    async fn post(&self, subscription: &Subscription, body: &[u8]) -> Result<(), NotifierError> {
        let info = SubscriptionInfo::new(
            &subscription.endpoint,
            &subscription.p256dh,
            &subscription.auth,
        );
        let signature = self.signature(&info)?;

        let mut builder = WebPushMessageBuilder::new(&info);
        builder.set_payload(ContentEncoding::Aes128Gcm, body);
        builder.set_vapid_signature(signature);
        let message = builder
            .build()
            .map_err(|error| NotifierError(error.to_string()))?;

        // `build_request` speaks `http` 0.2 while reqwest uses 1.x, so the
        // request is replayed by method/uri/headers rather than shared.
        let request = build_request::<Vec<u8>>(message);
        let mut outgoing = self.http.post(request.uri().to_string());
        for (name, value) in request.headers() {
            if let Ok(value) = value.to_str() {
                outgoing = outgoing.header(name.as_str(), value);
            }
        }

        let mut delay = self.retry_delay;
        let mut last_error = String::from("web push: no attempt made");
        for attempt in 0..self.attempts {
            match outgoing
                .try_clone()
                .expect("request body is in memory")
                .body(request.body().clone())
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => return Ok(()),
                Ok(response)
                    if response.status() == reqwest::StatusCode::NOT_FOUND
                        || response.status() == reqwest::StatusCode::GONE =>
                {
                    // The browser is gone; keeping the row only repeats this.
                    self.forget(&subscription.endpoint).await;
                    return Ok(());
                }
                Ok(response) => last_error = format!("web push: {}", response.status()),
                Err(error) => last_error = error.without_url().to_string(),
            }
            if attempt + 1 < self.attempts {
                tokio::time::sleep(delay).await;
                delay *= 2;
            }
        }
        Err(NotifierError(last_error))
    }

    async fn forget(&self, endpoint: &str) {
        if let Err(error) = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ?")
            .bind(endpoint)
            .execute(&self.pool)
            .await
        {
            tracing::warn!(%error, "push subscription not removed");
        }
    }
}

impl WebPush {
    async fn deliver(
        &self,
        user_id: Option<i64>,
        notification: &Notification,
    ) -> Result<(), NotifierError> {
        let subscriber = match user_id {
            Some(user_id) => Some(user_id),
            None => crate::users::resolve_owner_id(&self.pool).await,
        };
        let key = format!(
            "{}|{}",
            notification.rate_key(),
            subscriber.map(|id| id.to_string()).unwrap_or_default()
        );
        if !self.limiter.allow(&key, now_seconds()) {
            return Ok(());
        }

        let body = serde_json::to_vec(&payload(notification))
            .map_err(|error| NotifierError(error.to_string()))?;

        let subscriptions = self.subscriptions(subscriber).await?;
        let mut delivered = 0;
        let mut last_error = None;
        for subscription in &subscriptions {
            match self.post(subscription, &body).await {
                Ok(()) => delivered += 1,
                Err(error) => {
                    // The endpoint is the device's capability URL: it never
                    // goes into a log (70.3 batch D).
                    tracing::warn!(%error, "push not delivered");
                    last_error = Some(error);
                }
            }
        }

        if delivered > 0 {
            self.limiter.record(&key, now_seconds());
        }
        match last_error {
            Some(error) if delivered == 0 => Err(error),
            _ => Ok(()),
        }
    }
}

impl Notifier for WebPush {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a> {
        Box::pin(async move { self.deliver(None, notification).await })
    }

    fn per_user(&self) -> bool {
        true
    }

    fn send_to_user<'a>(&'a self, user_id: i64, notification: &'a Notification) -> SendFuture<'a> {
        Box::pin(async move { self.deliver(Some(user_id), notification).await })
    }

    fn name(&self) -> &'static str {
        "webpush"
    }

    fn public_key(&self) -> Option<&str> {
        Some(self.public_key())
    }
}

/// `POST /api/push/subscribe`: the body is the browser's `PushSubscription`.
#[derive(Debug, serde::Deserialize)]
pub struct SubscriptionBody {
    pub endpoint: String,
    pub keys: SubscriptionKeys,
}

#[derive(Debug, serde::Deserialize)]
pub struct SubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

pub async fn subscribe(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::Json(body): axum::Json<SubscriptionBody>,
) -> Result<axum::Json<serde_json::Value>, crate::auth::ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    use axum::http::StatusCode;

    if !body.endpoint.starts_with("https://")
        || body.keys.p256dh.is_empty()
        || body.keys.auth.is_empty()
    {
        return Err(crate::auth::ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "expected a browser PushSubscription with an https endpoint",
        ));
    }

    sqlx::query(
        "INSERT INTO push_subscriptions (endpoint, p256dh, auth, created_at, user_id)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(endpoint) DO UPDATE SET
            p256dh = excluded.p256dh,
            auth = excluded.auth,
            user_id = excluded.user_id",
    )
    .bind(&body.endpoint)
    .bind(&body.keys.p256dh)
    .bind(&body.keys.auth)
    .bind(now_seconds())
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(crate::auth::ApiError::internal)?;

    Ok(axum::Json(serde_json::json!({ "ok": true })))
}

/// `GET /api/push/key`: the VAPID public key, or null when push is off.
pub async fn key(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> axum::Json<serde_json::Value> {
    let public_key = state
        .notifiers()
        .iter()
        .find_map(|notifier| notifier.public_key().map(str::to_owned));
    axum::Json(serde_json::json!({ "publicKey": public_key }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(key: &'static str, value: &'static str) -> impl Fn(&str) -> Option<String> {
        move |name| (name == key).then(|| value.to_owned())
    }

    #[tokio::test]
    async fn push_needs_both_vapid_keys() {
        let pool = SqlitePool::connect_lazy("sqlite::memory:").expect("pool");
        assert!(WebPush::from_lookup(pool.clone(), |_| None).is_none());
        assert!(
            WebPush::from_lookup(pool.clone(), configured("VAPID_PRIVATE_KEY", "private"),)
                .is_none()
        );
        assert!(WebPush::from_lookup(pool, |name| match name {
            "VAPID_PRIVATE_KEY" => Some("private".to_owned()),
            "VAPID_PUBLIC_KEY" => Some("public".to_owned()),
            _ => None,
        },)
        .is_some());
    }

    #[tokio::test]
    async fn escaped_newlines_in_the_private_key_are_restored() {
        let pool = SqlitePool::connect_lazy("sqlite::memory:").expect("pool");
        let push = WebPush::from_lookup(pool, |name| match name {
            "VAPID_PRIVATE_KEY" => Some("line1\\nline2".to_owned()),
            "VAPID_PUBLIC_KEY" => Some("public".to_owned()),
            _ => None,
        })
        .expect("configured");
        assert_eq!(push.private_key, "line1\nline2");
        assert_eq!(push.public_key(), "public");
    }

    fn notification(message: &str) -> Notification {
        Notification {
            symbol: "EURUSD".to_owned(),
            kind: "horizontal".to_owned(),
            price: 1.085_019_1,
            ts: 1_700_000_000,
            message: message.to_owned(),
            up: true,
            decimals: 5,
        }
    }

    /// 70.3 batch D: a drawing with no custom message must still say what
    /// moved; the body used to be the empty string.
    #[test]
    fn a_message_less_alert_still_carries_its_text() {
        let built = payload(&notification(""));
        assert!(!built.body.is_empty());
        assert!(built.body.contains("EURUSD"), "{}", built.body);
        assert!(built.body.contains("1.08502"), "{}", built.body);
        assert_eq!(built.title, "EURUSD alert");
    }

    /// A drawing's own message wins, so the trader's wording is what is sent.
    #[test]
    fn a_custom_message_is_sent_verbatim() {
        assert_eq!(payload(&notification("Buy the dip")).body, "Buy the dip");
    }
}
