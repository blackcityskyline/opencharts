//! `backup pull`: the laptop copies a snapshot off the box (53.2).
//!
//! Nothing here talks to the network directly: every remote step is one `ssh`
//! command, so the user's own `~/.ssh/config`, keys and agent do the
//! authenticating. A pull writes into `<local>/<snapshot>/` and never deletes
//! a snapshot the box still has; the only deletion is the laptop's own
//! retention (14 daily, 8 weekly).

use std::{
    collections::HashSet,
    fmt, fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::key;

/// Snapshots the laptop keeps: 14 daily and 8 weekly.
pub const KEEP_DAILY: usize = 14;
pub const KEEP_WEEKLY: usize = 8;

#[derive(Debug)]
pub enum PullError {
    /// `ssh` failed before anything local was written: one line, no change.
    Unreachable(String),
    Io(std::io::Error),
    /// The box answered something this tool cannot use.
    Protocol(String),
    /// A copied file does not hash to the manifest's value. The partial file
    /// is already gone when this is returned.
    Mismatch {
        file: String,
        expected: String,
        found: String,
    },
    Key(key::PassphraseError),
}

impl fmt::Display for PullError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PullError::Unreachable(message) => write!(f, "the box is unreachable: {message}"),
            PullError::Io(error) => write!(f, "{error}"),
            PullError::Protocol(message) => write!(f, "the box answered unexpectedly: {message}"),
            PullError::Mismatch {
                file,
                expected,
                found,
            } => write!(
                f,
                "{file} does not match its manifest hash (expected {expected}, got {found}); the partial file was removed"
            ),
            PullError::Key(error) => write!(f, "the master key: {error}"),
        }
    }
}

impl std::error::Error for PullError {}

impl From<std::io::Error> for PullError {
    fn from(error: std::io::Error) -> Self {
        PullError::Io(error)
    }
}

impl From<key::PassphraseError> for PullError {
    fn from(error: key::PassphraseError) -> Self {
        PullError::Key(error)
    }
}

/// One database, as the box's manifest names it.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The box's `manifest.json` (53.1).
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub created_at: String,
    pub schema_version: i64,
    pub ocd_version: String,
    pub with_archive: bool,
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub attachments: Vec<FileEntry>,
    /// `lab.tar`: the experiment repository of 56.8, history included.
    #[serde(default)]
    pub lab: Vec<FileEntry>,
    pub bytes: u64,
}

/// The user's `ssh`. `binary` is a seam for the tests: a script that ignores
/// the host and runs the command locally is still argv-for-argv this one.
pub struct Ssh {
    binary: String,
    target: String,
}

impl Ssh {
    pub fn new(target: impl Into<String>) -> Self {
        Ssh {
            binary: "ssh".to_owned(),
            target: target.into(),
        }
    }

    pub fn with_binary(binary: impl Into<String>, target: impl Into<String>) -> Self {
        Ssh {
            binary: binary.into(),
            target: target.into(),
        }
    }

