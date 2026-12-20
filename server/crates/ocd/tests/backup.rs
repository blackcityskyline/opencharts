//! 53.1 — `ocd backup create`: a consistent snapshot while the writer runs,
//! a manifest whose hashes match, the archive excluded unless asked for, and
//! no half snapshot when the database is missing.

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, backup, db, AppState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

/// A fresh directory per test: the box has one data dir, the tests do not.
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-backup-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn hash(path: &Path) -> String {
    Sha256::digest(fs::read(path).expect("read"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One row per table the snapshot must see: kv, the archive, an attachment.
async fn seed(pool: &sqlx::SqlitePool, data_dir: &Path) {
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, 'oc_sessions', '[]', 1, 0)",
    )
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("kv row");
    sqlx::query(
        "INSERT INTO archive_candles (source, symbol, ts, open, high, low, close, volume, tick_size) \
         VALUES ('oanda', 'EURUSD', 1, 1, 2, 0, 1, 1.0, '1e-5')",
    )
    .execute(pool)
    .await
    .expect("archive row");
    // The row is what the index lists; the trade it hangs off is not the
    // subject of this test (and the journal has its own FK tests).
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(pool)
        .await
        .expect("foreign keys off");
    let path = "attachments/2026/03/shot.png";
    fs::create_dir_all(data_dir.join("attachments/2026/03")).expect("attachment dir");
    fs::write(data_dir.join(path), b"png bytes").expect("attachment file");
    fs::create_dir_all(data_dir.join("lab")).expect("lab dir");
    fs::write(data_dir.join("lab/strategy.js"), b"strategy({});").expect("lab file");
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, mime, bytes) \
         VALUES ('a1', 't1', 'upload', ?, 'image/png', 999)",
    )
    .bind(path)
    .execute(pool)
    .await
    .expect("attachment row");
}

