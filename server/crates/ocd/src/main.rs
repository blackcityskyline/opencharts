use std::{net::SocketAddr, process::ExitCode, sync::Arc, time::Duration};

use ocd::{
    config::Config,
    db,
    pricing::{self, Backoff, PriceSource},
    AppState,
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
    let pool = db::open(&config.db).await?;
    let state =
        AppState::new(pool.clone(), config.password).with_notifiers(ocd::notifier::from_env(pool));

    // OANDA needs a token. The crypto venues do not, so they are always
    // registered and one venue being unreachable leaves the rest alone (25.8).
    let oanda_client = match ocd::oanda::OandaClient::from_env() {
        Ok(client) => {
            state.set_oanda(client.clone());
            Some(client)
        }
        Err(error) => {
            tracing::info!("OANDA disabled: {error}");
            None
        }
    };

    let mut streams: Vec<Arc<dyn PriceSource>> = Vec::new();
    let binance_spot = Arc::new(ocd::binance::BinanceSource::spot());
    let binance_perp = Arc::new(ocd::binance::BinanceSource::perp());
    let bybit_spot = Arc::new(ocd::bybit::BybitSource::spot());
    let bybit_linear = Arc::new(ocd::bybit::BybitSource::linear());
    state.add_source(binance_spot.clone());
    state.add_source(binance_perp.clone());
    state.add_source(bybit_spot.clone());
    state.add_source(bybit_linear.clone());
    streams.push(binance_spot);
    streams.push(binance_perp);
    streams.push(bybit_spot);
    streams.push(bybit_linear);

    // The instrument lists are the symbol mapping. Fetch them in the
    // background with backoff: until one lands `Interest` resolves nothing
    // from that source and no guessed symbol reaches the venue (24.4).
    let interest = state.interest();
    for source in state.sources() {
        let interest = interest.clone();
        tokio::spawn(async move {
            pricing::learn_instruments(
                source.as_ref(),
                &interest,
                Duration::from_secs(1),
                Duration::from_secs(60),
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

    if let Some(client) = oanda_client {
        ocd::candles::spawn(client, state.clone(), config.symbols);
    }

    for stream in streams {
        let supervisor = pricing::Pricing::new(
            stream,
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