    /// Run one command on the box. A non-zero exit is `Unreachable` with the
    /// first line of stderr: permission denied, no route, a wrong user.
    fn run(&self, command: &str) -> Result<Vec<u8>, PullError> {
        let output = Command::new(&self.binary)
            .arg(&self.target)
            .arg(command)
            .output()
            .map_err(|error| {
                PullError::Unreachable(format!("cannot run `{}`: {error}", self.binary))
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let line = stderr
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("no error output")
                .trim();
            return Err(PullError::Unreachable(line.to_owned()));
        }
        Ok(output.stdout)
    }

    fn cat(&self, path: &str) -> Result<Vec<u8>, PullError> {
        self.run(&format!("cat {}", quote(path)))
    }

    /// Stream one remote file into its verified final name. Nothing larger
    /// than a chunk is held in memory; a failure removes the partial file.
    fn receive(
        &self,
        remote_path: &str,
        local: &Path,
        expected: &str,
        name: &str,
    ) -> Result<(), PullError> {
        let file_name = local
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        let partial = local.with_file_name(format!("{file_name}.partial"));
        remove_partial(&partial)?;

        let mut child = Command::new(&self.binary)
            .arg(&self.target)
            .arg(format!("cat {}", quote(remote_path)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                PullError::Unreachable(format!("cannot run `{}`: {error}", self.binary))
            })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| PullError::Unreachable("ssh produced no stdout pipe".to_owned()))?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        let transfer = (|| -> Result<(), PullError> {
            loop {
                let read = stdout.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                use std::io::Write;
                output.write_all(&buffer[..read])?;
            }
            output.sync_all()?;
            Ok(())
        })();
        drop(stdout);
        drop(output);
        if let Err(error) = transfer {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
        let finished = child.wait_with_output().map_err(|error| {
            PullError::Unreachable(format!("cannot wait for `{}`: {error}", self.binary))
        });
        let finished = match finished {
            Ok(output) => output,
            Err(error) => {
                let _ = fs::remove_file(&partial);
                return Err(error);
            }
        };
        if !finished.status.success() {
            let _ = fs::remove_file(&partial);
            let stderr = String::from_utf8_lossy(&finished.stderr);
            let line = stderr
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("no error output")
                .trim();
            return Err(PullError::Unreachable(line.to_owned()));
        }
        let found: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if found != expected {
            let _ = fs::remove_file(&partial);
            return Err(PullError::Mismatch {
                file: name.to_owned(),
                expected: expected.to_owned(),
                found,
            });
        }
        if let Err(error) = fs::rename(&partial, local) {
            let _ = fs::remove_file(&partial);
            return Err(error.into());
        }
        Ok(())
    }
}

/// A stale or hostile `.partial` is ours to replace, never to follow.
fn remove_partial(partial: &Path) -> Result<(), PullError> {
    match fs::symlink_metadata(partial) {
        Ok(metadata) if metadata.file_type().is_dir() => Err(PullError::Io(std::io::Error::new(
            std::io::ErrorKind::Other,
            format!("{} is a directory", partial.display()),
        ))),
        Ok(_) => Ok(fs::remove_file(partial)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// One pull's settings.
pub struct Options {
    pub ssh: Ssh,
    /// Where snapshots and the attachment store live on this laptop.
    pub local: PathBuf,
    /// How the box invokes its server: `ocd`, or `docker exec opencharts-api ocd`.
    pub remote_cmd: String,
    /// The box's data directory, i.e. the parent of `backups/`, `attachments/`.
    pub remote_dir: String,
    /// The box's `master.key`, fetched once and sealed locally.
    pub remote_key: String,
    /// The sealed key on this laptop.
    pub key_file: PathBuf,
    /// `Some` in a test or a timer; `None` prompts when the key must be sealed.
    pub passphrase: Option<String>,
}

#[derive(Debug)]
pub struct Outcome {
    pub snapshot: String,
    pub dir: PathBuf,
    /// Files the box sent because this laptop did not have them.
    pub fetched: usize,
    /// Files already present with the right hash.
    pub skipped: usize,
    pub kept: Vec<String>,
    pub removed: Vec<String>,
    /// True when this run fetched and sealed `master.key`.
    pub key_written: bool,
}

pub fn pull(options: &Options) -> Result<Outcome, PullError> {
    // The first command is the reachability test: nothing local is touched
    // before the box has answered.
    let created = options
        .ssh
        .run(&format!("{} backup create --json", options.remote_cmd))?;
    let created: serde_json::Value = serde_json::from_slice(&created).map_err(|error| {
        PullError::Protocol(format!(
            "`backup create --json` did not print JSON ({error}); it printed: {}",
            String::from_utf8_lossy(&created).trim()
        ))
    })?;
    let manifest: Manifest = serde_json::from_value(
        created
            .get("manifest")
            .cloned()
            .ok_or_else(|| PullError::Protocol("the answer has no manifest".to_owned()))?,
    )
    .map_err(|error| PullError::Protocol(format!("the manifest: {error}")))?;
    let remote = created
        .get("dir")
        .and_then(|dir| dir.as_str())
        .ok_or_else(|| PullError::Protocol("the answer has no directory".to_owned()))?
        .to_owned();

    // The manifest comes from the box, so its names are input: a `../` here
    // would let a tampered box write outside the backup directory.
    if !valid_stamp(&manifest.created_at) {
        return Err(PullError::Protocol(format!(
            "`{}` is not a snapshot name",
            manifest.created_at
        )));
    }
    for file in manifest
        .files
        .iter()
        .chain(manifest.attachments.iter())
        .chain(manifest.lab.iter())
    {
        if !valid_entry(&file.name, &file.sha256) {
            return Err(PullError::Protocol(format!(
                "`{}` is not a file this tool writes",
                file.name
            )));
        }
    }
    let dir = options.local.join(&manifest.created_at);
    fs::create_dir_all(&dir)?;
    let mut fetched = 0;
    let mut skipped = 0;
    for file in &manifest.files {
        let local = dir.join(&file.name);
        if already(&local, &file.sha256)? {
            skipped += 1;
            continue;
        }
        // The snapshot itself is copied to a `.partial` first: an interrupted
        // transfer never looks like a finished file, and the next run resumes
        // by finding it missing (or by checking the hash).
        options.ssh.receive(
            &format!("{remote}/{}", file.name),
            &local,
            &file.sha256,
            &file.name,
        )?;
        fetched += 1;
    }

    // The experiment repository is one archive in the snapshot, so it moves
    // like a database file: one `cat` per snapshot (56.8).
    let lab_dir = options.local.join(&manifest.created_at);
    for entry in &manifest.lab {
        let local = lab_dir.join(&entry.name);
        if already(&local, &entry.sha256)? {
            skipped += 1;
            continue;
        }
        options.ssh.receive(
            &format!("{remote}/{}", entry.name),
            &local,
            &entry.sha256,
            &entry.name,
        )?;
        fetched += 1;
    }

    // Attachments are content-addressed on the laptop: a file the store
    // already has is never transferred again, whatever snapshot names it.
    let store = options.local.join("attachments");
    fs::create_dir_all(&store)?;
    for attachment in &manifest.attachments {
        let sealed = store.join(&attachment.sha256);
        // Not `exists()`: a damaged or half-copied store file with the right
        // name must be re-fetched, not trusted forever.
        if already(&sealed, &attachment.sha256)? {
            skipped += 1;
            continue;
        }
        options.ssh.receive(
            &format!("{}/{}", options.remote_dir, attachment.name),
            &sealed,
            &attachment.sha256,
            &attachment.name,
        )?;
        fetched += 1;
    }

    let sealed_key = fs::read(&options.key_file)
        .map(|blob| key::looks_sealed(&blob))
        .unwrap_or(false);
    let key_written = match sealed_key {
        true => false,
        false => {
            let bytes = options.ssh.cat(&options.remote_key)?;
            if bytes.len() != 32 {
                return Err(PullError::Protocol(format!(
                    "{} holds {} bytes, not 32",
                    options.remote_key,
                    bytes.len()
                )));
            }
            let passphrase = match &options.passphrase {
                Some(passphrase) => passphrase.clone(),
                None => ask_passphrase()?,
            };
            write_private(&options.key_file, &key::seal(&passphrase, &bytes)?)?;
            true
        }
    };

    // The manifest goes last: a directory carrying one is complete only when
    // the key is sealed too.
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).expect("the manifest serialises"),
    )?;

    let (kept, removed) = retention(&options.local)?;
    Ok(Outcome {
        snapshot: manifest.created_at,
        dir,
        fetched,
        skipped,
        kept,
        removed,
        key_written,
    })
}

/// Shared with the box: `2026-12-11T08-00-00Z` and an optional `-2` suffix.
pub(crate) use ocd::backup::valid_stamp;

/// A database file: a bare name in the snapshot directory, hashed with sha256.
/// An attachment is the same check; its path lives on the box and is only read
/// from there.
pub(crate) fn valid_entry(name: &str, sha256: &str) -> bool {
    let bare = !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\0')
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    bare && sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The sealed key is written beside its final name, mode 0600, then renamed:
/// an interrupted write cannot leave a half file that every later pull trusts.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    use std::io::Write;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("master.key");
    let partial = path.with_file_name(format!("{name}.partial"));
    remove_partial(&partial).map_err(|error| match error {
        PullError::Io(error) => error,
        other => std::io::Error::new(std::io::ErrorKind::Other, other.to_string()),
    })?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    if let Err(error) = fs::rename(&partial, path) {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    Ok(())
}

fn already(path: &Path, sha256: &str) -> Result<bool, PullError> {
    Ok(path.is_file() && hash(path)? == sha256)
}

/// Streamed in 64 KiB chunks: a database can be larger than the machine's
/// memory, and so can an attachment.
pub(crate) fn hash(path: &Path) -> Result<String, std::io::Error> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Quoted for the remote shell: the paths are ours, but a space in a data
/// directory should not become two arguments.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

pub(crate) fn ask_passphrase() -> Result<String, std::io::Error> {
    use std::io::{BufRead, Write};
    // stty, not a terminal crate: one fewer dependency on the laptop.
    let _ = Command::new("stty").arg("-echo").status();
    let stdin = std::io::stdin();
    let mut line = String::new();
    print!("passphrase for the master key: ");
    std::io::stdout().flush()?;
    stdin.lock().read_line(&mut line)?;
    let _ = Command::new("stty").arg("echo").status();
    println!();
    let passphrase = line.trim_end_matches(['\r', '\n']).to_owned();
    if passphrase.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "an empty passphrase",
        ));
    }
    Ok(passphrase)
}