/// A writer that never stops, like the live server: the snapshot must be
/// consistent anyway, and every row committed before it started must be in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_is_consistent_under_a_running_writer() {
    let root = temp("consistent");
    let db_path = root.join("ocd.sqlite");
    let data_dir = root.join("data");
    let out = root.join("backups");
    let pools = db::open(&db_path).await.expect("open");
    seed(&pools.write, &data_dir).await;

    let writer = pools.write.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let task = tokio::spawn(async move {
        let mut round = 0_i64;
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = sqlx::query(
                "INSERT OR REPLACE INTO kv (key, value, rev, updated_at) VALUES ('busy', ?, 1, 0)",
            )
            .bind(round.to_string())
            .execute(&writer)
            .await;
            round += 1;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;

    let snapshot = backup::create(&db_path, &data_dir, &out, false)
        .await
        .expect("snapshot");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    task.await.expect("writer");

    // The manifest names the directory a pull will request: two snapshots in
    // one second must not both claim the unsuffixed name.
    assert_eq!(
        snapshot.dir.file_name().and_then(|name| name.to_str()),
        Some(snapshot.manifest.created_at.as_str())
    );
    // The copy opens, passes integrity_check, and carries the seeded rows.
    // Its hash is taken before anything opens it: `db::open` migrates and so
    // rewrites the file the manifest named.
    assert!(snapshot.dir.starts_with(&out), "{}", snapshot.dir.display());
    let copy = snapshot.dir.join("ocd.sqlite");
    let copied = hash(&copy);
    let check = db::open(&copy).await.expect("the copy opens");
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&check.read)
        .await
        .expect("integrity");
    assert_eq!(integrity, "ok");
    let seeded: String = sqlx::query_scalar("SELECT value FROM kv WHERE key = 'oc_sessions'")
        .fetch_one(&check.read)
        .await
        .expect("the row committed before the snapshot is in it");
    assert_eq!(seeded, "[]");

    // The archive is excluded by default: it can be fetched again.
    let archive: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM archive_candles")
        .fetch_one(&check.read)
        .await
        .expect("count");
    assert_eq!(archive, 0, "the archive is not in a default snapshot");

    // The manifest hashes the file it names, and lists the attachment by hash.
    let manifest = &snapshot.manifest;
    assert_eq!(manifest.files.len(), 1, "one database");
    let entry = &manifest.files[0];
    assert_eq!(entry.name, "ocd.sqlite");
    assert_eq!(entry.bytes, fs::metadata(&copy).expect("metadata").len());
    assert_eq!(entry.sha256, copied);
    assert_eq!(manifest.lab.len(), 1, "the lab archive is indexed");
    assert_eq!(
        manifest.bytes,
        entry.bytes + manifest.lab[0].bytes,
        "the total is the database plus the lab archive"
    );
    assert_eq!(
        manifest.attachments[0].bytes,
        fs::metadata(data_dir.join("attachments/2026/03/shot.png"))
            .expect("attachment metadata")
            .len(),
        "the attachment size comes from the file, not the stale row"
    );
    let migrated: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
            .fetch_one(&check.read)
            .await
            .expect("schema version");
    assert_eq!(manifest.schema_version, migrated, "{manifest:?}");
    assert_eq!(manifest.ocd_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest.attachments.len(), 1, "{manifest:?}");
    assert_eq!(manifest.attachments[0].name, "attachments/2026/03/shot.png");
    assert_eq!(
        manifest.attachments[0].sha256,
        hash(&data_dir.join("attachments/2026/03/shot.png"))
    );
    let written: backup::Manifest =
        serde_json::from_slice(&fs::read(snapshot.dir.join("manifest.json")).expect("manifest"))
            .expect("manifest json");
    assert_eq!(written.files[0].sha256, entry.sha256);

    // The archive row is there when it is asked for.
    let full = backup::create(&db_path, &data_dir, &out, true)
        .await
        .expect("snapshot with the archive");
    let full_db = db::open(&full.dir.join("ocd.sqlite")).await.expect("open");
    let archive: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM archive_candles")
        .fetch_one(&full_db.read)
        .await
        .expect("count");
    assert_eq!(archive, 1, "withArchive keeps the candles");
    assert!(full.manifest.with_archive);
}

/// A missing database is one clear error and no directory to pull.
#[tokio::test]
async fn a_missing_database_leaves_no_snapshot() {
    let root = temp("missing");
    let out = root.join("backups");
    let error = backup::create(&root.join("absent.sqlite"), &root.join("data"), &out, false)
        .await
        .expect_err("no database");
    assert!(error.to_string().contains("no database at"), "{error}");
    assert!(
        !out.exists() || fs::read_dir(&out).expect("read").next().is_none(),
        "a failed snapshot leaves nothing"
    );
}

/// The box keeps three; the pull (53.2) keeps the rest.
#[tokio::test]
async fn only_the_newest_three_snapshots_are_kept() {
    let root = temp("prune");
    let db_path = root.join("ocd.sqlite");
    let data_dir = root.join("data");
    let out = root.join("backups");
    db::open(&db_path).await.expect("open");
    fs::create_dir_all(&out).expect("backups");
    for day in 1..=4 {
        fs::create_dir_all(out.join(format!("2026-01-0{day}T00-00-00Z"))).expect("old");
    }
    fs::create_dir_all(out.join("not-a-snapshot")).expect("foreign dir");

    let snapshot = backup::create(&db_path, &data_dir, &out, false)
        .await
        .expect("snapshot");

    let mut left: Vec<String> = fs::read_dir(&out)
        .expect("read")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left.len(),
        4,
        "{left:?}: three snapshots plus the foreign dir"
    );
    assert!(left.contains(&snapshot.manifest.created_at), "{left:?}");
    assert!(left.contains(&"not-a-snapshot".to_owned()), "{left:?}");
    assert!(
        !left.contains(&"2026-01-01T00-00-00Z".to_owned()),
        "{left:?}"
    );
    assert!(
        !left.contains(&"2026-01-02T00-00-00Z".to_owned()),
        "{left:?}"
    );
}

