//! 53.3 — the full round trip: the box snapshots itself, the laptop pulls it
//! through the same fake `ssh` the pull tests use, restores it, and the
//! restored data directory opens with the server's own key and secret store.
//!
//! The "restored server starts" half is `db::open` + `SecretStore::from_file`
//! on the restored directory, which is exactly what `run()` does at boot after
//! `Config::from_env`; spawning a server and a port in CI would add nothing.

use std::{
    fs,
    future::Future,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

use ocd::secrets::SecretStore;

/// `OCD_DB` and `OCD_DATA_DIR` are process-wide and the fake `ssh` inherits
/// them, so the two tests that set them take turns.
static ENV: Mutex<()> = Mutex::new(());

const KEY: [u8; 32] = [7; 32];
const PASSPHRASE: &str = "a long passphrase for the laptop";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-roundtrip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(future)
}

/// A fake ssh that ignores the host and runs the command locally: the pull's
/// argv is unchanged, the box binary really runs.
fn fake_ssh(root: &Path) -> PathBuf {
    let path = root.join("ssh");
    // Write, seal and only then rename into the executable name, so no fork
    // can inherit a writable descriptor to a path another thread execs.
    let staging = root.join("ssh.staging");
    fs::write(&staging, "#!/bin/sh\nshift\nexec sh -c \"$*\"\n").expect("script");
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o755)).expect("mode");
    fs::rename(&staging, &path).expect("install ssh");
    path
}

async fn seed(path: &Path) -> String {
    let pools = ocd::db::open(path).await.expect("the box's database");
    let pool = pools.write.clone();
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total,
         entry_avg, source, created_at, updated_at)
         VALUES ('t1', 'EURUSD', 'buy', 1, 'closed', '0.00001', 1, 108000, 'manual', 1, 2)",
    )
    .execute(&pool)
    .await
    .expect("trade");
    sqlx::query("INSERT INTO notes (id, trade_id, ts, body_md) VALUES ('n1', 't1', 3, 'ok')")
        .execute(&pool)
        .await
        .expect("note");
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, mime, bytes)
         VALUES ('a1', 't1', 'upload', 'attachments/2026/12/shot.png', 'image/png', 9)",
    )
    .execute(&pool)
    .await
    .expect("attachment");
    sqlx::query(
        "INSERT INTO sources (id, kind, label, created_at, updated_at)
         VALUES ('s1', 'oanda', 'practice', 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("source");
    // 69.7: a live box stores a credential under its owner's key, so the
    // round trip proves that shape survives, not only a version-0 row.
    let owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&pool)
        .await
        .expect("owner");
    let id = SecretStore::for_tests(KEY, pool.clone())
        .put(Some(owner), "sk-live-1234567890")
        .await
        .expect("secret");
    pools.read.close().await;
    pools.write.close().await;
    id
}