/// Keep 14 daily and 8 weekly snapshots, delete the rest. Returns the names
/// kept and removed, oldest first.
pub fn retention(local: &Path) -> Result<(Vec<String>, Vec<String>), PullError> {
    let mut names: Vec<String> = fs::read_dir(local)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && is_complete(path))
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    // Newest first: the newest of a day and of a week is the one that stays.
    names.sort();
    names.reverse();

    let mut days: Vec<String> = Vec::new();
    let mut weeks: Vec<String> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for name in &names {
        let (day, week) = day_and_week(name);
        let new_day = !days.contains(&day);
        let new_week = !weeks.contains(&week);
        let room = (new_day && days.len() < KEEP_DAILY) || (new_week && weeks.len() < KEEP_WEEKLY);
        if room {
            kept.push(name.clone());
            if new_day {
                days.push(day);
            }
            if new_week {
                weeks.push(week);
            }
        }
    }
    let keep: HashSet<&String> = kept.iter().collect();
    let mut removed = Vec::new();
    for name in &names {
        if !keep.contains(name) {
            fs::remove_dir_all(local.join(name))?;
            removed.push(name.clone());
        }
    }
    removed.reverse();
    kept.reverse();
    Ok((kept, removed))
}

/// A snapshot is complete when its own valid manifest is there: the pull
/// writes it last, and foreign directories are never counted or removed.
fn is_complete(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !valid_stamp(name) {
        return false;
    }
    fs::read(path.join("manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        .is_some_and(|manifest| manifest.created_at == name)
}

/// `2026-12-11T08-00-00Z` → (`2026-12-11`, the ISO week of that day). An
/// unparsable name is its own bucket and falls out of the window at the end.
fn day_and_week(name: &str) -> (String, String) {
    let day = name.get(..10).unwrap_or(name).to_owned();
    let week = NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map(|date| date.format("%G-%V").to_string())
        .unwrap_or_else(|_| day.clone());
    (day, week)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_stamp_is_exact_and_accepts_a_second_suffix() {
        assert!(valid_stamp("2026-12-11T00-00-00Z"));
        assert!(valid_stamp("2026-12-11T00-00-00Z-2"));
        for bad in [
            "2026-12-11T00-00-00Z-1",
            "2026-12-11T00-00-00Z-0",
            "2026-12-11T00-00-00Z-02",
            "2026-12-11T00-00-00Z-x",
            "2026-12-11T00-00-00-00-00Z",
            "2026-13-11T00-00-00Z",
            "../2026-12-11T00-00-00Z",
        ] {
            assert!(!valid_stamp(bad), "{bad} was accepted");
        }
    }

    #[test]
    fn retention_ignores_foreign_and_incomplete_directories() {
        let root = std::env::temp_dir().join(format!("ocd-retention-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let manifest = |created: &str| {
            format!(
                r#"{{"createdAt":"{created}","schemaVersion":30,"ocdVersion":"0.1.0","withArchive":false,"bytes":1,"files":[]}}"#
            )
        };
        let good = root.join("2026-01-01T00-00-00Z");
        fs::create_dir_all(&good).expect("good");
        fs::write(good.join("manifest.json"), manifest("2026-01-01T00-00-00Z")).expect("manifest");
        let foreign = root.join("not-a-stamp");
        fs::create_dir_all(&foreign).expect("foreign");
        fs::write(
            foreign.join("manifest.json"),
            manifest("2026-01-01T00-00-00Z"),
        )
        .expect("manifest");
        let broken = root.join("2026-01-02T00-00-00Z");
        fs::create_dir_all(&broken).expect("broken");
        fs::write(broken.join("manifest.json"), "{}").expect("manifest");
        let mismatched = root.join("2026-01-03T00-00-00Z");
        fs::create_dir_all(&mismatched).expect("mismatched");
        fs::write(
            mismatched.join("manifest.json"),
            manifest("2026-01-04T00-00-00Z"),
        )
        .expect("manifest");

        let (kept, removed) = retention(&root).expect("retention");
        assert_eq!(kept, vec!["2026-01-01T00-00-00Z".to_owned()]);
        assert!(removed.is_empty(), "{removed:?}");
        for path in [&foreign, &broken, &mismatched] {
            assert!(path.is_dir(), "{} was touched", path.display());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_private_does_not_follow_a_partial_symlink() {
        let root = std::env::temp_dir().join(format!("ocd-keywrite-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let victim = root.join("victim");
        fs::write(&victim, b"untouched").expect("victim");
        let key = root.join("master.key");
        std::os::unix::fs::symlink(&victim, root.join("master.key.partial")).expect("symlink");
        write_private(&key, b"secret").expect("write");
        assert_eq!(fs::read(&victim).expect("victim"), b"untouched");
        assert!(!fs::symlink_metadata(&key).expect("key").is_symlink());
        assert_eq!(fs::read(&key).expect("key"), b"secret");
        let _ = fs::remove_dir_all(&root);
    }
}
