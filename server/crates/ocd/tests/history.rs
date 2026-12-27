//! 65.2 — the separate history store: one SQLite file per symbol and year,
//! immutable import batches, both sources on the same minute, and a manifest
//! whose hashes and coverage describe the files on disk.

use std::{fs, path::PathBuf, time::Duration};

use chrono::NaiveDate;

use ocd::{
    experiments::sha256_hex,
    history::{Bar, DatasetKind, HistoryStore, Manifest, NewBatch},
};
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-history-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar {
        ts,
        o: close - 0.1,
        h: close + 0.2,
        l: close - 0.3,
        c: close,
        v: 10.0,
        n_ticks: 7,
    }
}

fn batch<'a>(source: &'a str, batch_id: &'a str) -> NewBatch<'a> {
    NewBatch {
        source,
        venue: "test-venue",
        symbol_in_source: "EUR_USD",
        price_side: "mid",
        tf: "1m",
        batch_id,
        imported_at: 1_700_000_000,
    }
}

async fn open(path: &PathBuf) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .expect("open history file")
}

#[tokio::test]
async fn history_file_has_the_schema_and_one_file_per_symbol_year() {
    let root = temp("schema");
    let store = HistoryStore::new(&root);
    let outcome = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b1"),
            &[bar(1_704_067_200, 1.10), bar(1_704_067_260, 1.11)],
        )
        .await
        .expect("write batch");
    assert_eq!(outcome.bars, 2);
    assert_eq!(outcome.path, store.file_path("EURUSD", 2024));
    assert_ne!(
        store.file_path("EURUSD", 2024),
        store.file_path("EURUSD", 2025)
    );
    assert_ne!(
        store.file_path("EURUSD", 2024),
        store.file_path("GBPUSD", 2024)
    );

    let pool = open(&outcome.path).await;
    let bars_columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('bars') ORDER BY cid")
            .fetch_all(&pool)
            .await
            .expect("bars columns");
    assert_eq!(
        &bars_columns[..7],
        &["ts", "o", "h", "l", "c", "v", "n_ticks"]
    );
    let meta_columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('meta') ORDER BY cid")
            .fetch_all(&pool)
            .await
            .expect("meta columns");
    for column in [
        "source",
        "venue",
        "symbol_in_source",
        "price_side",
        "tf",
        "batch_id",
        "imported_at",
        "dataset_hash",
    ] {
        assert!(
            meta_columns.iter().any(|name| name == column),
            "{column} missing from {meta_columns:?}"
        );
    }
    let row: (i64, f64, f64, f64, f64, f64, i64) =
        sqlx::query_as("SELECT ts, o, h, l, c, v, n_ticks FROM bars ORDER BY ts")
            .fetch_one(&pool)
            .await
            .expect("bar row");
    assert_eq!(row.0, 1_704_067_200);
    assert!((row.4 - 1.10).abs() < 1e-12);
    assert_eq!(row.6, 7);
    let meta: (String, String, String, String, String, String, i64, String) = sqlx::query_as(
        "SELECT source, venue, symbol_in_source, price_side, tf, batch_id, imported_at, dataset_hash
         FROM meta",
    )
    .fetch_one(&pool)
    .await
    .expect("meta row");
    assert_eq!(meta.0, "dukascopy");
    assert_eq!(meta.1, "test-venue");
    assert_eq!(meta.2, "EUR_USD");
    assert_eq!(meta.3, "mid");
    assert_eq!(meta.4, "1m");
    assert_eq!(meta.5, "b1");
    assert_eq!(meta.6, 1_700_000_000);
    assert_eq!(meta.7, outcome.dataset_hash);
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await
        .expect("integrity");
    assert_eq!(integrity, "ok");
    pool.close().await;
}

#[tokio::test]
async fn a_batch_cannot_be_edited_or_extended() {
    let root = temp("immutable");
    let store = HistoryStore::new(&root);
    let outcome = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b1"),
            &[bar(1_704_067_200, 1.10)],
        )
        .await
        .expect("write batch");
    let pool = open(&outcome.path).await;
    for statement in [
        "UPDATE bars SET c = c + 1",
        "DELETE FROM bars",
        "UPDATE meta SET source = 'changed'",
        "DELETE FROM meta",
        "INSERT INTO bars (ts, o, h, l, c, v, n_ticks, batch_id)
         VALUES (1704067260, 1.2, 1.3, 1.1, 1.25, 1, 1, 'b1')",
        "INSERT OR REPLACE INTO meta (source, venue, symbol_in_source, price_side, tf,
         batch_id, imported_at, dataset_hash)
         VALUES ('changed', 'v', 'x', 'mid', '1m', 'b1', 1, 'bad')",
        "INSERT INTO meta (source, venue, symbol_in_source, price_side, tf,
         batch_id, imported_at, dataset_hash)
         VALUES ('dukascopy', 'v', 'EUR_USD', 'mid', '1m', 'empty-batch', 1, 'bad')",
    ] {
        let result = sqlx::query(statement).execute(&pool).await;
        assert!(result.is_err(), "immutable batch accepted `{statement}`");
    }
    let bars: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bars")
        .fetch_one(&pool)
        .await
        .expect("count");
    let metas: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
        .fetch_one(&pool)
        .await
        .expect("meta count");
    assert_eq!((bars, metas), (1, 1));
    pool.close().await;
}

