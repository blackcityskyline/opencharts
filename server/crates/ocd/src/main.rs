use std::{net::SocketAddr, process::ExitCode, time::Duration, time::Instant};

use ocd::{config::Config, db, wiring, AppState};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    let format = tracing_subscriber::fmt().with_env_filter(ocd::log_filter());
    // `backup create --json` is parsed by the laptop's ocd-cli, so a warning
    // must not land in the middle of the JSON on stdout.
    if std::env::args().any(|arg| arg == "--json") {
        format.with_writer(std::io::stderr).init();
    } else {
        format.init();
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// `ocd backup create [--with-archive]`: one snapshot in
/// `OCD_DATA_DIR/backups/<utc timestamp>/`, old ones pruned to three.
async fn backup_command() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.first().map(String::as_str) != Some("create") {
        return Err("usage: ocd backup create [--with-archive] [--json]".into());
    }
    let data_dir = std::path::PathBuf::from(
        std::env::var("OCD_DATA_DIR")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/data".to_owned()),
    );
    let db = std::env::var("OCD_DB")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/data/ocd.sqlite".to_owned());
    let snapshot = ocd::backup::create(
        std::path::Path::new(&db),
        &data_dir,
        &data_dir.join("backups"),
        args.iter().any(|arg| arg == "--with-archive"),
    )
    .await?;
    if args.iter().any(|arg| arg == "--json") {
        println!("{}", ocd::backup::answer(&snapshot));
    } else {
        println!(
            "{} ({} bytes, {} attachment(s))",
            snapshot.dir.display(),
            snapshot.manifest.bytes,
            snapshot.manifest.attachments.len()
        );
    }
    Ok(())
}

/// `ocd reset-pin [user]` (74.7): clear the owner's PIN, unlock tokens and
/// failed-PIN counter, and revoke money-right agent tokens. Needs only the
/// database, not `OCD_PASSWORD` or the network.
async fn reset_pin_command() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let name = match args.as_slice() {
        [] => ocd::sources::owner(),
        [name] if !name.starts_with('-') => name.clone(),
        _ => return Err("usage: ocd reset-pin [user]".into()),
    };
    let db = std::env::var("OCD_DB")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/data/ocd.sqlite".to_owned());
    let path = std::path::Path::new(&db);
    if !path.exists() {
        return Err(format!("database `{db}` does not exist").into());
    }
    let pools = db::open(path).await?;
    let user_id = ocd::users::owner_id_by_name(&pools.write, &name)
        .await?
        .ok_or_else(|| format!("no enabled user `{name}`"))?;
    let revoked = ocd::trading::reset_pin(&pools.write, user_id).await?;
    println!("reset-pin: ok user={name} tokens_revoked={revoked}");
    Ok(())
}

/// `ocd schema-status`: read the live database's migration version against the
/// embedded migrations without migrating it. Used by deploy.sh before rollout.
async fn schema_status_command() -> Result<(), Box<dyn std::error::Error>> {
    let db = std::env::var("OCD_DB")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/data/ocd.sqlite".to_owned());
    let status = ocd::migration_check::schema_status(std::path::Path::new(&db)).await?;
    println!(
        "schema-status: exists={} current={} head={} pending={}",
        if status.exists { "yes" } else { "no" },
        status.current,
        status.head,
        if status.pending { "yes" } else { "no" }
    );
    Ok(())
}

/// `ocd user-create <name>`: add a non-owner user for deploy smoke runs. The
/// password is read from stdin so it never appears in a process argument.
async fn user_create_command() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let name = match args.as_slice() {
        [name] if !name.is_empty() && !name.starts_with('-') => name.clone(),
        _ => return Err("usage: ocd user-create <name> (password on stdin)".into()),
    };
    let db = std::env::var("OCD_DB")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/data/ocd.sqlite".to_owned());
    let path = std::path::Path::new(&db);
    if !path.exists() {
        return Err(format!("database `{db}` does not exist").into());
    }
    let mut password = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut password)?;
    let password = password.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        return Err("empty password on stdin".into());
    }
    let pools = db::open(path).await?;
    let id = ocd::users::create_user(&pools.write, &name, password).await?;
    println!("user-create: ok user={name} id={id}");
    Ok(())
}

/// `ocd user-delete <name>`: remove a temporary smoke user and all its rows.
async fn user_delete_command() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let name = match args.as_slice() {
        [name] if !name.is_empty() && !name.starts_with('-') => name.clone(),
        _ => return Err("usage: ocd user-delete <name>".into()),
    };
    let db = std::env::var("OCD_DB")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/data/ocd.sqlite".to_owned());
    let path = std::path::Path::new(&db);
    if !path.exists() {
        return Err(format!("database `{db}` does not exist").into());
    }
    let pools = db::open(path).await?;
    let rows = ocd::users::delete_user(&pools.write, &name).await?;
    println!("user-delete: ok user={name} rows={rows}");
    Ok(())
}

