//! Which sessions are in force (docs/ROADMAP.md → 38.1).
//!
//! `OCD_SESSIONS` is the default written into the process config; the kv key
//! `oc_sessions` is the editable copy the UI writes, and it wins when present.
//! A malformed kv value is reported and ignored: a broken override must not
//! take the statistics endpoint down.

use oc_core::sessions::Sessions;
use sqlx::SqlitePool;

pub const KV_KEY: &str = "oc_sessions";

pub async fn load(pool: &SqlitePool, configured: &Sessions) -> Sessions {
    match crate::kv::get_value(pool, None, KV_KEY).await {
        Ok(Some(json)) => Sessions::parse(&json).unwrap_or_else(|error| {
            tracing::warn!(%error, "oc_sessions is not a session list; using the configured one");
            configured.clone()
        }),
        Ok(None) => configured.clone(),
        Err(error) => {
            tracing::warn!(%error, "could not read oc_sessions; using the configured one");
            configured.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn seed(pool: &SqlitePool, value: &str) {
        sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
            .bind(KV_KEY)
            .bind(value)
            .execute(pool)
            .await
            .expect("seed");
    }

    #[tokio::test]
    async fn the_kv_key_overrides_the_config_and_a_broken_one_is_ignored() {
        let pool = db::open_memory().await.expect("memory db");
        let configured = Sessions::defaults();

        assert_eq!(super::load(&pool, &configured).await, configured);

        seed(
            &pool,
            r#"[{"id":"london","start":"09:30","end":"18:00","tz":"Europe/London"}]"#,
        )
        .await;
        let edited = load(&pool, &configured).await;
        assert_eq!(edited.list().len(), 1);
        assert_eq!(
            edited
                .get("london")
                .unwrap()
                .window(chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap())
                .0,
            // 2026-06-01T08:30:00Z: the edit moved the open to 09:30 BST.
            1_780_302_600
        );

        sqlx::query("UPDATE kv SET value = ? WHERE key = ?")
            .bind("not json")
            .bind(KV_KEY)
            .execute(&pool)
            .await
            .expect("break it");
        assert_eq!(load(&pool, &configured).await, configured);
    }
}
