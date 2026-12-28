//! 73.16 — table-rebuild migrations keep their child rows, and the deploy
//! check refuses a backup copy whose migration lost rows.

use std::{fs, path::Path};

use ocd::{
    db,
    migration_check::{self, RowCounts},
};
use serde_json::json;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    SqlitePool,
};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-migrations-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch");
    dir
}

async fn open_file(path: &Path) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await
        .expect("open file")
}

/// Build the database through one old schema, the way the box stood before
/// the migration under test.
async fn migrate_to(pool: &SqlitePool, upto: i64) {
    let full = sqlx::migrate!("./migrations");
    let selected: Vec<sqlx::migrate::Migration> = full
        .iter()
        .filter(|migration| migration.version <= upto)
        .cloned()
        .collect();
    assert_eq!(
        selected.last().map(|migration| migration.version),
        Some(upto),
        "pre-migration set is incomplete"
    );
    let migrator = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(selected),
        ignore_missing: false,
        locking: false,
        no_tx: false,
    };
    migrator.run(pool).await.expect("pre-migration");
}

/// Every row of `table` as quoted text, sorted, so a value change in any
/// column is visible.
async fn snapshot(pool: &SqlitePool, table: &str) -> Vec<String> {
    let columns: Vec<String> =
        sqlx::query_scalar(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .fetch_all(pool)
            .await
            .expect("columns");
    let quoted = columns
        .iter()
        .map(|column| format!("quote(\"{}\")", column.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" || '|' || ");
    let mut rows: Vec<String> = sqlx::query_scalar(&format!("SELECT {quoted} FROM {table}"))
        .fetch_all(pool)
        .await
        .expect("rows");
    rows.sort();
    rows
}

async fn count(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .expect("count")
}

/// Schema 54 with one user, one trade and every child row that cascades from
/// the trade: fills, a tag, a note, an attachment and an import ledger row.
async fn seed_schema_54(path: &Path) {
    let pool = open_file(path).await;
    migrate_to(&pool, 54).await;
    sqlx::query(
        "INSERT INTO users (id, name, password_hash, created_at, disabled) \
         VALUES (1, 'owner', '', 1, 0)",
    )
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO trades (\
             id, account_id, external_ref, symbol, side, opened_at, closed_at, status, \
             tick_size, lots_total, entry_avg, exit_avg, initial_stop, initial_take, \
             risk_amount, gross, commission, swap, net, r_multiple, mae, mfe, session, \
             weekday, setup, rating, starred, source, plan_id, created_at, updated_at, \
             pending_context, view_state, close_time_unknown, run_id, user_id, \
             costs_unknown, entry_time_unknown\
         ) VALUES (\
             't1', 'acc1', 'ext1', 'EURUSD', 'buy', 1700000000, 1700003600, 'closed', \
             '1e-5', 0.25, 110000, 110500, 109000, 112000, \
             25.5, 125.0, -2.5, 0.75, 123.25, 2.4, -30, 180, 'london', \
             3, 'breakout', 4, 1, 'broker', 'plan-1', 1700000001, 1700003601, \
             1, '{\"theme\":\"dark\"}', 1, 'run-1', 1, \
             1, 0\
         )",
    )
    .execute(&pool)
    .await
    .expect("trade");
    for (id, ts, kind, side, price, lots, gross, commission, swap) in [
        (
            1,
            1700000000_i64,
            "entry",
            "buy",
            110000_i64,
            0.25,
            0.0,
            -1.25,
            0.0,
        ),
        (
            2,
            1700003600_i64,
            "exit",
            "sell",
            110500_i64,
            0.25,
            125.0,
            -1.25,
            0.75,
        ),
    ] {
        sqlx::query(
            "INSERT INTO trade_fills \
             (id, trade_id, ts, kind, side, price, lots, gross, commission, swap, user_id) \
             VALUES (?, 't1', ?, ?, ?, ?, ?, ?, ?, ?, 1)",
        )
        .bind(id)
        .bind(ts)
        .bind(kind)
        .bind(side)
        .bind(price)
        .bind(lots)
        .bind(gross)
        .bind(commission)
        .bind(swap)
        .execute(&pool)
        .await
        .expect("fill");
    }
    sqlx::query(
        "INSERT INTO tags (id, name, color, user_id) VALUES ('tag1', 'breakout', '#ff0000', 1)",
    )
    .execute(&pool)
    .await
    .expect("tag");
    sqlx::query("INSERT INTO trade_tags (trade_id, tag_id, user_id) VALUES ('t1', 'tag1', 1)")
        .execute(&pool)
        .await
        .expect("trade tag");
    sqlx::query(
        "INSERT INTO notes (id, trade_id, ts, body_md, user_id) \
         VALUES ('n1', 't1', 1700003600, 'clean break', 1)",
    )
    .execute(&pool)
    .await
    .expect("note");
    sqlx::query(
        "INSERT INTO attachments \
         (id, trade_id, kind, path, tf, taken_at, mime, bytes, caption, pinned, user_id) \
         VALUES ('a1', 't1', 'upload', 'attachments/2026/01/shot.png', 'M15', 1700003600, \
                 'image/png', 42, 'entry', 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("attachment");
    sqlx::query(
        "INSERT INTO import_rows (account_id, hash, trade_id, imported_at, user_id) \
         VALUES ('acc1', 'hash-1', 't1', 1700003600, 1)",
    )
    .execute(&pool)
    .await
    .expect("import row");
    pool.close().await;
}

#[tokio::test]
async fn rebuild_trades_keeps_every_child_row_and_directory_index_and_cascade() {
    let root = scratch("trades");
    let path = root.join("ocd.sqlite");
    seed_schema_54(&path).await;

    let pre = open_file(&path).await;
    let tables = [
        "trades",
        "trade_fills",
        "trade_tags",
        "notes",
        "attachments",
        "import_rows",
    ];
    let mut before = Vec::new();
    for table in tables {
        before.push(snapshot(&pre, table).await);
    }
    assert_eq!(before[0].len(), 1, "one trade");
    assert_eq!(before[1].len(), 2, "two fills");
    for table in &tables[2..] {
        assert_eq!(snapshot(&pre, table).await.len(), 1, "{table} row");
    }
    pre.close().await;

    let pools = db::open(&path).await.expect("migrate to head");
    let pool = &pools.write;
    for (index, table) in tables.iter().enumerate() {
        assert_eq!(
            snapshot(pool, table).await,
            before[index],
            "{table} changed during the trades rebuild"
        );
    }

    let indexes: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_index_list('trades') ORDER BY name")
            .fetch_all(pool)
            .await
            .expect("indexes");
    assert_eq!(indexes.len(), 5, "{indexes:?}");
    for expected in [
        "trades_account_external",
        "trades_opened_at",
        "trades_run_id",
        "trades_user",
    ] {
        assert!(
            indexes.iter().any(|name| name == expected),
            "missing {expected}: {indexes:?}"
        );
    }
    assert!(
        indexes
            .iter()
            .any(|name| name.starts_with("sqlite_autoindex_trades_")),
        "missing primary-key index: {indexes:?}"
    );

    sqlx::query(
        "INSERT INTO links \
         (user_id, from_kind, from_id, to_kind, to_id, kind, created_by, created_at) \
         VALUES (1, 'run', 'run-1', 'trade', 't1', 'tested', 'engine', 1)",
    )
    .execute(pool)
    .await
    .expect("link");
    assert_eq!(count(pool, "links").await, 1, "the seeded link exists");
    sqlx::query("DELETE FROM trades WHERE id = 't1'")
        .execute(pool)
        .await
        .expect("delete trade");
    for table in &tables[1..] {
        assert_eq!(count(pool, table).await, 0, "{table} did not cascade");
    }
    assert_eq!(
        count(pool, "links").await,
        0,
        "the trade link did not cascade"
    );
}

#[tokio::test]
async fn rebuild_scripts_keeps_every_script_version_and_cascade() {
    let root = scratch("scripts");
    let path = root.join("ocd.sqlite");
    let pre = open_file(&path).await;
    migrate_to(&pre, 47).await;
    sqlx::query(
        "INSERT INTO users (id, name, password_hash, created_at, disabled) \
         VALUES (1, 'owner', '', 1, 0)",
    )
    .execute(&pre)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO scripts (id, user_id, name, kind, applied_version, created_at) \
         VALUES ('s1', 1, 'Breakout', 'indicator', 2, 10)",
    )
    .execute(&pre)
    .await
    .expect("script");
    sqlx::query(
        "INSERT INTO script_versions \
         (id, user_id, script_id, number, source, message, author, parent, sha256, label, created_at) \
         VALUES ('v1', 1, 's1', 1, 'plot(1)', 'first', 'owner', NULL, 'hash-1', 'stable', 11), \
                ('v2', 1, 's1', 2, 'plot(2)', 'second', 'owner', 1, 'hash-2', NULL, 12)",
    )
    .execute(&pre)
    .await
    .expect("versions");
    let before_scripts: Vec<String> = sqlx::query_scalar(
        "SELECT quote(id) || '|' || quote(user_id) || '|' || quote(name) || '|' || \
                quote(kind) || '|' || quote(applied_version) || '|' || quote(created_at) \
         FROM scripts ORDER BY id",
    )
    .fetch_all(&pre)
    .await
    .expect("scripts before");
    let before_versions = snapshot(&pre, "script_versions").await;
    assert_eq!(before_versions.len(), 2);
    pre.close().await;

    let pools = db::open(&path).await.expect("migrate to head");
    let pool = &pools.write;
    let after_scripts: Vec<String> = sqlx::query_scalar(
        "SELECT quote(id) || '|' || quote(user_id) || '|' || quote(name) || '|' || \
                quote(kind) || '|' || quote(applied_version) || '|' || quote(created_at) \
         FROM scripts ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("scripts after");
    assert_eq!(
        after_scripts, before_scripts,
        "scripts changed during the rebuild"
    );
    assert_eq!(
        snapshot(pool, "script_versions").await,
        before_versions,
        "script_versions changed during the rebuild"
    );
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master \
         WHERE type = 'index' AND name NOT LIKE 'sqlite_%' \
           AND tbl_name IN ('scripts', 'script_versions') \
         ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .expect("script indexes");
    assert_eq!(
        indexes,
        vec![
            "script_versions_script",
            "script_versions_user",
            "scripts_user"
        ],
        "the rebuild lost a script index"
    );

    sqlx::query(
        "INSERT INTO script_apply_requests \
         (id, user_id, script_id, version, requested_by, state, created_at) \
         VALUES ('r1', 1, 's1', 2, 'agent', 'pending', 20)",
    )
    .execute(pool)
    .await
    .expect("apply request");
    sqlx::query(
        "INSERT INTO script_alert_fired (user_id, script_id, alert_key, bar_time, fired_at) \
         VALUES (1, 's1', 'k', 100, 101)",
    )
    .execute(pool)
    .await
    .expect("fired alert");
    sqlx::query("DELETE FROM scripts WHERE id = 's1'")
        .execute(pool)
        .await
        .expect("delete script");
    for table in [
        "scripts",
        "script_versions",
        "script_apply_requests",
        "script_alert_fired",
    ] {
        assert_eq!(count(pool, table).await, 0, "{table} did not cascade");
    }
}

#[tokio::test]
async fn the_deploy_check_fails_on_a_copy_whose_migration_dropped_rows() {
    let root = scratch("lost");
    let source = root.join("backup.sqlite");
    seed_schema_54(&source).await;
    let lost = root.join("lost.sqlite");
    fs::copy(&source, &lost).expect("fake lost-row copy");

    // The deliberately broken variant: the migrations run while foreign keys
    // are on, so 0055's DROP TABLE cascades the children away.
    let broken = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&lost)
                .create_if_missing(false)
                .foreign_keys(true),
        )
        .await
        .expect("open lost copy");
    let before = RowCounts::read(&broken).await.expect("counts before");
    sqlx::migrate!("./migrations")
        .run(&broken)
        .await
        .expect("broken migration");
    let after = RowCounts::read(&broken).await.expect("counts after");
    broken.close().await;
    assert_eq!(before.trades, 1);
    assert_eq!(before.trade_fills, 2);
    assert_eq!(after.trade_fills, 0, "the broken copy must lose its fills");
    let error = migration_check::ensure_same_counts(before, after)
        .expect_err("a copy that lost rows must fail the check");
    let message = error.to_string();
    assert!(
        message.contains("trade_fills") && message.contains("notes"),
        "{message}"
    );

    // The real check migrates a copy of the backup, never the backup itself,
    // and the CLI exits zero for a healthy copy.
    let counts = migration_check::check_copy(&source)
        .await
        .expect("healthy copy passes");
    assert_eq!(counts.trade_fills, 2);
    assert_eq!(counts.notes, 1);
    let original = open_file(&source).await;
    let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(&original)
        .await
        .expect("source version");
    assert_eq!(version, 54, "the backup file was migrated in place");
    assert_eq!(count(&original, "trade_fills").await, 2);
    original.close().await;

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd"))
        .arg("migrate-check")
        .arg(&source)
        .output()
        .expect("run ocd migrate-check");
    assert!(
        output.status.success(),
        "migrate-check failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("trade_fills=2"), "{stdout}");
}

#[tokio::test]
async fn the_check_and_cli_refuse_a_file_that_is_not_a_migrated_ocd_database() {
    let root = scratch("empty");
    let empty = root.join("empty.sqlite");
    fs::write(&empty, b"").expect("empty database file");

    let error = migration_check::check_copy(&empty)
        .await
        .expect_err("an empty file must not pass as a migrated backup");
    assert!(
        error.to_string().contains("not a migrated ocd database"),
        "{error}"
    );

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd"))
        .arg("migrate-check")
        .arg(&empty)
        .output()
        .expect("run ocd migrate-check");
    assert!(
        !output.status.success(),
        "migrate-check accepted an empty file"
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("not a migrated ocd database"),
        "{combined}"
    );
}

fn write_snapshot_manifest(dir: &Path, created_at: &str, database: &str) {
    let manifest = json!({
        "createdAt": created_at,
        "schemaVersion": 54,
        "ocdVersion": "0.1.0",
        "withArchive": false,
        "files": [{ "name": database, "bytes": 1, "sha256": "00" }],
        "bytes": 1,
    });
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).expect("manifest"),
    )
    .expect("manifest file");
}