#[tokio::test]
async fn two_sources_on_one_minute_coexist() {
    let root = temp("sources");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    let first = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b-duk"),
            &[bar(ts, 1.10)],
        )
        .await
        .expect("first source");
    let second = store
        .write_batch("EURUSD", 2024, &batch("ctrader", "b-ct"), &[bar(ts, 1.12)])
        .await
        .expect("second source");
    assert_eq!(first.path, second.path, "same symbol and year: one file");
    assert_ne!(first.dataset_hash, second.dataset_hash);

    let pool = open(&first.path).await;
    let rows: Vec<(String, f64)> = sqlx::query_as(
        "SELECT m.source, b.c FROM bars b JOIN meta m ON m.batch_id = b.batch_id
         WHERE b.ts = ? ORDER BY m.source",
    )
    .bind(ts)
    .fetch_all(&pool)
    .await
    .expect("rows");
    assert_eq!(
        rows,
        vec![("ctrader".to_owned(), 1.12), ("dukascopy".to_owned(), 1.10)]
    );
    let batches: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
        .fetch_one(&pool)
        .await
        .expect("batches");
    assert_eq!(batches, 2);
    pool.close().await;
}

#[tokio::test]
async fn manifest_lists_coverage_and_hashes_matching_the_files() {
    let root = temp("manifest");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b-duk"),
            &[bar(ts, 1.10), bar(ts + 60, 1.11)],
        )
        .await
        .expect("first batch");
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("ctrader", "b-ct"),
            &[bar(ts + 120, 1.12)],
        )
        .await
        .expect("second batch");
    store
        .write_batch(
            "GBPUSD",
            2024,
            &batch("dukascopy", "b-gbp"),
            &[bar(ts, 1.27)],
        )
        .await
        .expect("other file");

    let manifest: Manifest =
        serde_json::from_slice(&fs::read(store.manifest_path()).expect("manifest written"))
            .expect("manifest json");
    assert_eq!(manifest.version, 1);
    let sqlite_files: Vec<String> = fs::read_dir(&root)
        .expect("root")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "sqlite"))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(manifest.files.len(), sqlite_files.len());
    for entry in &manifest.files {
        assert!(
            sqlite_files.contains(&entry.path),
            "{} not on disk",
            entry.path
        );
        let path = root.join(&entry.path);
        let bytes = fs::read(&path).expect("file bytes");
        assert_eq!(entry.bytes, bytes.len() as u64);
        assert_eq!(entry.sha256, sha256_hex(&bytes));
        let pool = open(&path).await;
        let (from, to, bars): (Option<i64>, Option<i64>, i64) =
            sqlx::query_as("SELECT MIN(ts), MAX(ts), COUNT(*) FROM bars")
                .fetch_one(&pool)
                .await
                .expect("coverage");
        let sources: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT source FROM meta ORDER BY source")
                .fetch_all(&pool)
                .await
                .expect("sources");
        pool.close().await;
        assert_eq!(entry.coverage.from, from);
        assert_eq!(entry.coverage.to, to);
        assert_eq!(entry.coverage.bars, bars as u64);
        assert_eq!(entry.coverage.sources, sources);
    }
    let eur = manifest
        .files
        .iter()
        .find(|entry| entry.symbol == "EURUSD" && entry.year == 2024)
        .expect("EURUSD 2024 entry");
    assert_eq!(eur.coverage.from, Some(ts));
    assert_eq!(eur.coverage.to, Some(ts + 120));
    assert_eq!(eur.coverage.bars, 3);
    assert_eq!(
        eur.coverage.sources,
        vec!["ctrader".to_owned(), "dukascopy".to_owned()]
    );

    // A rebuild describes the same files identically.
    let rebuilt = store.rebuild_manifest().await.expect("rebuild");
    assert_eq!(rebuilt.files, manifest.files);
}

