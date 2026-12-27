//! Optional upload of an imported history directory to the box (65.3).
//!
//! The importer itself runs on the box or the laptop and writes the same
//! layout. When it ran on the laptop, `--upload <user@host>` streams each
//! SQLite file, then the log, then `manifest.json` last through the user's own
//! `ssh`, so a partial upload never looks complete on the box.

use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

use ocd::history::MANIFEST_FILE;

pub fn upload_history(target: &str, remote_dir: &str, local_root: &Path) -> Result<usize, String> {
    let mut names: Vec<String> = fs::read_dir(local_root)
        .map_err(|error| format!("{}: {error}", local_root.display()))?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".sqlite") || name == MANIFEST_FILE || name == "import.log")
        .collect();
    names.sort_by(|left, right| {
        let rank = |name: &str| {
            if name == MANIFEST_FILE {
                2
            } else if name == "import.log" {
                1
            } else {
                0
            }
        };
        rank(left).cmp(&rank(right)).then(left.cmp(right))
    });
    if names.is_empty() {
        return Err(format!(
            "no history files to upload under {}",
            local_root.display()
        ));
    }
    let mut uploaded = 0;
    for name in names {
        let local = local_root.join(&name);
        let remote = format!("{}/{}", remote_dir.trim_end_matches('/'), name);
        let partial = format!("{remote}.partial");
        let command = format!(
            "mkdir -p {} && cat > {} && mv {} {}",
            quote(remote_dir),
            quote(&partial),
            quote(&partial),
            quote(&remote)
        );
        let file =
            fs::File::open(&local).map_err(|error| format!("{}: {error}", local.display()))?;
        let status = Command::new("ssh")
            .arg(target)
            .arg(command)
            .stdin(Stdio::from(file))
            .status()
            .map_err(|error| format!("cannot run ssh: {error}"))?;
        if !status.success() {
            return Err(format!(
                "ssh {target} failed while uploading {name} (exit {status})"
            ));
        }
        uploaded += 1;
    }
    Ok(uploaded)
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
