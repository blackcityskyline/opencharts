//! `ocd-cli` (docs/ROADMAP.md → 53.2; 51.10 adds `run`, `batch` and `mcp`).
//!
//! Exit codes: 0 on success, 1 on any failure with one line on stderr. A pull
//! that cannot reach the box changes nothing.

use std::{path::PathBuf, process::ExitCode};

use ocd_cli::backup::{self, Options, Ssh};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("ocd-cli: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("backup") => match args.get(1).map(String::as_str) {
            Some("pull") => pull(&args[2..]),
            Some("--help" | "-h") | None => Err(usage()),
            Some(other) => Err(format!("unknown backup command `{other}`\n{}", usage())),
        },
        Some("--help" | "-h") | None => Err(usage()),
        Some(other) => Err(format!("unknown command `{other}`\n{}", usage())),
    }
}

fn usage() -> String {
    [
        "usage:",
        "  ocd-cli backup pull [--from <ssh target>] [--remote <dir>] [--local <dir>]",
        "                      [--cmd <remote command>] [--master-key <remote path>]",
        "",
        "Options default to OCD_CLI_BOX, /data, ~/.local/share/ocd-backups,",
        "`ocd`, /data/master.key. The passphrase for a newly fetched master key",
        "is asked once, or read from OCD_CLI_PASSPHRASE.",
    ]
    .join("\n")
}

#[derive(Default)]
struct Flags {
    from: Option<String>,
    remote: Option<String>,
    local: Option<String>,
    command: Option<String>,
    master_key: Option<String>,
}

fn flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut round = 0;
    while round < args.len() {
        let value = args
            .get(round + 1)
            .cloned()
            .ok_or_else(|| format!("{} needs a value\n{}", args[round], usage()))?;
        match args[round].as_str() {
            "--from" => flags.from = Some(value),
            "--remote" => flags.remote = Some(value),
            "--local" => flags.local = Some(value),
            "--cmd" => flags.command = Some(value),
            "--master-key" => flags.master_key = Some(value),
            other => return Err(format!("unknown option `{other}`\n{}", usage())),
        }
        round += 2;
    }
    Ok(flags)
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn home() -> String {
    variable("HOME").unwrap_or_else(|| ".".to_owned())
}

fn pull(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    let target = flags
        .from
        .or_else(|| variable("OCD_CLI_BOX"))
        .ok_or_else(|| "no box: pass --from user@host or set OCD_CLI_BOX".to_owned())?;
    let remote = flags
        .remote
        .or_else(|| variable("OCD_CLI_REMOTE_DIR"))
        .unwrap_or_else(|| "/data".to_owned());
    let local = PathBuf::from(
        flags
            .local
            .or_else(|| variable("OCD_CLI_BACKUP_DIR"))
            .unwrap_or_else(|| format!("{}/.local/share/ocd-backups", home())),
    );
    std::fs::create_dir_all(&local)
        .map_err(|error| format!("cannot create {}: {error}", local.display()))?;
    let key_file = PathBuf::from(
        variable("OCD_CLI_KEY_FILE")
            .unwrap_or_else(|| format!("{}/master.key.enc", local.display())),
    );
    let options = Options {
        ssh: Ssh::new(target),
        local,
        remote_cmd: flags
            .command
            .or_else(|| variable("OCD_CLI_REMOTE_CMD"))
            .unwrap_or_else(|| "ocd".to_owned()),
        remote_key: flags
            .master_key
            .unwrap_or_else(|| format!("{remote}/master.key")),
        remote_dir: remote,
        key_file,
        passphrase: variable("OCD_CLI_PASSPHRASE"),
    };
    let outcome = backup::pull(&options).map_err(|error| error.to_string())?;
    println!(
        "{} → {} ({} fetched, {} already here)",
        outcome.snapshot,
        outcome.dir.display(),
        outcome.fetched,
        outcome.skipped
    );
    if outcome.key_written {
        println!(
            "master key stored encrypted at {}",
            options.key_file.display()
        );
    }
    if !outcome.removed.is_empty() {
        println!("retention removed {}", outcome.removed.join(", "));
    }
    Ok(())
}
