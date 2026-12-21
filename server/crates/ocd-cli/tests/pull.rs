//! 53.2 — a fake `ssh` script on disk is the transport, so the pull runs argv
//! for argv through `Command` exactly as it does against the box.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use ocd_cli::{
    backup::{self, Options, PullError, Ssh},
    key,
};
use sha2::{Digest, Sha256};

/// The tests share one process, so they share its fd table: a `fork` on
/// another thread inherits a script's write descriptor, and Linux answers
/// `ETXTBSY` to the `exec` of that same file. One test at a time removes the
/// race, and these tests take milliseconds.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|error| error.into_inner())
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn script(path: &Path, body: &str) {
    // Prepare the executable out of place and rename it into position: the
    // final path never has a writable descriptor that a concurrent fork could
    // inherit, so `exec` cannot answer ETXTBSY.
    let staging = path.with_extension("staging");
    fs::write(&staging, body).expect("script");
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o755)).expect("mode");
    fs::rename(&staging, path).expect("install script");
}

/// A fake ssh that ignores the host and runs the remote command locally, and a
/// fake `ocd` that hands out one prepared snapshot. Everything is a real file
/// under `root`, so the pull's `cat` reads what the box would send.
fn fake(root: &Path, snapshot: &str) -> (PathBuf, PathBuf) {
    let ssh = root.join("ssh");
    script(&ssh, "#!/bin/sh\nshift\nexec sh -c \"$*\"\n");
    let ocd = root.join("ocd");
    let body = format!(
        "#!/bin/sh\nset -e\nmkdir -p '{}/{snapshot}'\n\
         cp '{}/files/ocd.sqlite' '{}/{snapshot}/'\n\
         printf '{{\"dir\":\"{}/{snapshot}\",\"manifest\":' \n\
         cat '{}/manifest.json'\n\
         printf '}}'\n",
        root.display(),
        root.display(),
        root.display(),
        root.display(),
        root.display(),
    );
    script(&ocd, &body);
    (ssh, ocd)
}

fn options(root: &Path, ssh: PathBuf, ocd: PathBuf) -> Options {
    Options {
        ssh: Ssh::with_binary(ssh.display().to_string(), "box"),
        local: root.join("laptop"),
        remote_cmd: ocd.display().to_string(),
        remote_dir: root.display().to_string(),
        remote_key: format!("{}/master.key", root.display()),
        key_file: root.join("laptop").join("master.key.enc"),
        passphrase: Some("a passphrase for the laptop".to_owned()),
    }
}

/// The box's side: one database, one attachment, a manifest that hashes both.
fn prepare(root: &Path, with_wrong_hash: bool) -> PathBuf {
    let files = root.join("files");
    fs::create_dir_all(&files).expect("files");
    fs::write(files.join("ocd.sqlite"), b"a database snapshot").expect("db");
    fs::create_dir_all(root.join("attachments/2026/03")).expect("attachments");
    let shot = b"png bytes";
    fs::write(root.join("attachments/2026/03/shot.png"), shot).expect("shot");
    fs::write(root.join("master.key"), [9_u8; 32]).expect("master key");
    let db_hash = if with_wrong_hash {
        "0".repeat(64)
    } else {
        hash(b"a database snapshot")
    };
    let manifest = format!(
        "{{\"createdAt\":\"2026-12-11T00-00-00Z\",\"schemaVersion\":30,\
         \"ocdVersion\":\"0.1.0\",\"withArchive\":false,\"bytes\":18,\
         \"files\":[{{\"name\":\"ocd.sqlite\",\"bytes\":18,\"sha256\":\"{db_hash}\"}}],\
         \"attachments\":[{{\"name\":\"attachments/2026/03/shot.png\",\"bytes\":9,\
         \"sha256\":\"{}\"}}]}}",
        hash(shot)
    );
    fs::write(root.join("manifest.json"), &manifest).expect("manifest");
    root.to_path_buf()
}

