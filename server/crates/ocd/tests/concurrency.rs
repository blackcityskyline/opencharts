//! 49.1 — a long read must not stop the writer.
//!
//! The pools are real: the test opens a file database through [`db::open`],
//! holds a read transaction on the read pool for three seconds and measures the
//! write pool meanwhile. The single-connection pool this replaced timed the
//! same write out at nginx's 60 s (48.4).

use std::time::{Duration, Instant};

use ocd::{db, AppState};
use sqlx::Acquire;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    dir.join("db.sqlite")
}

async fn seeded(name: &str) -> AppState {
    let path = scratch(name);
    let pools = db::open(&path).await.expect("db");
    let state = AppState::new(pools.write.clone(), "secret").with_reader(pools.read);
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, 'seed', '1', 1, 0)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("seed kv");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, source, created_at, updated_at) VALUES ('seed', 'EURUSD', 'buy', 0, 'open', \
         '1e-5', 1.0, 110000, 'manual', 0, 0)",
    )
    .execute(&state.pool)
    .await
    .expect("seed trade");
    state
}

#[tokio::test]
async fn a_three_second_read_leaves_the_writer_free() {
    let state = seeded("concurrency").await;
    let read = state.reader().clone();
    let reader = tokio::spawn(async move {
        let mut connection = read.acquire().await.expect("read connection");
        let mut transaction = connection.begin().await.expect("read transaction");
        let rows: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM trades")
            .fetch_one(&mut *transaction)
            .await
            .expect("count under the snapshot");
        assert_eq!(rows.0, 1);
        tokio::time::sleep(Duration::from_secs(3)).await;
        transaction.commit().await.expect("commit");
    });

    // Give the reader its snapshot before the writes are timed.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let started = Instant::now();
    let updated = sqlx::query("UPDATE kv SET rev = rev + 1 WHERE key = 'live'")
        .execute(&state.pool)
        .await
        .expect("kv write");
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO kv (user_id, key, value, rev, updated_at) \
             SELECT id, 'live', '1', 1, 0 FROM users ORDER BY id LIMIT 1",
        )
        .execute(&state.pool)
        .await
        .expect("kv write");
    }
    let kv_write = started.elapsed();

    let started = Instant::now();
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, source, created_at, updated_at) VALUES ('live', 'EURUSD', 'buy', 0, 'open', \
         '1e-5', 1.0, 110000, 'manual', 0, 0)",
    )
    .execute(&state.pool)
    .await
    .expect("journal insert");
    let journal_insert = started.elapsed();

    let started = Instant::now();
    let value: (String,) = sqlx::query_as("SELECT value FROM kv WHERE key = 'live'")
        .fetch_one(state.reader())
        .await
        .expect("kv read");
    let kv_read = started.elapsed();
    assert_eq!(value.0, "1");

    reader.await.expect("reader task");
    // A writer blocked on the three-second reader would take about three
    // seconds; two seconds tolerates loaded CI while proving it never blocked.
    let blocked = Duration::from_secs(2);
    assert!(kv_write < blocked, "kv write took {kv_write:?}");
    assert!(
        journal_insert < blocked,
        "journal insert took {journal_insert:?}"
    );
    assert!(kv_read < blocked, "kv read took {kv_read:?}");
}

#[tokio::test]
async fn the_read_pool_refuses_a_write() {
    let state = seeded("readonly").await;
    // A fresh connection from the read pool, not the shared writer.
    let result = sqlx::query("UPDATE kv SET value = '2' WHERE key = 'seed'")
        .execute(state.reader())
        .await;
    assert!(result.is_err(), "{result:?}");
}