fn request(method: Method, uri: &str, body: Option<Value>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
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

/// 53.4 — the Settings line reads the newest completed snapshot: an old one is
/// `stale`, a directory without a manifest is not a backup, and a fresh
/// snapshot clears it.
#[tokio::test]
async fn the_status_endpoint_reports_the_newest_snapshot_age() {
    let root = temp("status");
    let data = root.join("data");
    let backups = data.join("backups");
    let old = backups.join("2020-01-01T00-00-00Z");
    fs::create_dir_all(&old).expect("old snapshot");
    fs::write(
        old.join("manifest.json"),
        json!({"createdAt": "2020-01-01T00-00-00Z", "bytes": 4096}).to_string(),
    )
    .expect("manifest");
    // Newer by name, but half-written: no manifest, so not a backup.
    fs::create_dir_all(backups.join("2021-01-01T00-00-00Z")).expect("half snapshot");
    std::env::set_var("OCD_DATA_DIR", &data);

    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let stale = body_json(
        call(
            &state,
            request(
                Method::GET,
                "/api/admin/backup/status",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(stale["last"]["name"], "2020-01-01T00-00-00Z");
    assert_eq!(stale["last"]["bytes"], 4096);
    assert!(
        stale["ageSeconds"].as_i64().expect("age") > 5 * 365 * 86_400,
        "{stale}"
    );
    assert_eq!(stale["stale"], json!(true));
    assert_eq!(stale["staleAfterSeconds"], 3 * 86_400);

    // A real snapshot taken now is fresh.
    let db_path = root.join("ocd.sqlite");
    db::open(&db_path).await.expect("open").write.close().await;
    let fresh = backup::create(&db_path, &data, &backups, false)
        .await
        .expect("snapshot");
    let status = body_json(
        call(
            &state,
            request(
                Method::GET,
                "/api/admin/backup/status",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status["last"]["name"], fresh.manifest.created_at);
    assert!(status["ageSeconds"].as_i64().expect("age") <= 5, "{status}");
    assert_eq!(status["stale"], json!(false));

    // Two snapshots in one second are valid names too; the suffix is part of
    // the directory name. A foreign directory is never counted.
    let suffix = backups.join("2099-01-01T00-00-00Z-2");
    fs::create_dir_all(&suffix).expect("suffix snapshot");
    fs::write(
        suffix.join("manifest.json"),
        json!({"createdAt": "2099-01-01T00-00-00Z-2", "bytes": 7}).to_string(),
    )
    .expect("suffix manifest");
    let foreign = backups.join("abcd-ef-ghTij-kl-mnZ");
    fs::create_dir_all(&foreign).expect("foreign");
    fs::write(
        foreign.join("manifest.json"),
        json!({"createdAt": "2099-01-01T00-00-00Z", "bytes": 1}).to_string(),
    )
    .expect("foreign manifest");
    let status = body_json(
        call(
            &state,
            request(
                Method::GET,
                "/api/admin/backup/status",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status["last"]["name"], "2099-01-01T00-00-00Z-2", "{status}");

    // The snapshot route reads the running database's own path, not a
    // process-wide OCD_DB variable that may point somewhere else.
    let route_state = AppState::new(db::open(&db_path).await.expect("open").write, "secret");
    let route_session = login(&route_state).await;
    std::env::set_var("OCD_DB", root.join("elsewhere.sqlite"));
    let response = call(
        &route_state,
        request(
            Method::POST,
            "/api/admin/backup",
            None,
            Some(&route_session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let created = body_json(response).await;
    assert!(
        created["dir"]
            .as_str()
            .expect("dir")
            .starts_with(&data.display().to_string()),
        "{created}"
    );
    std::env::remove_var("OCD_DB");
    std::env::remove_var("OCD_DATA_DIR");
}