/// A full pull, then a second one that has nothing left to transfer.
#[test]
fn a_pull_copies_verifies_and_resumes() {
    let _serial = serial();
    let root = temp("pull");
    let boxed = prepare(&root, false);
    let (ssh, ocd) = fake(&boxed, "2026-12-11T00-00-00Z");
    let options = options(&boxed, ssh, ocd);

    let first = backup::pull(&options).expect("first pull");
    assert_eq!(first.snapshot, "2026-12-11T00-00-00Z");
    assert_eq!(first.fetched, 2, "the database and the attachment");
    assert_eq!(first.skipped, 0);
    assert!(first.key_written, "the master key is fetched once");
    let db = options.local.join(&first.snapshot).join("ocd.sqlite");
    assert_eq!(fs::read(&db).expect("db"), b"a database snapshot");
    assert!(
        options
            .local
            .join("attachments")
            .join(hash(b"png bytes"))
            .is_file(),
        "attachments are content-addressed"
    );
    // The key on the laptop is sealed: the box's plaintext bytes are not in it.
    let sealed = fs::read(&options.key_file).expect("sealed key");
    assert!(!sealed.windows(32).any(|window| window == [9_u8; 32]));
    assert_eq!(
        key::open("a passphrase for the laptop", &sealed).expect("open"),
        [9_u8; 32]
    );
    let mode = fs::metadata(&options.key_file)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "the key is not readable by others");

    // A key file that is not a sealed key (a half write, a stray file) is
    // replaced by the next pull instead of being trusted forever.
    fs::write(&options.key_file, b"not a key").expect("corrupt");
    let repaired = backup::pull(&options).expect("pull repairs the key");
    assert!(repaired.key_written);
    assert!(key::looks_sealed(
        &fs::read(&options.key_file).expect("key")
    ));

    // The second run: the snapshot name already exists, every hash matches.
    let second = backup::pull(&options).expect("second pull");
    assert_eq!(second.fetched, 0, "resume transfers nothing");
    assert_eq!(second.skipped, 2);
    assert!(!second.key_written, "the key is fetched only once");
}

/// A hash that does not match is refused, and the partial file goes away.
#[test]
fn a_hash_mismatch_is_refused_and_leaves_nothing() {
    let _serial = serial();
    let root = temp("mismatch");
    let boxed = prepare(&root, true);
    let (ssh, ocd) = fake(&boxed, "2026-12-11T00-00-00Z");
    let options = options(&boxed, ssh, ocd);

    let error = backup::pull(&options).expect_err("a wrong hash");
    match &error {
        PullError::Mismatch { file, .. } => assert_eq!(file, "ocd.sqlite"),
        other => panic!("{other}"),
    }
    let snapshot = options.local.join("2026-12-11T00-00-00Z");
    let left: Vec<String> = fs::read_dir(&snapshot)
        .expect("snapshot dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        left.is_empty(),
        "no file was kept, not even a partial: {left:?}"
    );
    assert!(
        !snapshot.join("manifest.json").exists(),
        "an incomplete snapshot has no manifest"
    );
    assert!(!options.key_file.exists(), "a failed pull writes no key");
}

/// An unreachable box is one clear line and no local change.
#[test]
fn an_unreachable_box_changes_nothing() {
    let _serial = serial();
    let root = temp("unreachable");
    let failing = root.join("ssh");
    script(
        &failing,
        "#!/bin/sh\necho 'no route to host' >&2\nexit 255\n",
    );
    let options = Options {
        ssh: Ssh::with_binary(failing.display().to_string(), "box"),
        local: root.join("laptop"),
        remote_cmd: "ocd".to_owned(),
        remote_dir: "/data".to_owned(),
        remote_key: "/data/master.key".to_owned(),
        key_file: root.join("laptop/master.key.enc"),
        passphrase: None,
    };
    let error = backup::pull(&options).expect_err("unreachable");
    assert_eq!(
        error.to_string(),
        "the box is unreachable: no route to host"
    );
    let laptop = root.join("laptop");
    let entries = fs::read_dir(&laptop).map(|dir| dir.count()).unwrap_or(0);
    assert_eq!(entries, 0, "nothing was created");
}

/// 14 daily and 8 weekly: the newest of each bucket stays, an older week's
/// last snapshot survives the daily window.
#[test]
fn retention_keeps_fourteen_days_and_eight_weeks() {
    let _serial = serial();
    let root = temp("retention");
    let days: Vec<String> = (0..250)
        .map(|day| {
            let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
                .expect("date")
                .checked_add_days(chrono::Days::new(day))
                .expect("day");
            date.format("%Y-%m-%d").to_string()
        })
        .collect();
    for day in &days {
        let stamp = format!("{day}T00-00-00Z");
        let dir = root.join(&stamp);
        fs::create_dir_all(&dir).expect("dir");
        let manifest = format!(
            r#"{{"createdAt":"{stamp}","schemaVersion":30,"ocdVersion":"0.1.0","withArchive":false,"bytes":0,"files":[]}}"#
        );
        fs::write(dir.join("manifest.json"), manifest).expect("manifest");
    }

    let (kept, removed) = backup::retention(&root).expect("retention");
    // Four months of dailies: the 14 newest days plus the last snapshot of
    // each of the 8 weeks that sit behind them.
    // Eight months of dailies. The 14 newest days fill 3 of the 8 weekly
    // buckets; the five weeks behind the daily window add one snapshot each.
    let weeks: std::collections::HashSet<String> = kept
        .iter()
        .map(|name| {
            chrono::NaiveDate::parse_from_str(&name[..10], "%Y-%m-%d")
                .expect("date")
                .format("%G-%V")
                .to_string()
        })
        .collect();
    assert_eq!(weeks.len(), backup::KEEP_WEEKLY, "{kept:?}");
    assert_eq!(kept.len(), backup::KEEP_DAILY + 5, "{kept:?}");
    assert_eq!(removed.len(), 250 - kept.len(), "{removed:?}");
    assert_eq!(
        kept.last().map(String::as_str),
        Some("2026-09-07T00-00-00Z"),
        "the newest snapshot is always kept"
    );
    assert!(
        !root.join("2026-01-01T00-00-00Z").exists(),
        "the oldest week is gone"
    );
    assert!(
        root.join("2026-07-26T00-00-00Z").exists(),
        "the oldest kept week's snapshot survives the daily window"
    );
    assert!(
        !root.join("2026-07-19T00-00-00Z").exists(),
        "the week before it does not"
    );
    assert_eq!(
        removed.first().map(String::as_str),
        Some("2026-01-01T00-00-00Z"),
        "removed is oldest first"
    );

    // A directory without a manifest is not a snapshot and is not deleted.
    let stray = root.join("2026-01-01T00-00-00Z");
    fs::create_dir_all(&stray).expect("stray");
    let (_, _) = backup::retention(&root).expect("retention again");
    assert!(stray.is_dir(), "an incomplete directory is left alone");
}