#[tokio::test]
async fn bars_must_belong_to_the_file_year_and_manifest_detects_unprovenanced_rows() {
    let root = temp("integrity");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    let next_year = 1_735_689_600; // 2025-01-01T00:00:00Z
    let error = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "outside"),
            &[bar(next_year, 1.10)],
        )
        .await
        .expect_err("a 2025 bar does not belong in EURUSD-2024.sqlite");
    assert!(error.contains("year") || error.contains("2024"), "{error}");
    let error = store
        .write_batch("EURUSD", 2024, &batch("dukascopy", "empty"), &[])
        .await
        .expect_err("an empty batch is refused");
    assert!(error.contains("one bar"), "{error}");
    let error = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "unsorted"),
            &[bar(ts + 60, 1.10), bar(ts, 1.11)],
        )
        .await
        .expect_err("unsorted bars are refused");
    assert!(error.contains("ascending"), "{error}");

    // Start from a valid file, then simulate an external writer with foreign
    // keys off that adds a bar without a metadata row. The manifest must not
    // bless it.
    let valid = store
        .write_batch("GBPUSD", 2024, &batch("dukascopy", "ok"), &[bar(ts, 1.27)])
        .await
        .expect("valid file");
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&valid.path)
            .foreign_keys(false),
    )
    .await
    .expect("open raw");
    let inserted = sqlx::query(
        "INSERT INTO bars (ts, o, h, l, c, v, n_ticks, batch_id)
         VALUES (?, 1.2, 1.3, 1.1, 1.25, 1, 1, 'orphan')",
    )
    .bind(ts + 60)
    .execute(&pool)
    .await
    .expect("raw orphan insert");
    assert_eq!(inserted.rows_affected(), 1);
    pool.close().await;
    let error = store
        .rebuild_manifest()
        .await
        .expect_err("an orphan bar must fail the manifest");
    assert!(
        error.contains("orphan") || error.contains("provenance") || error.contains("meta"),
        "{error}"
    );
}

#[tokio::test]
async fn paths_encode_symbols_and_dataset_hash_is_content_not_batch_metadata() {
    let root = temp("paths");
    let store = HistoryStore::new(&root);
    let encoded = store.file_path("binance:BTCUSDT", 2024);
    assert_eq!(
        encoded.file_name().and_then(|name| name.to_str()),
        Some("binance%3ABTCUSDT-2024.sqlite")
    );
    let traversal = store.file_path("../x", 2024);
    assert_eq!(traversal.parent(), Some(store.root()));
    assert_eq!(
        traversal.file_name().and_then(|name| name.to_str()),
        Some("..%2Fx-2024.sqlite")
    );

    let ts = 1_704_067_200;
    let first = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b-one"),
            &[bar(ts, 1.10)],
        )
        .await
        .expect("first");
    let second = store
        .write_batch(
            "EURUSD",
            2024,
            &NewBatch {
                batch_id: "b-two",
                imported_at: 1_800_000_000,
                ..batch("dukascopy", "b-two")
            },
            &[bar(ts, 1.10)],
        )
        .await
        .expect("second");
    assert_eq!(
        first.dataset_hash, second.dataset_hash,
        "batch id and import time are not data"
    );
    let changed = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b-three"),
            &[bar(ts, 1.11)],
        )
        .await
        .expect("changed price");
    assert_ne!(first.dataset_hash, changed.dataset_hash);
    let retried = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b-one"),
            &[bar(ts, 1.10)],
        )
        .await
        .expect("the same batch retried after a manifest failure is idempotent");
    assert_eq!(retried.dataset_hash, first.dataset_hash);
    let binance = store
        .write_batch(
            "binance:BTCUSDT",
            2024,
            &batch("fixture", "b-binance"),
            &[bar(ts, 42000.0)],
        )
        .await
        .expect("encoded symbol");
    assert_eq!(
        binance.path.file_name().and_then(|name| name.to_str()),
        Some("binance%3ABTCUSDT-2024.sqlite")
    );
    let manifest = store.rebuild_manifest().await.expect("manifest");
    assert!(manifest
        .files
        .iter()
        .any(|entry| entry.symbol == "binance:BTCUSDT" && entry.year == 2024));
}

