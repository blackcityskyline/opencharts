//! 42.6 — journal attachments: magic bytes, eviction, delete.
//!
//! One test on purpose: `OCD_DATA_DIR` is process-wide, so parallel tests
//! would fight over the same directory.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Vec<u8>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let mut request = builder.body(Body::from(body)).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

async fn login(state: &AppState) -> String {
    login_as(state, None, "secret").await
}

async fn login_as(state: &AppState, name: Option<&str>, password: &str) -> String {
    let body = match name {
        Some(name) => json!({ "name": name, "password": password }),
        None => json!({ "password": password }),
    };
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            serde_json::to_vec(&body).expect("json"),
            None,
        ),
    )
    .await;
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(b"not a real image, just the signature and a body");
    bytes
}

async fn trade(state: &AppState, session: &str, starred: bool, opened: i64) -> String {
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, gross, commission, swap, net, source, starred, created_at, updated_at, user_id) \
         VALUES (?, 'EURUSD', 'buy', ?, 'open', '0.0001', 1.0, 11000, 0, 0, 0, 0, \
         'manual', ?, 1, 1, ?)",
    )
    .bind(format!("trade-{opened}"))
    .bind(opened)
    .bind(i64::from(starred))
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("trade");
    let _ = session;
    format!("trade-{opened}")
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