#[tokio::test]
async fn migrate_check_without_a_path_uses_the_newest_snapshot_manifest_database() {
    let root = scratch("latest");
    let backups = root.join("backups");

    // The newer snapshot is created first, with a non-default database name.
    let newer = backups.join("2026-12-28T00-00-00Z-2");
    fs::create_dir_all(&newer).expect("newer snapshot");
    seed_schema_54(&newer.join("custom.sqlite")).await;
    write_snapshot_manifest(&newer, "2026-12-28T00-00-00Z-2", "custom.sqlite");

    // Its mtime is deliberately older than the stale base snapshot, which is
    // not a database and must never be chosen over the `-2` snapshot.
    let stale = backups.join("2026-12-28T00-00-00Z");
    fs::create_dir_all(&stale).expect("stale snapshot");
    fs::write(stale.join("custom.sqlite"), b"not a database").expect("stale db");
    write_snapshot_manifest(&stale, "2026-12-28T00-00-00Z", "custom.sqlite");

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd"))
        .arg("migrate-check")
        .env("OCD_DATA_DIR", &root)
        .output()
        .expect("run ocd migrate-check");
    assert!(
        output.status.success(),
        "migrate-check failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("trade_fills=2"), "{stdout}");

    let empty_data = root.join("empty-data");
    fs::create_dir_all(empty_data.join("backups")).expect("empty backups");
    let missing = std::process::Command::new(env!("CARGO_BIN_EXE_ocd"))
        .arg("migrate-check")
        .env("OCD_DATA_DIR", &empty_data)
        .output()
        .expect("run ocd migrate-check without a snapshot");
    assert!(!missing.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&missing.stdout),
        String::from_utf8_lossy(&missing.stderr)
    );
    assert!(combined.contains("no backup snapshot"), "{combined}");
}