#[tokio::test]
async fn a_crash_between_commit_and_manifest_is_reported_and_repaired_without_losing_data() {
    let root = temp("crash-manifest");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b1"),
            &[bar(ts + 60, 1.10)],
        )
        .await
        .expect("first batch");
    let stale_manifest = fs::read(store.manifest_path()).expect("first manifest");
    let second = store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b2"),
            &[bar(ts + 86_400 + 60, 1.11)],
        )
        .await
        .expect("second batch committed");
    // Simulate a process death after the SQLite commit and before the manifest
    // write: the file has both batches, the manifest lists only the first.
    fs::write(store.manifest_path(), &stale_manifest).expect("restore stale manifest");
    let data_before = fs::read(&second.path).expect("committed data");
    let data_hash = sha256_hex(&data_before);

    let restarted = HistoryStore::new(&root);
    let error = restarted
        .verify_manifest()
        .await
        .expect_err("a stale manifest must be reported, not trusted");
    assert!(
        error.contains("manifest") && (error.contains("mismatch") || error.contains("differ")),
        "{error}"
    );
    assert_eq!(
        fs::read(&second.path).expect("data still present"),
        data_before,
        "verification must not rewrite the data file"
    );

    let repaired = restarted
        .reconcile_manifest()
        .await
        .expect("reconcile the manifest from the files");
    let entry = repaired
        .files
        .iter()
        .find(|entry| entry.symbol == "EURUSD" && entry.year == 2024)
        .expect("EURUSD entry rebuilt from the committed file");
    assert_eq!(entry.coverage.bars, 2, "both committed batches are covered");
    assert_eq!(entry.sha256, data_hash);
    assert_eq!(entry.bytes, data_before.len() as u64);
    let on_disk: Manifest =
        serde_json::from_slice(&fs::read(restarted.manifest_path()).expect("manifest"))
            .expect("manifest json");
    assert_eq!(on_disk, repaired);
    restarted
        .verify_manifest()
        .await
        .expect("the manifest now matches the files");
    assert_eq!(
        fs::read(&second.path).expect("data still present"),
        data_before,
        "reconciliation must not rewrite or replace the data file"
    );

    let days = restarted
        .imported_days(
            "EURUSD",
            "dukascopy",
            NaiveDate::from_ymd_opt(2024, 1, 1).expect("date"),
            NaiveDate::from_ymd_opt(2024, 1, 2).expect("date"),
        )
        .await
        .expect("imported days");
    assert_eq!(
        days.len(),
        2,
        "the committed batches are known data, not foreign"
    );
    let pool = open(&second.path).await;
    let metas: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
        .fetch_one(&pool)
        .await
        .expect("meta count");
    let bars: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bars")
        .fetch_one(&pool)
        .await
        .expect("bars count");
    pool.close().await;
    assert_eq!((metas, bars), (2, 2));
}

#[tokio::test]
async fn cancelled_create_or_rename_leaves_no_unlisted_half_file() {
    let root = temp("partials");
    let store = HistoryStore::new(&root);
    fs::create_dir_all(&root).expect("root");
    let final_path = store.file_path("EURUSD", 2024);
    let partial = PathBuf::from(format!("{}.partial", final_path.display()));
    fs::write(&partial, b"uncommitted partial database").expect("partial");
    fs::write(root.join("manifest.json.tmp"), b"half manifest").expect("staging manifest");

    let reconciled = store
        .reconcile_manifest()
        .await
        .expect("reconcile partial files");
    assert!(!partial.exists(), "the abandoned partial file is removed");
    assert!(
        !root.join("manifest.json.tmp").exists(),
        "the stale staging manifest is removed"
    );
    assert!(
        !final_path.exists(),
        "a half-written database never appears at the final path"
    );
    assert!(reconciled.files.is_empty());

    // A valid committed file left under the staging name before its rename is
    // recovered, not discarded and not treated as foreign.
    let ts = 1_704_067_200;
    let valid = store
        .write_batch(
            "GBPUSD",
            2024,
            &batch("dukascopy", "gbp"),
            &[bar(ts + 60, 1.27)],
        )
        .await
        .expect("valid file");
    let gbp_final = valid.path;
    let gbp_partial = PathBuf::from(format!("{}.partial", gbp_final.display()));
    fs::rename(&gbp_final, &gbp_partial).expect("move committed file behind its rename");
    fs::remove_file(store.manifest_path()).expect("simulate crash before manifest");
    let recovered = HistoryStore::new(&root)
        .reconcile_manifest()
        .await
        .expect("recover the valid committed partial");
    assert!(!gbp_partial.exists());
    assert!(
        gbp_final.is_file(),
        "the committed file is restored to its final path"
    );
    let entry = recovered
        .files
        .iter()
        .find(|entry| entry.symbol == "GBPUSD" && entry.year == 2024)
        .expect("recovered entry");
    assert_eq!(entry.coverage.bars, 1);
    assert_eq!(
        entry.sha256,
        sha256_hex(&fs::read(&gbp_final).expect("recovered bytes"))
    );
    let pool = open(&gbp_final).await;
    let bars: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bars")
        .fetch_one(&pool)
        .await
        .expect("bars preserved");
    pool.close().await;
    assert_eq!(bars, 1);
}