/// 53.2: the box's names are input. A `../` in the manifest must not become a
/// path on the laptop.
#[test]
fn a_manifest_that_points_outside_the_backup_dir_is_refused() {
    let _serial = serial();
    for (name, sha) in [
        ("../../.ssh/authorized_keys", "0".repeat(64)),
        ("/etc/passwd", "0".repeat(64)),
        ("ocd.sqlite", "../".to_owned() + &"0".repeat(61)),
    ] {
        let root = temp("escape");
        let files = root.join("files");
        fs::create_dir_all(&files).expect("files");
        fs::write(files.join("ocd.sqlite"), b"db").expect("db");
        let manifest = format!(
            "{{\"createdAt\":\"2026-12-11T00-00-00Z\",\"schemaVersion\":30,\
             \"ocdVersion\":\"0.1.0\",\"withArchive\":false,\"bytes\":2,\
             \"files\":[{{\"name\":\"{name}\",\"bytes\":2,\"sha256\":\"{sha}\"}}],\
             \"attachments\":[]}}"
        );
        fs::write(root.join("manifest.json"), &manifest).expect("manifest");
        let (ssh, ocd) = fake(&root, "2026-12-11T00-00-00Z");
        let options = options(&root, ssh, ocd);
        let error = backup::pull(&options).expect_err("a name outside the snapshot");
        assert!(
            error
                .to_string()
                .starts_with("the box answered unexpectedly"),
            "{error}"
        );
        assert!(!root.join("laptop/2026-12-11T00-00-00Z").exists());
    }
}

/// The manifest is the completion mark: it must not appear until the key is
/// safely sealed beside it.
#[test]
fn a_pull_does_not_mark_a_snapshot_complete_before_the_key_is_sealed() {
    let _serial = serial();
    let root = temp("key-order");
    let boxed = prepare(&root, false);
    fs::remove_file(root.join("master.key")).expect("remove key so the fetch fails");
    let (ssh, ocd) = fake(&boxed, "2026-12-11T00-00-00Z");
    let options = options(&boxed, ssh, ocd);
    backup::pull(&options).expect_err("the key fetch failed");
    let snapshot = options.local.join("2026-12-11T00-00-00Z");
    assert!(
        !snapshot.join("manifest.json").exists(),
        "a snapshot without its key is not complete"
    );
    assert!(!options.key_file.exists());
}

/// A symlink left at a `.partial` name must not redirect the pull into an
/// unrelated file.
#[test]
fn a_pull_does_not_follow_a_symlink_at_a_partial_name() {
    let _serial = serial();
    let root = temp("partial-symlink");
    let boxed = prepare(&root, false);
    let (ssh, ocd) = fake(&boxed, "2026-12-11T00-00-00Z");
    let options = options(&boxed, ssh, ocd);
    let snapshot = options.local.join("2026-12-11T00-00-00Z");
    fs::create_dir_all(&snapshot).expect("snapshot dir");
    let victim = root.join("victim");
    fs::write(&victim, b"untouched").expect("victim");
    std::os::unix::fs::symlink(&victim, snapshot.join("ocd.sqlite.partial")).expect("symlink");

    backup::pull(&options).expect("pull");
    assert_eq!(fs::read(&victim).expect("victim"), b"untouched");
    assert!(!fs::symlink_metadata(snapshot.join("ocd.sqlite"))
        .expect("db")
        .is_symlink());
    assert_eq!(
        fs::read(snapshot.join("ocd.sqlite")).expect("db"),
        b"a database snapshot"
    );
}
