//! `ocd-cli` (docs/ROADMAP.md → 51.10, 53.2, 53.3).
//!
//! Exit codes: 0 on success, 1 on any failure with one line on stderr. A pull
//! that cannot reach the box changes nothing; a restore that cannot verify a
//! snapshot writes nothing.

use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use chrono::NaiveDate;
use ocd_cli::{
    backtest,
    backup::{self, Options, Ssh},
    block_on,
    history::upload_history,
    restore::{self, Counts, Options as RestoreOptions},
    Client,
};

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
    // 56.13: `--lab` belongs to `backtest run` alone. A global flag that every
    // other command silently ignored read as if it did something.
    if args.iter().any(|arg| arg == "--lab") && args.first().map(String::as_str) != Some("backtest")
    {
        return Err(format!("--lab belongs to `backtest run` only\n{}", usage()));
    }
    match args.first().map(String::as_str) {
        Some("run") => command(&args[1..]),
        Some("batch") => batch(&args[1..]),
        Some("mcp") => mcp(&args[1..]),
        Some("backtest") => match args.get(1).map(String::as_str) {
            Some("run") => backtest_run(&args[2..]),
            Some("--help" | "-h") | None => Err(usage()),
            Some(other) => Err(format!("unknown backtest command `{other}`\n{}", usage())),
        },
        Some("backup") => match args.get(1).map(String::as_str) {
            Some("pull") => pull(&args[2..]),
            Some("restore") => restore(&args[2..]),
            Some("verify") => verify(&args[2..]),
            Some("--help" | "-h") | None => Err(usage()),
            Some(other) => Err(format!("unknown backup command `{other}`\n{}", usage())),
        },
        Some("history") => match args.get(1).map(String::as_str) {
            Some("import") => history_import(&args[2..]),
            Some("jobs") => history_jobs_command(&args[2..]),
            Some("--help" | "-h") | None => Err(usage()),
            Some(other) => Err(format!("unknown history command `{other}`\n{}", usage())),
        },
        Some("--help" | "-h") | None => Err(usage()),
        Some(other) => Err(format!("unknown command `{other}`\n{}", usage())),
    }
}

fn usage() -> String {
    [
        "usage:",
        "  ocd-cli run --cmd <name> [--params <json>] [--url <url>] [--token <token>]",
        "  ocd-cli batch <file.json> [--url <url>] [--token <token>]",
        "  ocd-cli mcp [--url <url>] [--token <token>]  (stdio MCP proxy)",
        "  ocd-cli backtest run <job.json> [--lab <dir>] [--out <engine-report.json>]",
        "    (OCD_BACKTEST_MEMORY_MB raises the 192 MB cap the run shares with the box)",
        "  ocd-cli backup pull [--from <ssh target>] [--remote <dir>] [--local <dir>]",
        "                      [--cmd <remote command>] [--master-key <remote path>]",
        "  ocd-cli backup restore <snapshot> --to <dir> [--local <dir>] [--key <sealed>]",
        "                        [--force --confirm restore]",
        "  ocd-cli backup verify <snapshot> [--local <dir>]",
        "  ocd-cli history import --source <kind> --symbol <id> --from <yyyy-mm-dd> --to <yyyy-mm-dd>",
        "                        [--history-dir <dir>] [--fixture-dir <dir>] [--dry-run]",
        "                        [--upload <ssh-target>] [--remote-dir <dir>]",
        "  ocd-cli history jobs list|get <id>|log <id>|dry-run|create|start <id>|pause <id>|resume <id>|cancel <id>",
        "                        [--source <kind> --symbol <id> --from <yyyy-mm-dd> --to <yyyy-mm-dd>]",
        "                        [--dry-run] [--url <url>] [--token <token>]",
        "",
        "Defaults: OCD_CLI_BOX for the host, /data for the box's data directory,",
        "`ocd` for the box command, ~/.local/share/ocd-backups for the laptop's",
        "snapshots and <local>/master.key.enc for the sealed key.",
        "The passphrase is read from OCD_CLI_PASSPHRASE or asked on the terminal.",
        "run/batch/mcp read OCD_CLI_URL (default http://127.0.0.1:8787) and",
        "OCD_CLI_TOKEN; the token carries the scopes the command needs.",
        "A restore over a non-empty directory needs --force and the word `restore`.",
    ]
    .join("\n")
}