#[tokio::test]
async fn a_second_writer_waits_and_does_not_delete_another_writers_partial() {
    let root = temp("write-lock");
    let store = HistoryStore::new(&root);
    fs::create_dir_all(&root).expect("root");
    // Writer A is in the middle of creating this file. It has no journal yet,
    // so the old recover_partials() would treat it as abandoned and delete it.
    let partial = PathBuf::from(format!(
        "{}.partial",
        store.file_path("EURUSD", 2024).display()
    ));
    fs::write(&partial, b"writer A's active partial database").expect("partial");
    // Simulate writer A holding the advisory root lock.
    let lock_path = root.join(".history.lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("lock file");
    lock.lock().expect("hold write lock");

    // Readers do not wait for the write lock.
    let reader = tokio::time::timeout(
        Duration::from_secs(2),
        store.imported_days(
            "EURUSD",
            "dukascopy",
            chrono::NaiveDate::from_ymd_opt(2024, 1, 1).expect("date"),
            chrono::NaiveDate::from_ymd_opt(2024, 1, 2).expect("date"),
        ),
    )
    .await
    .expect("a reader must not block on the write lock")
    .expect("reader");
    assert!(reader.is_empty());

    let mut second = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .write_batch(
                    "GBPUSD",
                    2024,
                    &batch("dukascopy", "gbp"),
                    &[bar(1_704_067_200, 1.27)],
                )
                .await
        }
    });
    let early = tokio::time::timeout(Duration::from_millis(150), &mut second).await;
    assert!(
        early.is_err(),
        "a second writer must wait for the root write lock"
    );
    assert!(
        partial.exists(),
        "the second writer deleted another writer's partial file"
    );

    lock.unlock().expect("release write lock");
    let written = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("the second writer resumes after release")
        .expect("join")
        .expect("write");
    assert!(written.path.is_file());
    assert!(
        !partial.exists(),
        "the abandoned invalid partial is now cleaned"
    );
}

#[tokio::test]
async fn a_legacy_history_file_without_kind_is_migrated_and_readable() {
    let root = temp("legacy-kind");
    fs::create_dir_all(&root).expect("root");
    let store = HistoryStore::new(&root);
    let path = store.file_path("EURUSD", 2024);
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .expect("old file");
    for statement in [
        "CREATE TABLE meta (
           source TEXT NOT NULL, venue TEXT NOT NULL, symbol_in_source TEXT NOT NULL,
           price_side TEXT NOT NULL, tf TEXT NOT NULL, batch_id TEXT PRIMARY KEY,
           imported_at INTEGER NOT NULL, dataset_hash TEXT NOT NULL
         )",
        "CREATE TABLE bars (
           ts INTEGER NOT NULL, o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL,
           c REAL NOT NULL, v REAL NOT NULL, n_ticks INTEGER NOT NULL,
           batch_id TEXT NOT NULL, PRIMARY KEY (batch_id, ts)
         )",
    ] {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("old schema");
    }
    sqlx::query(
        "INSERT INTO meta (source, venue, symbol_in_source, price_side, tf, batch_id,
                           imported_at, dataset_hash)
         VALUES ('dukascopy', 'test', 'EUR_USD', 'mid', '1m', 'old', 1, 'legacy-hash')",
    )
    .execute(&pool)
    .await
    .expect("old meta");
    sqlx::query(
        "INSERT INTO bars (ts, o, h, l, c, v, n_ticks, batch_id)
         VALUES (1704067260, 1.1, 1.2, 1.0, 1.15, 1, 1, 'old')",
    )
    .execute(&pool)
    .await
    .expect("old bar");
    pool.close().await;

    let series = store.list_series().await.expect("list legacy file");
    assert_eq!(series.len(), 1);
    assert_eq!(series[0].symbol, "EURUSD");
    assert_eq!(series[0].kind, DatasetKind::LiveExtendable);
    let bars = store
        .read_m1("EURUSD", "dukascopy", 1_704_067_200, 1_704_071_000)
        .await
        .expect("read legacy file");
    assert_eq!(bars.len(), 1);
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "new"),
            &[bar(1_704_067_320, 1.16)],
        )
        .await
        .expect("write migrates the legacy meta table");
}
