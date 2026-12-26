//! Pure logic shared by `ocd` and the browser: no I/O, no tokio, so this
//! crate also builds for `wasm32`.

pub mod agent;
pub mod alerts;
pub mod binance;
pub mod broker;
pub mod bybit;
pub mod calendar;
pub mod candles;
pub mod costs;
pub mod ctrader;
pub mod experiments;
pub mod gateway;
pub mod indicators;
pub mod journal;
pub mod journal_export;
pub mod journal_import;
pub mod journal_settings;
pub mod journal_stats;
pub mod journal_view;
pub mod lab;
pub mod manage;
pub mod mcp_prompts;
pub mod mcp_resources;
pub mod notifier;
pub mod oanda;
pub mod pricing;
pub mod robustness;
pub mod scripts;
pub mod sessions;
pub mod sizing;
pub mod source;
pub mod stats;
pub mod stepper;
pub mod tradeplan;
pub mod trading;
pub mod venue;