#[derive(Default)]
struct Flags {
    dry_run: bool,
    source: Option<String>,
    symbol: Option<String>,
    history_dir: Option<String>,
    fixture_dir: Option<String>,
    upload: Option<String>,
    remote_dir: Option<String>,
    from: Option<String>,
    remote: Option<String>,
    local: Option<String>,
    command: Option<String>,
    master_key: Option<String>,
    to: Option<String>,
    key: Option<String>,
    confirm: Option<String>,
    lab: Option<String>,
    out: Option<String>,
    params: Option<String>,
    url: Option<String>,
    token: Option<String>,
    force: bool,
    /// The snapshot name, after every option.
    rest: Vec<String>,
}

fn flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut round = 0;
    while round < args.len() {
        let flag = args[round].as_str();
        if flag == "--force" {
            flags.force = true;
            round += 1;
            continue;
        }
        if flag == "--dry-run" {
            flags.dry_run = true;
            round += 1;
            continue;
        }
        if !flag.starts_with("--") {
            flags.rest.push(flag.to_owned());
            round += 1;
            continue;
        }
        let value = args
            .get(round + 1)
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value\n{}", usage()))?;
        match flag {
            "--source" => flags.source = Some(value),
            "--symbol" => flags.symbol = Some(value),
            "--history-dir" => flags.history_dir = Some(value),
            "--fixture-dir" => flags.fixture_dir = Some(value),
            "--upload" => flags.upload = Some(value),
            "--remote-dir" => flags.remote_dir = Some(value),
            "--from" => flags.from = Some(value),
            "--remote" => flags.remote = Some(value),
            "--local" => flags.local = Some(value),
            "--cmd" => flags.command = Some(value),
            "--master-key" => flags.master_key = Some(value),
            "--to" => flags.to = Some(value),
            "--key" => flags.key = Some(value),
            "--confirm" => flags.confirm = Some(value),
            "--lab" => flags.lab = Some(value),
            "--out" => flags.out = Some(value),
            "--params" => flags.params = Some(value),
            "--url" => flags.url = Some(value),
            "--token" => flags.token = Some(value),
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

fn backup_root(local: Option<String>) -> PathBuf {
    PathBuf::from(
        local
            .or_else(|| variable("OCD_CLI_BACKUP_DIR"))
            .unwrap_or_else(|| format!("{}/.local/share/ocd-backups", home())),
    )
}

fn sealed_key(local: &Path, flag: Option<String>) -> PathBuf {
    PathBuf::from(
        flag.or_else(|| variable("OCD_CLI_KEY_FILE"))
            .unwrap_or_else(|| format!("{}/master.key.enc", local.display())),
    )
}

/// A snapshot is a name inside the backup root, or a path.
fn snapshot_path(local: &Path, name: &str) -> PathBuf {
    let direct = PathBuf::from(name);
    if direct.is_absolute() || direct.exists() {
        direct
    } else {
        local.join(name)
    }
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
    let local = backup_root(flags.local);
    std::fs::create_dir_all(&local)
        .map_err(|error| format!("cannot create {}: {error}", local.display()))?;
    let options = Options {
        ssh: Ssh::new(target),
        remote_cmd: flags
            .command
            .or_else(|| variable("OCD_CLI_REMOTE_CMD"))
            .unwrap_or_else(|| "ocd".to_owned()),
        remote_key: flags
            .master_key
            .unwrap_or_else(|| format!("{remote}/master.key")),
        remote_dir: remote,
        key_file: sealed_key(&local, None),
        passphrase: variable("OCD_CLI_PASSPHRASE"),
        local,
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

fn restore(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    let name = flags
        .rest
        .first()
        .ok_or_else(|| format!("which snapshot?\n{}", usage()))?;
    let to = flags
        .to
        .clone()
        .ok_or_else(|| format!("restore needs --to <dir>\n{}", usage()))?;
    let to = PathBuf::from(to);

    // The library refuses a non-empty destination unless `force`; the CLI
    // additionally asks for the word, so a `--force` in a cron line still
    // cannot silently overwrite a live data directory.
    let occupied = std::fs::read_dir(&to)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    if occupied {
        if !flags.force {
            return Err(format!(
                "{} is not empty; pass --force and type `restore` to overwrite it",
                to.display()
            ));
        }
        confirm(&flags)?;
    }

    let local = backup_root(flags.local);
    let snapshot = snapshot_path(&local, name);
    let options = RestoreOptions {
        snapshot,
        to,
        store: local.join("attachments"),
        key_file: sealed_key(&local, flags.key),
        passphrase: variable("OCD_CLI_PASSPHRASE"),
        force: flags.force,
    };
    let report = restore::restore(&options).map_err(|error| error.to_string())?;
    println!(
        "restored {} database(s) and {} attachment(s) into {}",
        report.files,
        report.attachments,
        options.to.display()
    );
    println!(
        "master key written to {}",
        options.to.join("master.key").display()
    );
    print_counts(&report.databases);
    Ok(())
}

fn verify(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    let name = flags
        .rest
        .first()
        .ok_or_else(|| format!("which snapshot?\n{}", usage()))?;
    let local = backup_root(flags.local);
    let snapshot = snapshot_path(&local, name);
    let store = local.join("attachments");
    // Always hand `verify` the store: a snapshot that lists attachments must
    // fail when they cannot be checked, not print `0 verified`.
    let report =
        restore::verify(&snapshot, Some(store.as_path())).map_err(|error| error.to_string())?;
    println!(
        "{}: {} database(s) and {} attachment(s) verified",
        snapshot.display(),
        report.files,
        report.attachments.unwrap_or(0)
    );
    print_counts(&report.databases);
    Ok(())
}

/// `history import`: the 65.3 framework with the local fixture source; real
/// vendor sources arrive with 65.4 and later.
fn history_import(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", usage());
        return Ok(());
    }
    let flags = flags(args)?;
    if let Some(extra) = flags.rest.first() {
        return Err(format!(
            "history import takes no positional argument `{extra}`\n{}",
            usage()
        ));
    }
    let source_kind = flags
        .source
        .as_deref()
        .ok_or_else(|| format!("history import needs --source <kind>\n{}", usage()))?;
    let source: Box<dyn ocd::history_import::HistorySource> = match source_kind {
        "fixture" => {
            let dir = flags
                .fixture_dir
                .clone()
                .or_else(|| variable("OCD_HISTORY_FIXTURE_DIR"))
                .ok_or_else(|| {
                    "the fixture source needs --fixture-dir <dir> or OCD_HISTORY_FIXTURE_DIR"
                        .to_owned()
                })?;
            Box::new(ocd::history_import::FixtureSource::new(dir))
        }
        "dukascopy" => {
            return Err(
                "history source `dukascopy` is not enabled: 65.4 waits for the owner's terms"
                    .to_owned(),
            )
        }
        "databento" => {
            return Err("history source `databento` is out of plan (65.5 is postponed)".to_owned())
        }
        other => {
            return Err(format!(
                "unknown history source `{other}`; only `fixture` is available until 65.4"
            ))
        }
    };
    let symbol = flags
        .symbol
        .clone()
        .ok_or_else(|| format!("history import needs --symbol <id>\n{}", usage()))?;
    let parse_date = |flag: &str, value: Option<&String>| {
        let text = value.ok_or_else(|| format!("history import needs {flag} <yyyy-mm-dd>"))?;
        NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map_err(|_| format!("{flag}: `{text}` is not a yyyy-mm-dd date"))
    };
    let from = parse_date("--from", flags.from.as_ref())?;
    let to = parse_date("--to", flags.to.as_ref())?;
    let history_dir = flags
        .history_dir
        .clone()
        .or_else(|| variable("OCD_HISTORY_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(ocd::history::root_from_env);
    let store = ocd::history::HistoryStore::new(history_dir);
    let options = ocd::history_import::ImportOptions {
        symbol,
        from,
        to,
        dry_run: flags.dry_run,
    };
    let summary = match block_on(ocd::history_import::import(
        &store,
        source.as_ref(),
        &options,
    )) {
        Ok(summary) => summary,
        Err(error) => {
            print_import_log_days(store.root());
            return Err(error);
        }
    };
    if summary.dry_run {
        for plan in &summary.plans {
            println!(
                "would download {} {} {} ({} bytes)",
                summary.source, plan.day, plan.description, plan.bytes
            );
        }
        println!(
            "dry run: {} day(s), {} bytes, {} skipped",
            summary.days_planned, summary.bytes, summary.days_skipped
        );
        return Ok(());
    }
    for day in &summary.imported {
        println!(
            "imported {}: {} bars, {} bytes, dataset {}",
            day.day, day.bars, day.bytes, day.dataset_hash
        );
    }
    println!(
        "imported {} day(s), skipped {} day(s), {} bars, {} bytes, dataset {}",
        summary.days_imported,
        summary.days_skipped,
        summary.bars,
        summary.bytes,
        summary.dataset_hash.as_deref().unwrap_or("-")
    );
    if let Some(target) = flags.upload.as_deref() {
        if summary.days_imported == 0 {
            println!("upload skipped: no new history files");
        } else {
            let remote = flags
                .remote_dir
                .clone()
                .or_else(|| variable("OCD_CLI_HISTORY_REMOTE_DIR"))
                .unwrap_or_else(|| "/data/history".to_owned());
            let count = upload_history(target, &remote, store.root())?;
            println!("uploaded {count} history file(s) to {target}:{remote}");
        }
    }
    Ok(())
}

/// `history jobs`: the server's 65.3a REST routes, one CLI command each.
fn history_jobs_command(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", usage());
        return Ok(());
    }
    let flags = flags(args)?;
    let action = flags
        .rest
        .first()
        .ok_or_else(|| format!("history jobs needs an action\n{}", usage()))?;
    let id = flags.rest.get(1);
    let need_id = || {
        id.cloned()
            .ok_or_else(|| format!("history jobs {action} needs a job id\n{}", usage()))
    };
    let base = "/history/jobs";
    let body_for_create = |dry_run: bool| -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({
            "source": flags.source.clone().ok_or_else(|| "history jobs needs --source <kind>".to_owned())?,
            "symbol": flags.symbol.clone().ok_or_else(|| "history jobs needs --symbol <id>".to_owned())?,
            "from": flags.from.clone().ok_or_else(|| "history jobs needs --from <yyyy-mm-dd>".to_owned())?,
            "to": flags.to.clone().ok_or_else(|| "history jobs needs --to <yyyy-mm-dd>".to_owned())?,
            "dryRun": dry_run || flags.dry_run,
        }))
    };
    let (method, path, body) = match action.as_str() {
        "list" => ("GET", base.to_owned(), None),
        "get" => ("GET", format!("{base}/{}", need_id()?), None),
        "log" => ("GET", format!("{base}/{}/log", need_id()?), None),
        "create" => ("POST", base.to_owned(), Some(body_for_create(false)?)),
        "dry-run" | "dry_run" => ("POST", base.to_owned(), Some(body_for_create(true)?)),
        "start" | "pause" | "resume" | "cancel" => {
            ("POST", format!("{base}/{}/{}", need_id()?, action), None)
        }
        other => {
            return Err(format!(
                "unknown history jobs action `{other}`\n{}",
                usage()
            ))
        }
    };
    let result = block_on(client(&flags)?.rest(method, &path, body))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// On a stopped run the already committed days are still visible in the
/// import log; echo them so the output matches what was actually written.
fn print_import_log_days(root: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(root.join(ocd::history_import::IMPORT_LOG_FILE)) else {
        return;
    };
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if entry["entry"] != "day" {
            continue;
        }
        let Some(day) = entry["day"].as_str() else {
            continue;
        };
        println!(
            "imported {}: {} bars, {} bytes, dataset {}",
            day,
            entry["bars"].as_u64().unwrap_or(0),
            entry["bytes"].as_u64().unwrap_or(0),
            entry["datasetHash"].as_str().unwrap_or("-")
        );
    }
}

/// The box this CLI talks to: `--url`, `OCD_CLI_URL`, or the box's own port.
fn client(flags: &Flags) -> Result<Client, String> {
    let url = flags
        .url
        .clone()
        .or_else(|| variable("OCD_CLI_URL"))
        .unwrap_or_else(|| "http://127.0.0.1:8787".to_owned());
    let token = flags
        .token
        .clone()
        .or_else(|| variable("OCD_CLI_TOKEN"))
        .ok_or_else(|| "no token: pass --token or set OCD_CLI_TOKEN".to_owned())?;
    Ok(Client::new(&url, &token))
}

/// `run`: one registry command, the command's own JSON on stdout.
fn command(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    let name = flags
        .command
        .as_deref()
        .ok_or_else(|| format!("run needs --cmd <name>\n{}", usage()))?;
    let params = match flags.params.as_deref() {
        Some(text) => {
            serde_json::from_str(text).map_err(|error| format!("--params is not JSON: {error}"))?
        }
        None => serde_json::json!({}),
    };
    let result = block_on(client(&flags)?.call(name, params))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// `backtest run`: the box's engine on this laptop (56.11), same bundle and
/// same records. The job file is the HTTP route's `{ source, config }`.
fn backtest_run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", usage());
        return Ok(());
    }
    let flags = flags(args)?;
    let job = flags
        .rest
        .first()
        .ok_or_else(|| format!("backtest run needs a job file\n{}", usage()))?;
    // No default: recording is opt-in, or every run would create a git
    // repository in whatever directory the CLI was called from.
    let lab = flags.lab.clone().or_else(|| variable("OCD_LAB_DIR"));
    backtest::run(&backtest::Options {
        job,
        lab: lab.as_deref(),
        out: flags.out.as_deref(),
    })
}

/// `batch`: a JSON array of `{ "cmd", "params" }`, one line of output each,
/// stopped at the first failure with its one-based index.
fn batch(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    let path = flags
        .rest
        .first()
        .ok_or_else(|| format!("batch needs a file\n{}", usage()))?;
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(&text).map_err(|error| format!("{path}: {error}"))?;
    let client = client(&flags)?;
    for (index, entry) in entries.iter().enumerate() {
        let name = entry["cmd"]
            .as_str()
            .ok_or_else(|| format!("{path}: entry {} has no `cmd`", index + 1))?;
        let params = entry
            .get("params")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let result = block_on(client.call(name, params))
            .map_err(|error| format!("batch: command {} ({name}) failed: {error}", index + 1))?;
        println!("{result}");
    }
    Ok(())
}

/// `mcp`: a stdio MCP server that forwards to the box unchanged.
fn mcp(args: &[String]) -> Result<(), String> {
    let flags = flags(args)?;
    client(&flags)?.serve_stdio(std::io::stdin().lock(), std::io::stdout().lock())
}

fn print_counts(databases: &[(String, Counts)]) {
    for (name, counts) in databases {
        println!(
            "{name}: {} trades, {} journal notes, {} attachments, {} sources",
            counts.trades, counts.notes, counts.attachments, counts.sources
        );
    }
}

/// `--confirm restore`, or the same word typed on the terminal.
fn confirm(flags: &Flags) -> Result<(), String> {
    if flags.confirm.as_deref() == Some("restore") {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err("pass --confirm restore when stdin is not a terminal".to_owned());
    }
    print!("type `restore` to overwrite this directory: ");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if line.trim() == "restore" {
        Ok(())
    } else {
        Err("the restore was not confirmed".to_owned())
    }
}