#[tokio::test]
async fn attachments_are_typed_stored_evicted_and_deleted_together() {
    let root = std::env::temp_dir().join(format!("ocd-attachments-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp dir");
    std::env::set_var("OCD_DATA_DIR", &root);
    std::env::set_var("OCD_SHOTS_MAX_GB", "0.00001");

    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let first = trade(&state, &session, false, 1_000).await;

    // A text file renamed `.png` is refused: the first bytes decide.
    let text = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{first}/attachments"),
            b"<html>this is not a png</html>".to_vec(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(text.status(), StatusCode::BAD_REQUEST);
    assert!(files_under(&root).is_empty());

    // A real PNG goes in, under a server-generated name.
    let uploaded = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{first}/attachments"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(uploaded.status(), StatusCode::CREATED);
    let uploaded = json(uploaded).await;
    let id = uploaded["id"].as_str().expect("id").to_owned();
    assert_eq!(uploaded["mime"], "image/png");
    assert_eq!(uploaded["kind"], "upload");
    let stored = files_under(&root);
    assert_eq!(stored.len(), 1);
    let name = stored[0].file_name().unwrap().to_str().unwrap();
    assert_eq!(name, format!("{id}.png"));
    assert!(stored[0].to_str().unwrap().contains("attachments/"));

    // Download needs the cookie and says nosniff.
    let preview = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/attachments/{id}"),
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(preview.status(), StatusCode::OK);
    assert_eq!(preview.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let anonymous = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/attachments/{id}"),
            Vec::new(),
            None,
        ),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    // A stored path must stay under the data dir even if the row is corrupted:
    // an absolute path is not followed out of it.
    let absolute = stored[0].to_str().unwrap().to_owned();
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, mime, bytes, pinned, user_id) \
         VALUES ('abs-1', ?, 'upload', ?, 'image/png', 1, 0, \
         (SELECT user_id FROM trades WHERE id = ?))",
    )
    .bind(&first)
    .bind(&absolute)
    .bind(&first)
    .execute(&state.pool)
    .await
    .expect("absolute row");
    let escaped = call(
        &state,
        request(
            Method::GET,
            "/api/journal/attachments/abs-1",
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(
        escaped.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "an absolute stored path was served"
    );

    // A trade with no owner cannot hold a file; nothing is written for it.
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, gross, commission, swap, net, source, created_at, updated_at, user_id) \
         VALUES ('no-owner', 'EURUSD', 'buy', 2, 'open', '0.0001', 1.0, 11000, 0, 0, 0, 0, \
         'manual', 1, 1, NULL)",
    )
    .execute(&state.pool)
    .await
    .expect("unowned trade");
    let before = files_under(&root).len();
    let orphan = call(
        &state,
        request(
            Method::POST,
            "/api/journal/trades/no-owner/attachments",
            png(),
            Some(&session),
        ),
    )
    .await;
    assert!(orphan.status().is_client_error() || orphan.status().is_server_error());
    assert_eq!(
        files_under(&root).len(),
        before,
        "the refused upload left an orphan file"
    );

    // PATCH sets the caption and pin.
    let pinned = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/journal/attachments/{id}"),
            serde_json::to_vec(&json!({"caption": "at the news", "pinned": true})).expect("json"),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(pinned.status(), StatusCode::OK);

    // Delete takes the row and the file together.
    let fresh = trade(&state, &session, false, 3_000).await;
    let second = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{fresh}/attachments"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(second.status(), StatusCode::CREATED);
    let second_id = json(second).await["id"].as_str().unwrap().to_owned();
    let delete = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/journal/attachments/{second_id}"),
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(delete.status(), StatusCode::OK);
    assert!(!files_under(&root).iter().any(|path| {
        path.file_stem().and_then(|stem| stem.to_str()) == Some(second_id.as_str())
    }));

    // Nothing in any field can steer the path: the name is the row id.
    let traversal = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{first}/attachments?caption=../../etc&tf=../x"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(traversal.status(), StatusCode::CREATED);
    let traversal = json(traversal).await;
    let path = files_under(&root)
        .into_iter()
        .find(|path| {
            path.file_stem().and_then(|stem| stem.to_str())
                == Some(traversal["id"].as_str().unwrap())
        })
        .expect("file");
    assert!(path.starts_with(&root), "{}", path.display());
    assert!(!path.to_str().unwrap().contains(".."));

    // A starred trade's file stays even when the budget is below one file,
    // and the pinned one does too; the unpinned files of plain trades go,
    // oldest first, with an audit row.
    let starred = trade(&state, &session, true, 4_000).await;
    let keep = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{starred}/attachments"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(keep.status(), StatusCode::CREATED);
    let keep_id = json(keep).await["id"].as_str().unwrap().to_owned();

    std::env::set_var("OCD_SHOTS_MAX_GB", "0.000000001");
    let latest = trade(&state, &session, false, 5_000).await;
    let last = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{latest}/attachments"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(last.status(), StatusCode::CREATED);

    let storage = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/storage",
                Vec::new(),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        storage["count"], 2,
        "the pinned and the starred file remain"
    );
    assert_eq!(storage["limitGb"], 0.000000001);
    let audited: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE action = 'journal.attachments.evict'")
            .fetch_one(&state.pool)
            .await
            .expect("audit");
    assert!(audited > 0, "the eviction is in the audit log");
    assert_eq!(files_under(&root).len(), 2);
    // The starred file survived every eviction.
    let kept = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/attachments/{keep_id}"),
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(kept.status(), StatusCode::OK);

    // 69.11: the budget is one user's. The owner keeps an unprotected file and
    // the limit sits above it but below owner+second: a box-wide eviction would
    // delete the owner's file on the second user's upload, his own must not.
    std::env::set_var("OCD_SHOTS_MAX_GB", "1");
    let legacy = trade(&state, &session, false, 6_000).await;
    let mine = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{legacy}/attachments"),
            png(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(mine.status(), StatusCode::CREATED);
    let legacy_id = json(mine).await["id"].as_str().unwrap().to_owned();

    // The limit is below one file, so the second user's own upload must be
    // evicted. A box-wide count would reach the owner's older unprotected file
    // first and delete that instead.
    std::env::set_var("OCD_SHOTS_MAX_GB", "0.000000001");

    let second = ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let second_session = login_as(&state, Some("second"), "pw2").await;
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, gross, commission, swap, net, source, created_at, updated_at, user_id) \
         VALUES ('trade-9', 'EURUSD', 'buy', 9_000, 'open', '0.0001', 1.0, 11000, 0, 0, 0, 0, \
         'manual', 1, 1, ?)",
    )
    .bind(second)
    .execute(&state.pool)
    .await
    .expect("second trade");
    let theirs = call(
        &state,
        request(
            Method::POST,
            "/api/journal/trades/trade-9/attachments",
            png(),
            Some(&second_session),
        ),
    )
    .await;
    assert_eq!(theirs.status(), StatusCode::CREATED);
    let theirs = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/storage",
                Vec::new(),
                Some(&second_session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        theirs["count"], 0,
        "the second user's own upload escaped his own budget: {theirs}"
    );
    let still_there = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/attachments/{legacy_id}"),
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(
        still_there.status(),
        StatusCode::OK,
        "the second user's upload evicted the owner's file"
    );
    let kept = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/attachments/{keep_id}"),
            Vec::new(),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(kept.status(), StatusCode::OK);

    std::env::remove_var("OCD_DATA_DIR");
    std::env::remove_var("OCD_SHOTS_MAX_GB");
    let _ = std::fs::remove_dir_all(&root);
}
