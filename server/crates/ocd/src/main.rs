use std::{net::SocketAddr, process::ExitCode, time::Duration, time::Instant};

use ocd::{
    config::Config,
    db,
    pricing::{self, Backoff},
    wiring, AppState,
};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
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
    let state = AppState::new(pool.clone(), config.password.clone())
        .with_reader(pools.read)
        .with_notifiers(ocd::notifier::from_env(pool))
        .with_archive(ocd::archive::BackfillConfig::from_env(&config))
        .with_sessions(config.sessions.clone())
        .with_secrets(secrets)
        .with_trading_idle(config.trading_idle_secs);

    // One list decides both what the router can serve and what the supervisors
    // stream: OANDA when a token is configured, then the four crypto markets
    // (26.1 — they had drifted apart and FX had no stream at all).
    let sources = wiring::build_sources(&config);
    for wired in &sources {
        state.add_source(wired.market.clone());
    }

    // The instrument lists are the symbol mapping and the `/api/symbols`
    // cache. Refresh them in the background: until one lands `Interest`
    // resolves nothing from that source, and a failed refresh keeps the last
    // good list (24.4, 26.7).
    let interest = state.interest();
    for wired in &sources {
        let source = wired.market.clone();
        let interest = interest.clone();
        tokio::spawn(async move {
            pricing::refresh_instruments(
                source.as_ref(),
                &interest,
                Duration::from_secs(600),
                Duration::from_secs(1),
            )
            .await;
        });
    }

    state.interest().set_base(
        config
            .symbols
            .iter()
            .chain(config.crypto_symbols.iter())
            .cloned(),
    );
    ocd::alerts::spawn(state.clone(), state.notifiers());
    ocd::archive::spawn(state.clone());
    ocd::paper::spawn(state.clone());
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

    if let Some(client) = wiring::oanda_client(&config) {
        ocd::candles::spawn(client, state.clone(), config.symbols);
    }

    // One supervisor per venue: a dead Bybit reconnect cannot stall Binance.
    for wired in sources {
        let supervisor = pricing::Pricing::new(
            wired.stream,
            state.clone(),
            Duration::from_secs(30),
            Backoff::new(Duration::from_secs(1), Duration::from_secs(60)),
        );
        tokio::spawn(supervisor.run());
    }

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
    let service = ocd::calendar::CalendarService::new();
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