#[test]
fn a_snapshot_goes_box_to_laptop_to_a_starting_server() {
    let _guard = ENV.lock().expect("env lock");
    let root = temp("roundtrip");
    let data = root.join("box");
    fs::create_dir_all(data.join("attachments/2026/12")).expect("data dir");
    let db = data.join("ocd.sqlite");
    let id = run(seed(&db));
    fs::write(data.join("master.key"), KEY).expect("master key");
    fs::write(data.join("attachments/2026/12/shot.png"), b"png bytes").expect("attachment");
    // The experiment repository of 56.8 travels in one tar, history included.
    fs::create_dir_all(data.join("lab/.git")).expect("lab git");
    fs::create_dir_all(data.join("lab/strategies")).expect("lab strategies");
    fs::write(data.join("lab/.git/HEAD"), b"ref: refs/heads/main\n").expect("git head");
    fs::write(data.join("lab/strategies/scalp.js"), b"strategy({});").expect("strategy file");

    let backups = root.join("laptop");
    fs::create_dir_all(&backups).expect("laptop");
    let ssh = fake_ssh(&root);
    let boxed = env!("CARGO_BIN_EXE_ocd");
    std::env::set_var("OCD_DB", &db);
    std::env::set_var("OCD_DATA_DIR", &data);

    let pull = ocd_cli::backup::pull(&ocd_cli::backup::Options {
        ssh: ocd_cli::backup::Ssh::with_binary(ssh.display().to_string(), "box"),
        local: backups.clone(),
        remote_cmd: format!("'{}'", boxed),
        remote_dir: data.display().to_string(),
        remote_key: data.join("master.key").display().to_string(),
        key_file: backups.join("master.key.enc"),
        passphrase: Some(PASSPHRASE.to_owned()),
    })
    .expect("pull");
    assert_eq!(
        pull.fetched, 3,
        "the database, the attachment and the lab tar"
    );
    assert!(pull.key_written);

    let snapshot = backups.join(&pull.snapshot);
    let store = backups.join("attachments");
    let verified = ocd_cli::restore::verify(&snapshot, Some(&store)).expect("verify");
    assert_eq!(verified.attachments, Some(1));
    let expected = (
        1_i64, // trades
        1_i64, // notes
        1_i64, // attachments
        1_i64, // sources
    );
    assert_eq!(
        (
            verified.databases[0].1.trades,
            verified.databases[0].1.notes,
            verified.databases[0].1.attachments,
            verified.databases[0].1.sources
        ),
        expected
    );

    let restored = root.join("restored");
    let report = ocd_cli::restore::restore(&ocd_cli::restore::Options {
        snapshot: snapshot.clone(),
        to: restored.clone(),
        store: store.clone(),
        key_file: backups.join("master.key.enc"),
        passphrase: Some(PASSPHRASE.to_owned()),
        force: false,
    })
    .expect("restore");
    assert_eq!(report.files, 1);
    assert_eq!(report.attachments, 1);
    assert_eq!(
        (
            report.databases[0].1.trades,
            report.databases[0].1.notes,
            report.databases[0].1.attachments,
            report.databases[0].1.sources
        ),
        expected,
        "the restored counts equal the box's"
    );
    assert_eq!(
        fs::read(restored.join("attachments/2026/12/shot.png")).expect("attachment"),
        b"png bytes"
    );
    assert_eq!(
        fs::read(restored.join("lab/strategies/scalp.js")).expect("restored strategy"),
        b"strategy({});",
        "the experiment repository survives the round trip"
    );
    assert_eq!(
        fs::read(restored.join("lab/.git/HEAD")).expect("restored git head"),
        b"ref: refs/heads/main\n",
        "the history travels, not only the working tree"
    );
    let mode = fs::metadata(restored.join("master.key"))
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "the restored key is private");

    // The restored server starts: its database opens, its key file is the
    // box's, and a stored secret decrypts.
    let pools = run(ocd::db::open(&restored.join("ocd.sqlite"))).expect("restored db");
    let secrets =
        SecretStore::from_file(&restored.join("master.key"), pools.write.clone()).expect("store");
    let owner: i64 =
        run(sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1").fetch_one(&pools.write))
            .expect("owner");
    let plain = run(secrets.get(Some(owner), &id))
        .expect("get")
        .expect("the secret");
    assert_eq!(plain, "sk-live-1234567890");
    run(pools.write.close());

    // A non-empty destination needs `force`, and `force` still restores.
    let again = ocd_cli::restore::restore(&ocd_cli::restore::Options {
        snapshot: snapshot.clone(),
        to: restored.clone(),
        store: store.clone(),
        key_file: backups.join("master.key.enc"),
        passphrase: Some(PASSPHRASE.to_owned()),
        force: false,
    });
    assert!(
        matches!(again, Err(ocd_cli::restore::RestoreError::NotEmpty(_))),
        "{again:?}"
    );
    // A leftover WAL from the directory being replaced must not be replayed
    // into the restored database, and unrelated stale files do not survive
    // a forced restore either.
    fs::write(restored.join("ocd.sqlite-wal"), b"stale").expect("stale wal");
    fs::write(restored.join("stale.txt"), b"old").expect("stale file");
    ocd_cli::restore::restore(&ocd_cli::restore::Options {
        snapshot: snapshot.clone(),
        to: restored.clone(),
        store: store.clone(),
        key_file: backups.join("master.key.enc"),
        passphrase: Some(PASSPHRASE.to_owned()),
        force: true,
    })
    .expect("force restores over it");
    assert!(
        !restored.join("ocd.sqlite-wal").exists(),
        "a stale wal is removed, not replayed"
    );
    assert!(
        !restored.join("stale.txt").exists(),
        "a forced restore replaces the destination instead of mixing old files in"
    );

    // A damaged attachment in the store fails `verify`, so the CLI's
    // `Some(store)` is a real check and not a silent skip.
    let manifest: ocd_cli::backup::Manifest =
        serde_json::from_slice(&fs::read(snapshot.join("manifest.json")).expect("manifest"))
            .expect("manifest json");
    let attachment = store.join(&manifest.attachments[0].sha256);
    let mut bytes = fs::read(&attachment).expect("attachment");
    bytes[0] ^= 1;
    fs::write(&attachment, bytes).expect("damage");
    let error = ocd_cli::restore::verify(&snapshot, Some(&store)).expect_err("damaged");
    assert!(
        error.to_string().contains("does not match its hash"),
        "{error}"
    );
}

