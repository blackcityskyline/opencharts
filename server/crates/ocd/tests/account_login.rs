//! 73.20 — the cTrader account login lives in `accounts.login`, not tags.

mod support;
use support::{call, request};

use axum::http::{Method, StatusCode};
use ocd::{accounts, db, AppState};
use serde_json::json;

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    support::session_cookie(&response)
}

#[tokio::test]
async fn hidden_login_tag_migrates_once_into_accounts_login() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let session = login(&state).await;
    let created = support::body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Legacy", "platform": "fake", "mode": "demo"})),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().expect("id").to_owned();
    sqlx::query("UPDATE accounts SET platform = 'ctrader', login = NULL, tags = ? WHERE id = ?")
        .bind(json!(["prop", "ocd-ctrader-login:1001"]).to_string())
        .bind(&id)
        .execute(&pool)
        .await
        .expect("legacy row");

    let first = accounts::migrate_login_tags(&pool).await.expect("migrate");
    assert_eq!(first, 1, "the hidden label was not migrated");
    let (login_col, tags): (Option<String>, String) =
        sqlx::query_as("SELECT login, tags FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .expect("row");
    assert_eq!(login_col.as_deref(), Some("1001"));
    assert_eq!(tags, r#"["prop"]"#);

    let second = accounts::migrate_login_tags(&pool).await.expect("again");
    assert_eq!(second, 0, "the migration is not idempotent");
    let (again, tags_again): (Option<String>, String) =
        sqlx::query_as("SELECT login, tags FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .expect("row");
    assert_eq!(again.as_deref(), Some("1001"));
    assert_eq!(tags_again, r#"["prop"]"#);
}
