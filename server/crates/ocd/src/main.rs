use std::{net::SocketAddr, process::ExitCode, time::Duration};

use ocd::{app, config::Config, db, pricing, AppState};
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
    let pool = db::open(&config.db).await?;
    let state =
        AppState::new(pool.clone(), config.password).with_notifiers(ocd::notifier::from_env(pool));
    // The instrument list is the symbol mapping: fetch it before anything adds
    // interest, or `DE30EUR` passes through as-is and OANDA rejects the stream.
    let client = ocd::oanda::OandaClient::from_env();
    if let Ok(client) = &client {
        match client.instruments().await {
            Ok(instruments) => state.interest().set_instruments(&instruments),
            Err(error) => tracing::warn!(%error, "instrument list unavailable"),
        }
    }

    let tracked = config.symbols.clone();
    state.interest().set_base(config.symbols);
    ocd::alerts::spawn(state.clone(), state.notifiers());

    match client {
        Ok(client) => {
            state.set_oanda(client.clone());
            ocd::candles::spawn(client, state.clone(), tracked);
            match pricing::OandaPricing::from_env() {
                Ok(source) => {
                    let supervisor = pricing::Pricing::new(
                        source,
                        state.clone(),
                        Duration::from_secs(30),
                        pricing::Backoff::new(Duration::from_secs(1), Duration::from_secs(60)),
                    );
                    tokio::spawn(supervisor.run());
                }
                Err(error) => tracing::warn!("price stream disabled: {error}"),
            }
        }
        Err(error) => tracing::info!("OANDA disabled: {error}"),
    }

    let listener = TcpListener::bind(&config.bind).await?;
    tracing::info!(bind = %config.bind, "ocd listening");
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
