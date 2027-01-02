//! Deploy CLI: schema status before rollout, and the temporary smoke user
//! created and removed by `deploy/deploy.sh`.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ocd::{db, migration_check};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-deploy-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch");
    dir
}

fn ocd(db: &Path, args: &[&str], stdin: Option<&str>) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ocd"))
        .args(args)
        .env("OCD_DB", db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ocd");
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("write stdin");
    }
    child.wait_with_output().expect("wait ocd")
}

#[tokio::test]
async fn schema_status_reports_missing_behind_and_head() {
    let root = scratch("schema");
    let missing = root.join("missing.sqlite");
    let status = migration_check::schema_status(&missing)
        .await
        .expect("missing");
    assert!(!status.exists);
    assert!(!status.pending, "a fresh install has nothing to back up");
    assert_eq!(status.current, 0);
    assert!(status.head > 0);

    let path = root.join("ocd.sqlite");
    let head = migration_check::head_version();
    let pre = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .expect("open pre");
    let full = sqlx::migrate!("./migrations");
    let selected: Vec<sqlx::migrate::Migration> = full
        .iter()
        .filter(|migration| migration.version < head)
        .cloned()
        .collect();
    assert!(
        !selected.is_empty(),
        "need at least one migration before head"
    );
    let migrator = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(selected),
        ignore_missing: false,
        locking: false,
        no_tx: false,
    };
    migrator.run(&pre).await.expect("pre migrate");
    pre.close().await;

    let behind = migration_check::schema_status(&path).await.expect("behind");
    assert!(behind.exists);
    assert!(behind.pending, "the embedded head is ahead of the file");
    assert_eq!(behind.head, head);

    let pools = db::open(&path).await.expect("migrate head");
    pools.read.close().await;
    pools.write.close().await;
    let current = migration_check::schema_status(&path).await.expect("head");
    assert!(current.exists);
    assert!(!current.pending);
    assert_eq!(current.current, head);

    let output = ocd(&path, &["schema-status"], None);
    assert!(
        output.status.success(),
        "schema-status failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("exists=yes"), "{stdout}");
    assert!(stdout.contains(&format!("current={head}")), "{stdout}");
    assert!(stdout.contains(&format!("head={head}")), "{stdout}");
    assert!(stdout.contains("pending=no"), "{stdout}");
}

#[tokio::test]
async fn user_create_and_delete_cli_removes_rows_and_refuses_owner() {
    let root = scratch("user");
    let path = root.join("ocd.sqlite");
    {
        let pools = db::open(&path).await.expect("open");
        pools.read.close().await;
        pools.write.close().await;
    }

    let created = ocd(&path, &["user-create", "smoke_cli"], Some("smoke-pass\n"));
    assert!(
        created.status.success(),
        "user-create failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let pools = db::open(&path).await.expect("open");
    let pool = &pools.write;
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'smoke_cli'")
        .fetch_one(pool)
        .await
        .expect("temp user exists");
    sqlx::query(
        "INSERT INTO sessions (token, created_at, expires_at, user_id) VALUES ('s', 1, 2, ?)",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("session");
    sqlx::query("INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, 'k', 'v', 1, 1)")
        .bind(user_id)
        .execute(pool)
        .await
        .expect("kv");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, created_at, user_id) \
         VALUES ('acc_smoke', 'Smoke', 'paper', 'demo', 1, ?)",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("account");
    sqlx::query(
        "INSERT INTO lab_journal (account_id, ts, kind, body, user_id) \
         VALUES ('acc_smoke', 1, 'note', 'x', ?)",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("lab journal");
    sqlx::query(
        "INSERT INTO reconciliations (id, account_id, kind, subject, seen_at) \
         VALUES ('rec_smoke', 'acc_smoke', 'stuck_order', 'o1', 1)",
    )
    .execute(pool)
    .await
    .expect("reconciliation");
    pools.read.close().await;
    pools.write.close().await;

    let deleted = ocd(&path, &["user-delete", "smoke_cli"], None);
    assert!(
        deleted.status.success(),
        "user-delete failed: {}",
        String::from_utf8_lossy(&deleted.stderr)
    );

    let pools = db::open(&path).await.expect("open");
    let pool = &pools.write;
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .expect("users");
    assert_eq!(users, 0, "temp user row remains");
    for table in ["sessions", "kv", "accounts", "lab_journal"] {
        let (rows,): (i64,) =
            sqlx::query_as(&format!("SELECT COUNT(*) FROM {table} WHERE user_id = ?"))
                .bind(user_id)
                .fetch_one(pool)
                .await
                .expect("count owned");
        assert_eq!(rows, 0, "{table} rows of the temp user remain");
    }
    let reconciliations: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM reconciliations WHERE account_id = 'acc_smoke'")
            .fetch_one(pool)
            .await
            .expect("reconciliations");
    assert_eq!(reconciliations, 0, "account-owned system row remains");
    let owner: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE name = 'owner'")
        .fetch_one(pool)
        .await
        .expect("owner");
    assert_eq!(owner, 1, "the owner must stay");
    pools.read.close().await;
    pools.write.close().await;

    let refused = ocd(&path, &["user-delete", "owner"], None);
    assert!(!refused.status.success(), "owner deletion must be refused");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        combined.contains("refusing to delete the owner"),
        "{combined}"
    );
}
