//! 53.5 — the heartbeat runs on its own clock, and a source that stops
//! ticking is reported once, with one recovery message when it returns.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use ocd::{
    db, liveness,
    notifier::{Notification, Notifier, NotifierError, SendFuture},
    AppState,
};
use tokio::net::TcpListener;

/// A tiny HTTP server that counts requests and always answers 200.
async fn mock(counter: Arc<AtomicUsize>) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            counter.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buffer = [0_u8; 1024];
                let _ = socket.read(&mut buffer).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                    .await;
            });
        }
    });
    (addr, handle)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

async fn set_watch(state: &AppState, value: &str) {
    ocd::users::ensure_owner(&state.pool, &ocd::sources::owner())
        .await
        .expect("owner");
    let updated = sqlx::query(
        "UPDATE kv SET value = ?, rev = rev + 1, updated_at = ?, deleted = 0 WHERE key = ?",
    )
    .bind(value)
    .bind(now())
    .bind(liveness::SETTINGS_KEY)
    .execute(&state.pool)
    .await
    .expect("kv row");
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted) \
             SELECT id, ?, ?, 1, ?, 0 FROM users ORDER BY id LIMIT 1",
        )
        .bind(liveness::SETTINGS_KEY)
        .bind(value)
        .bind(now())
        .execute(&state.pool)
        .await
        .expect("kv row");
    }
}

async fn seed_source(state: &AppState) {
    let owner_id = ocd::users::ensure_owner(&state.pool, &ocd::sources::owner())
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, created_at, updated_at, user_id) \
         VALUES ('s1', ?, 'binance', 'binance', '', 1, NULL, 'ok', '[]', 1, 1, ?)",
    )
    .bind(ocd::sources::owner())
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("source row");
}

#[derive(Default)]
struct Capture(Arc<Mutex<Vec<String>>>);

impl Notifier for Capture {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a> {
        let messages = self.0.clone();
        Box::pin(async move {
            messages
                .lock()
                .expect("messages")
                .push(notification.message.clone());
            Ok::<(), NotifierError>(())
        })
    }
}

/// A dead endpoint is a log line, not a stopped heartbeat: the next beat hits
/// the live URL again as soon as Settings points back at it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_heartbeat_runs_on_schedule_and_survives_a_dead_endpoint() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let counter = Arc::new(AtomicUsize::new(0));
    let (addr, server) = mock(counter.clone()).await;
    set_watch(
        &state,
        &format!("{{\"heartbeatUrl\":\"http://{addr}/beat\"}}"),
    )
    .await;

    let task = tokio::spawn(liveness::run_heartbeat(
        state.clone(),
        Duration::from_millis(50),
    ));
    let mut beats = 0;
    for _ in 0..120 {
        beats = counter.load(Ordering::Relaxed);
        if beats >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(beats >= 2, "the heartbeat ran {beats} times");

    // Nothing listens on port 1: the connect fails at once.
    set_watch(&state, "{\"heartbeatUrl\":\"http://127.0.0.1:1/dead\"}").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = counter.load(Ordering::Relaxed);
    set_watch(
        &state,
        &format!("{{\"heartbeatUrl\":\"http://{addr}/beat\"}}"),
    )
    .await;
    let mut after = before;
    for _ in 0..120 {
        after = counter.load(Ordering::Relaxed);
        if after > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(after > before, "the task stopped after a failed beat");
    task.abort();
    server.abort();
}

/// Silence past the configured window is one message; the first tick is one
/// recovery. The next polls send nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_source_is_reported_once_and_its_return_once() {
    let capture = Capture::default();
    let messages = capture.0.clone();
    let state = AppState::new(db::open_memory().await.expect("db"), "secret")
        .with_notifiers(vec![Arc::new(capture)]);
    seed_source(&state).await;
    set_watch(&state, "{\"sourceTimeoutSeconds\":1}").await;

    let task = tokio::spawn(liveness::run_outages(
        state.clone(),
        Duration::from_millis(50),
    ));

    let mut first = Vec::new();
    for _ in 0..200 {
        first = messages.lock().expect("messages").clone();
        if !first.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].contains("binance:") && first[0].contains("no tick"),
        "{first:?}"
    );

    // Several polls later: still one message, not one per poll.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(messages.lock().expect("messages").len(), 1);

    // A tick ends the outage, exactly once (the feed keys the clock by the
    // registry row id, 53.5).
    state.record_tick("s1");
    let mut second = Vec::new();
    for _ in 0..200 {
        second = messages.lock().expect("messages").clone();
        if second.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(second.len(), 2, "{second:?}");
    assert!(second[1].contains("ticks are back"), "{second:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(messages.lock().expect("messages").len(), 2, "no repeat");
    task.abort();
}