/// `ocd migrate-check <backup-copy.sqlite>` (73.16): migrate a temporary copy
/// of the backup and fail when any child-table row count changed.
async fn migration_check_command() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let path = match args.as_slice() {
        [path] => std::path::PathBuf::from(path),
        [] => {
            let data_dir = std::env::var("OCD_DATA_DIR")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "/data".to_owned());
            ocd::backup::latest_database(std::path::Path::new(&data_dir))?
        }
        _ => return Err("usage: ocd migrate-check [backup-copy.sqlite]".into()),
    };
    let counts = ocd::migration_check::check_copy(&path).await?;
    println!(
        "migration-check: ok trades={} trade_fills={} trade_tags={} notes={} attachments={} links={}",
        counts.trades,
        counts.trade_fills,
        counts.trade_tags,
        counts.notes,
        counts.attachments,
        counts.links
    );
    Ok(())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // The backup reads `OCD_DB` and `OCD_DATA_DIR` and nothing else: a box
    // whose trader password changed can still snapshot itself (53.1).
    if std::env::args().nth(1).as_deref() == Some("backup") {
        return backup_command().await;
    }
    // 73.16: the deploy procedure proves the migrations on a backup copy before
    // the live container runs them; this needs no server config or network.
    if std::env::args().nth(1).as_deref() == Some("migrate-check") {
        return migration_check_command().await;
    }
    // 74.7: resetting a PIN is a box-side repair, not a server start; no
    // password or master key is needed to clear the PIN and unlock tokens.
    if std::env::args().nth(1).as_deref() == Some("reset-pin") {
        return reset_pin_command().await;
    }
    if std::env::args().nth(1).as_deref() == Some("schema-status") {
        return schema_status_command().await;
    }
    if std::env::args().nth(1).as_deref() == Some("user-create") {
        return user_create_command().await;
    }
    if std::env::args().nth(1).as_deref() == Some("user-delete") {
        return user_delete_command().await;
    }
    let config = Config::from_env()?;
    let pools = db::open(&config.db).await?;
    let pool = pools.write;
    if std::env::args().nth(1).as_deref() == Some("calendar-backfill") {
        return calendar_backfill(&config, &pools.read).await;
    }
    // A configured key file must be readable and exactly 32 bytes: a short key
    // would silently make every stored secret unrecoverable after a deploy.
    let secrets = match config.master_key.as_deref() {
        Some(path) => Some(std::sync::Arc::new(ocd::secrets::SecretStore::from_file(
            path,
            pool.clone(),
        )?)),
        None => {
            tracing::warn!("OCD_MASTER_KEY_FILE is not set; the secret store is off");
            None
        }
    };
    // 69.2: the configured password becomes the owner's hash, once. A bind
    // failure is fatal: half-bound credentials must not serve logins.
    let owner_id =
        ocd::users::bind_owner_password(&pool, &ocd::sources::owner(), &config.password).await?;
    // 69.7: rows written before the per-user keys move to the owner's key
    // here, once. `OCD_SECRET_KEY_MODE=master` runs the move backwards, which
    // is how a deploy is undone: the previous image reads version-0 rows
    // only, so the new one must put them back before it is swapped out
    // (docs/OPERATIONS.md → secrets).
    let to_user_key = !matches!(
        std::env::var("OCD_SECRET_KEY_MODE").as_deref(),
        Ok("master")
    );
    if let Some(store) = secrets.as_deref() {
        match store.rekey(to_user_key).await {
            Ok((0, 0)) => {}
            Ok((moved, failed)) => tracing::info!(
                "69.7: moved {moved} secrets ({} key), {failed} left",
                if to_user_key { "user" } else { "master" }
            ),
            Err(error) => tracing::warn!("69.7: re-keying the secrets failed: {error}"),
        }
    }
    let state = AppState::new(pool.clone(), config.password.clone())
        .with_owner(owner_id)
        .with_reader(pools.read)
        .with_archive(ocd::archive::BackfillConfig::from_env(&config))
        .with_sessions(config.sessions.clone())
        .with_secrets(secrets)
        .with_trading_idle(config.trading_idle_secs)
        .with_conversion_ttl(config.conversion_ttl_secs);
    let state = if std::env::var("OCD_FIXTURE_BROKER").is_ok_and(|value| value == "1") {
        let factory: ocd::accounts::AdapterFactory = std::sync::Arc::new(|platform, credential| {
            if platform == "fixture" {
                Ok(Box::new(ocd::fixture_broker::FixtureBroker::new(
                    credential,
                )))
            } else {
                Err(format!("no adapter for platform {platform:?}"))
            }
        });
        state.with_adapters(Some(factory))
    } else {
        state
    };

    // 66.2: `ALL_PROXY`/`NO_PROXY` become the global default once; after that
    // the settings screen owns it.
    ocd::net::seed(&state).await;
    let global = ocd::net::route(&state, None).await;
    let state = state.with_notifiers(ocd::notifier::from_env(pool, &global));

    state.interest().set_base(
        config
            .symbols
            .iter()
            .chain(config.crypto_symbols.iter())
            .cloned(),
    );

    // The environment is a first-run seed: the values become rows once, and
    // after that the settings screen owns every key (50.4).
    match ocd::sources::import_env(&state, |key| std::env::var(key).ok()).await {
        Ok(imported) if imported > 0 => {
            tracing::info!(rows = imported, "sources imported from the environment")
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("the environment import failed: {error}"),
    }
    match ocd::scripts::import_legacy(&state).await {
        Ok(0) => {}
        Ok(imported) => tracing::info!(scripts = imported, "oc_scripts imported"),
        Err(error) => tracing::warn!("the oc_scripts import failed: {error}"),
    }

    // One list decides both what the router can serve and what the supervisors
    // stream, and it is re-read every few seconds (26.1, 50.4). With no rows at
    // all the environment still decides (a first start, or no master key).
    let mut feeds = wiring::Feeds::new();
    feeds.poll(&state, &config).await;
    ocd::alerts::spawn(state.clone(), state.notifiers());
    ocd::script_alerts::spawn(state.clone(), state.notifiers());
    ocd::notifier::spawn(state.clone());
    ocd::liveness::spawn(state.clone());
    ocd::archive::spawn(state.clone());
    ocd::backtest::spawn(state.clone());
    ocd::paper::spawn(state.clone());
    ocd::reconcile::spawn(state.clone());
    ocd::costs::spawn(state.clone());
    if config.calendar {
        tokio::spawn(ocd::calendar::supervise(
            state.clone(),
            Duration::from_secs(30 * 60),
        ));
        tokio::spawn(ocd::calendar::supervise_actuals(
            state.clone(),
            Duration::from_secs(30),
        ));
    }

    if let Some(client) = state.oanda() {
        ocd::candles::spawn(client, state.clone(), config.symbols.clone());
    }

    // One supervisor per venue: a dead Bybit reconnect cannot stall Binance.
    // The set follows the registry, so a settings edit restarts it in place.
    let polled = state.clone();
    let polled_config = config.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(wiring::POLL).await;
            feeds.poll(&polled, &polled_config).await;
        }
    });

    let listener = TcpListener::bind(&config.bind).await?;
    tracing::info!(bind = %config.bind, "ocd listening");
    axum::serve(
        listener,
        ocd::app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// `ocd calendar-backfill --from 2020-01 [--to now]` (46.3). One page every
/// 10 s; a rerun resumes at the first month `calendar_months` does not hold.
async fn calendar_backfill(
    config: &Config,
    pool: &sqlx::SqlitePool,
) -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let mut from = None;
    let mut to = None;
    let mut rest = args.iter().skip(2);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--from" => from = Some(rest.next().ok_or("`--from` needs `YYYY-MM`")?.clone()),
            "--to" => {
                to = Some(
                    rest.next()
                        .ok_or("`--to` needs `YYYY-MM` or `now`")?
                        .clone(),
                )
            }
            other => return Err(format!("unknown argument `{other}`").into()),
        }
    }
    let from = from.ok_or("`--from YYYY-MM` is required")?;
    let from = ocd::calendar::parse_month_arg(&from)?;
    let to = ocd::calendar::parse_month_arg(to.as_deref().unwrap_or("now"))?;
    if from > to {
        return Err("`--from` is after `--to`".into());
    }

    let before = std::fs::metadata(&config.db).map(|file| file.len()).ok();
    let started = Instant::now();
    let service = ocd::calendar::CalendarService::new(&ocd::net::Route::direct());
    // The site's terms forbid scraping; this fills the owner's own database.
    println!("reading one month page every 10 s; stop it freely, it resumes");
    let report = ocd::calendar::backfill(pool, &service, from, to, Duration::from_secs(10))
        .await
        .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
    let after = std::fs::metadata(&config.db).map(|file| file.len()).ok();

    println!("months done: {}", report.months);
    println!("months already done: {}", report.already_done);
    println!("rows written: {}", report.rows);
    println!("time: {} s", started.elapsed().as_secs());
    match (before, after) {
        (Some(before), Some(after)) => {
            println!("database grew: {} bytes", after.saturating_sub(before))
        }
        _ => println!("database grew: NOT MEASURED"),
    }
    Ok(())
}