/// A snapshot whose bytes no longer hash is refused before anything is opened.
#[test]
fn verify_refuses_an_edited_database() {
    let _guard = ENV.lock().expect("env lock");
    let root = temp("edited");
    let data = root.join("box");
    fs::create_dir_all(&data).expect("data dir");
    let db = data.join("ocd.sqlite");
    run(seed(&db));
    fs::write(data.join("master.key"), KEY).expect("master key");
    std::env::set_var("OCD_DB", &db);
    std::env::set_var("OCD_DATA_DIR", &data);

    let backups = root.join("laptop");
    let pulled = ocd_cli::backup::pull(&ocd_cli::backup::Options {
        ssh: ocd_cli::backup::Ssh::with_binary(fake_ssh(&root).display().to_string(), "box"),
        local: backups.clone(),
        remote_cmd: format!("'{}'", env!("CARGO_BIN_EXE_ocd")),
        remote_dir: data.display().to_string(),
        remote_key: data.join("master.key").display().to_string(),
        key_file: backups.join("master.key.enc"),
        passphrase: Some(PASSPHRASE.to_owned()),
    })
    .expect("pull");
    let snapshot = backups.join(&pulled.snapshot);
    let database = snapshot.join("ocd.sqlite");
    let mut bytes = fs::read(&database).expect("database");
    bytes[100] ^= 1;
    fs::write(&database, bytes).expect("edit");

    let error = ocd_cli::restore::verify(&snapshot, None).expect_err("edited");
    assert!(
        error
            .to_string()
            .contains("does not match its manifest hash"),
        "{error}"
    );
}

fn sealed(path: &Path) {
    let blob = ocd_cli::key::seal(PASSPHRASE, &[3_u8; 32]).expect("seal");
    fs::write(path, blob).expect("key");
}

fn hash_of(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha256_tarball() -> bool {
    std::process::Command::new("tar")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Every source is checked before the destination is touched: a corrupt second
/// database must not leave the first one copied into a fresh directory.
#[test]
fn restore_verifies_every_source_before_writing_the_destination() {
    let _guard = ENV.lock().expect("env lock");
    let root = temp("preflight");
    let snapshot = root.join("snapshot");
    fs::create_dir_all(&snapshot).expect("snapshot");
    let one = b"first database bytes";
    let two = b"second database bytes";
    fs::write(snapshot.join("one.sqlite"), one).expect("one");
    fs::write(snapshot.join("two.sqlite"), two).expect("two");
    let manifest = serde_json::json!({
        "createdAt": "2026-12-11T00-00-00Z",
        "schemaVersion": 30,
        "ocdVersion": "0.1.0",
        "withArchive": false,
        "bytes": (one.len() + two.len()) as u64,
        "files": [
            {"name": "one.sqlite", "bytes": one.len() as u64, "sha256": hash_of(one)},
            {"name": "two.sqlite", "bytes": two.len() as u64, "sha256": "0".repeat(64)}
        ]
    });
    fs::write(snapshot.join("manifest.json"), manifest.to_string()).expect("manifest");
    let key_file = root.join("master.key.enc");
    sealed(&key_file);
    let store = root.join("store");
    fs::create_dir_all(&store).expect("store");
    let to = root.join("restored");

    let error = ocd_cli::restore::restore(&ocd_cli::restore::Options {
        snapshot,
        to: to.clone(),
        store,
        key_file,
        passphrase: Some(PASSPHRASE.to_owned()),
        force: false,
    })
    .expect_err("a corrupt database must fail before writing");
    assert!(
        error
            .to_string()
            .contains("does not match its manifest hash"),
        "{error}"
    );
    let written = fs::read_dir(&to)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    assert!(!written, "a failed preflight wrote into the destination");
}

/// `restore` verifies the lab archive hash too, before calling `tar`.
#[test]
fn restore_rejects_a_lab_archive_that_no_longer_matches_its_hash() {
    let _guard = ENV.lock().expect("env lock");
    if !sha256_tarball() {
        return;
    }
    let root = temp("lab-hash");
    let snapshot = root.join("snapshot");
    fs::create_dir_all(&snapshot).expect("snapshot");
    let db = root.join("source.sqlite");
    let pools = run(ocd::db::open(&db)).expect("db");
    let snapshot_db = snapshot.join("ocd.sqlite");
    run(async {
        sqlx::query("VACUUM INTO ?")
            .bind(snapshot_db.to_str().expect("utf8"))
            .execute(&pools.write)
            .await
            .expect("vacuum");
        pools.read.close().await;
        pools.write.close().await;
    });
    let db_bytes = fs::read(&snapshot_db).expect("db bytes");
    let lab = root.join("boxlab");
    fs::create_dir_all(lab.join("lab/strategies")).expect("lab");
    fs::write(lab.join("lab/strategies/a.js"), b"strategy({});").expect("lab file");
    let archive = snapshot.join("lab.tar");
    let status = std::process::Command::new("tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(&lab)
        .arg("lab")
        .status()
        .expect("tar");
    assert!(status.success());
    let manifest = serde_json::json!({
        "createdAt": "2026-12-11T00-00-00Z",
        "schemaVersion": 30,
        "ocdVersion": "0.1.0",
        "withArchive": false,
        "bytes": (db_bytes.len() + 1) as u64,
        "files": [
            {"name": "ocd.sqlite", "bytes": db_bytes.len() as u64, "sha256": hash_of(&db_bytes)}
        ],
        "lab": [
            {"name": "lab.tar", "bytes": 1, "sha256": "0".repeat(64)}
        ]
    });
    fs::write(snapshot.join("manifest.json"), manifest.to_string()).expect("manifest");
    let key_file = root.join("master.key.enc");
    sealed(&key_file);
    let store = root.join("store");
    fs::create_dir_all(&store).expect("store");
    let to = root.join("restored");

    let error = ocd_cli::restore::restore(&ocd_cli::restore::Options {
        snapshot,
        to: to.clone(),
        store,
        key_file,
        passphrase: Some(PASSPHRASE.to_owned()),
        force: false,
    })
    .expect_err("a lab archive with the wrong hash must not be extracted");
    assert!(error.to_string().contains("lab.tar"), "{error}");
    let written = fs::read_dir(&to)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    assert!(
        !written,
        "the lab archive was extracted before verification"
    );
}
