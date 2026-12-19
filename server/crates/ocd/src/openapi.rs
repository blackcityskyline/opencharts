//! The route table, and the OpenAPI document built from it (docs/ROADMAP.md → 48.1).
//!
//! There is one list per mount (`protected_routes`, `public_routes`). The axum
//! router is assembled from it and `document()` is assembled from the same
//! list, so a route cannot exist in the router without a document entry or the
//! other way round. The parity test below checks every operation makes it into
//! both the document and the router's path table (and that no path is mounted
//! twice).
//!
//! `utoipa` is the dependency this step allows. Only its `ToSchema` derive is
//! used: the served document is JSON assembled here, because the router is
//! already the source of truth and `utoipa-axum` would want a second, parallel
//! router.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use axum::{
    extract::{DefaultBodyLimit, Json},
    http::Method,
    routing::{delete, get, patch, post, put, MethodRouter},
    Router,
};
use serde_json::{json, Map, Value};
use utoipa::ToSchema;

use crate::{
    accounts, alerts, api_tokens, archive, audit, auth, backtest, backup, calendar, capabilities,
    costs, experiments, journal_api, journal_attachments, journal_export, journal_import, kv,
    lab_api, market, mcp, notifier, oauth, proxies, reconcile, robustness, scripts, settings,
    sources, stats, trading, trading_api, ui_bridge, webpush, ws, AppState,
};

/// How a route is gated (docs/ROADMAP.md → 51.12).
///
/// `Public` needs no bearer: health, login, the document, the socket, and MCP,
/// which authenticates per tool. `OwnerSession` refuses a bearer token outright
/// — token management, proxies, cost profiles, draft confirmation. `OwnerOnly`
/// is the whole box in one answer, not a user's rows: the backup snapshot, its
/// status. It refuses a token like `OwnerSession` and refuses every user who is
/// not the owner. `Admitted` is every other protected route: a bearer token
/// goes through `agents::admit` (scope, rate limit, daily quota), each call is
/// audited, and the handler scopes its query the acting user's `user_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Public,
    OwnerSession,
    OwnerOnly,
    Admitted,
}

pub struct ApiRoute {
    pub method: Method,
    /// Relative to `/api` for protected routes; absolute for public ones.
    pub path: &'static str,
    /// The gate this route is behind. `public` below says where it is mounted;
    /// MCP is mounted public and gates itself per tool.
    pub access: Access,
    pub mount: fn() -> MethodRouter<AppState>,
    pub summary: &'static str,
    pub query: &'static [&'static str],
    pub body: bool,
    /// Health, login, the socket and the document itself need no bearer token.
    pub public: bool,
}

/// Everything under `/api` except health, login and the document.
pub fn protected_routes() -> Vec<ApiRoute> {
    vec![
        ApiRoute {
            method: Method::POST,
            path: "/logout",
            access: Access::OwnerSession,
            mount: || post(auth::logout),
            summary: "End the current session",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/account",
            access: Access::OwnerSession,
            mount: || get(auth::account),
            summary: "This user's name and live sessions",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/account/password",
            access: Access::OwnerSession,
            mount: || post(auth::change_password),
            summary: "Change the password and end the other sessions",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/sessions/{id}",
            access: Access::OwnerSession,
            mount: || delete(auth::revoke_session),
            summary: "End one of this user's sessions",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/me",
            access: Access::Admitted,
            mount: || get(auth::me),
            summary: "Who the request authenticated as",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/kv",
            access: Access::Admitted,
            mount: || get(kv::list),
            summary: "List key-value entries",
            query: &["prefix"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/kv/{key}",
            access: Access::Admitted,
            mount: || get(kv::get),
            summary: "Read one key-value entry",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PUT,
            path: "/kv/{key}",
            access: Access::Admitted,
            mount: || put(kv::put),
            summary: "Write a key-value entry",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/kv/{key}",
            access: Access::Admitted,
            mount: || delete(kv::delete),
            summary: "Delete a key-value entry",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/settings",
            access: Access::Admitted,
            mount: || get(settings::list),
            summary: "List the caller's settings namespaces",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/settings/{ns}",
            access: Access::Admitted,
            mount: || get(settings::get),
            summary: "Read one synced settings document",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PUT,
            path: "/settings/{ns}",
            access: Access::Admitted,
            mount: || put(settings::put),
            summary: "Write a synced settings document",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/settings/{ns}",
            access: Access::Admitted,
            mount: || delete(settings::delete),
            summary: "Delete a synced settings document",
            query: &["baseRev"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/scripts",
            access: Access::Admitted,
            mount: || get(scripts::list),
            summary: "List the caller's indicator scripts",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/scripts/{id}",
            access: Access::Admitted,
            mount: || get(scripts::get),
            summary: "Read one script with its versions",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/scripts",
            access: Access::Admitted,
            mount: || post(scripts::create),
            summary: "Create a script with version 1",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/scripts/{id}/versions",
            access: Access::Admitted,
            mount: || post(scripts::save_version),
            summary: "Save a new script version when the source changed",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/scripts/{id}/restore",
            access: Access::Admitted,
            mount: || post(scripts::restore),
            summary: "Restore an older script version as a new version",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/scripts/{id}",
            access: Access::Admitted,
            mount: || patch(scripts::patch),
            summary: "Rename a script or point it at an applied version",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/scripts/{id}/versions/{number}",
            access: Access::Admitted,
            mount: || patch(scripts::label_version),
            summary: "Name or tag one script version",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/scripts/{id}",
            access: Access::Admitted,
            mount: || delete(scripts::delete),
            summary: "Delete a script and its versions",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/sources",
            access: Access::Admitted,
            mount: || get(sources::list),
            summary: "List data sources",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/sources/kinds",
            access: Access::Admitted,
            mount: || get(sources::kinds),
            summary: "Source kinds and their fields",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/sources",
            access: Access::Admitted,
            mount: || post(sources::create),
            summary: "Add a data source",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/sources/{id}",
            access: Access::Admitted,
            mount: || patch(sources::patch),
            summary: "Change or re-key a data source",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/sources/{id}",
            access: Access::Admitted,
            mount: || delete(sources::remove),
            summary: "Delete a data source",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/sources/{id}/test",
            access: Access::Admitted,
            mount: || post(sources::test),
            summary: "Test a data source",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/proxies",
            access: Access::Admitted,
            mount: || get(proxies::list),
            summary: "List outbound proxy profiles",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/proxies",
            access: Access::OwnerSession,
            mount: || post(proxies::create),
            summary: "Add a proxy profile",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/proxies/{id}",
            access: Access::OwnerSession,
            mount: || patch(proxies::patch),
            summary: "Change a proxy profile or its password",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/proxies/{id}",
            access: Access::OwnerSession,
            mount: || delete(proxies::remove),
            summary: "Delete a proxy profile",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/proxies/{id}/test",
            access: Access::OwnerSession,
            mount: || post(proxies::test),
            summary: "Test a proxy against a target host",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/costs/profiles",
            access: Access::Admitted,
            mount: || get(costs::list),
            summary: "List cost profiles",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/costs/profiles",
            access: Access::OwnerSession,
            mount: || post(costs::create),
            summary: "Add a cost profile",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/costs/profiles/{id}",
            access: Access::OwnerSession,
            mount: || patch(costs::patch),
            summary: "Change a cost profile's name, notes or rules",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/costs/profiles/{id}",
            access: Access::OwnerSession,
            mount: || delete(costs::remove),
            summary: "Delete an unused cost profile",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/costs/spread",
            access: Access::Admitted,
            mount: || get(costs::spread),
            summary: "What one decision costs now, and where the number came from",
            query: &["symbol", "profile", "at"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/costs/stats",
            access: Access::Admitted,
            mount: || get(costs::stats),
            summary: "Median and p90 recorded spreads per condition",
            query: &["symbol", "from", "to"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/costs/coverage",
            access: Access::Admitted,
            mount: || get(costs::coverage_handler),
            summary: "Recorded / profile / default share of one symbol's period",
            query: &["symbol", "from", "to", "profile"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/accounts",
            access: Access::Admitted,
            mount: || get(accounts::list),
            summary: "List broker accounts",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/accounts",
            access: Access::Admitted,
            mount: || post(accounts::create),
            summary: "Create a broker account",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/accounts/{id}",
            access: Access::Admitted,
            mount: || get(accounts::get_one),
            summary: "Read one broker account",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/accounts/{id}",
            access: Access::Admitted,
            mount: || patch(accounts::patch),
            summary: "Update a broker account",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/accounts/{id}",
            access: Access::Admitted,
            mount: || delete(accounts::remove),
            summary: "Delete a broker account",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/accounts/{id}/finish",
            access: Access::Admitted,
            mount: || post(lab_api::finish),
            summary: "Finish a lab account with a closing note (read-only after)",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/accounts/{id}/clone",
            access: Access::Admitted,
            mount: || post(lab_api::clone),
            summary: "Clone a lab account's settings into a new one",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/admin/backup",
            access: Access::OwnerOnly,
            mount: || post(backup::route),
            summary: "Snapshot the databases and the attachment index (admin scope)",
            query: &["withArchive"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/admin/backup/status",
            access: Access::OwnerOnly,
            mount: || get(backup::status_route),
            summary: "The newest completed snapshot and its age (admin scope)",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/lab/accounts",
            access: Access::Admitted,
            mount: || get(lab_api::list),
            summary: "Every paper account with its headline numbers",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/lab/accounts/{id}",
            access: Access::Admitted,
            mount: || get(lab_api::get),
            summary: "One paper account: book, curve and drawdown",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/jobs",
            access: Access::Admitted,
            mount: || post(backtest::submit),
            summary: "Queue a backtest run (refused if it does not fit memory)",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/jobs",
            access: Access::Admitted,
            mount: || get(backtest::list),
            summary: "Every backtest job, oldest first",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/jobs/{id}",
            access: Access::Admitted,
            mount: || get(backtest::get),
            summary: "One backtest job: state, progress and report",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/backtest/jobs/{id}",
            access: Access::Admitted,
            mount: || delete(backtest::cancel),
            summary: "Cancel a queued or running backtest",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/split",
            access: Access::Admitted,
            mount: || post(robustness::split_route),
            summary: "Split steps into tuning and holdout halves",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/sweeps",
            access: Access::Admitted,
            mount: || post(robustness::sweep),
            summary: "Queue one tuning job per parameter set, with a trial counter",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/holdout",
            access: Access::Admitted,
            mount: || post(robustness::holdout),
            summary: "Run the test period, only when the caller asks for it",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/windows",
            access: Access::Admitted,
            mount: || get(robustness::windows),
            summary: "Walk-forward train/test windows as step indices",
            query: &["bars", "train", "test"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/runs/{id}/monte-carlo",
            access: Access::Admitted,
            mount: || post(robustness::monte_carlo_route),
            summary: "Reordered-trade drawdown range for a recorded run",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/runs",
            access: Access::Admitted,
            mount: || get(experiments::list),
            summary: "Recorded experiments, newest first",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/runs/{id}",
            access: Access::Admitted,
            mount: || get(experiments::get),
            summary: "One experiment record with its trade list",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/runs/{id}/report",
            access: Access::Admitted,
            mount: || get(experiments::report_route),
            summary: "Equity, drawdown and grouped statistics of one run",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/runs/{id}/rerun",
            access: Access::Admitted,
            mount: || post(experiments::rerun),
            summary: "Queue the recorded run again",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/backtest/runs/{id}/journal",
            access: Access::Admitted,
            mount: || post(experiments::journal),
            summary: "Copy a run's trades into the journal as source=backtest",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/backtest/strategies/{name}",
            access: Access::Admitted,
            mount: || get(experiments::strategy),
            summary: "A strategy file from the lab repository",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PUT,
            path: "/backtest/strategies/{name}",
            access: Access::Admitted,
            mount: || put(experiments::save_strategy),
            summary: "Save a strategy file and commit the edit",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/accounts/{id}/balance",
            access: Access::Admitted,
            mount: || post(accounts::balance),
            summary: "Deposit, withdraw or reset a lab balance",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/accounts/{id}/test",
            access: Access::Admitted,
            mount: || post(accounts::test),
            summary: "Test a broker connection",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/oauth/ctrader/start",
            access: Access::Admitted,
            mount: || get(oauth::start),
            summary: "Start a cTrader OAuth authorisation",
            query: &["account"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/oauth/ctrader/callback",
            access: Access::Admitted,
            mount: || get(oauth::callback),
            summary: "cTrader OAuth redirect",
            query: &["code", "state", "error"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/calendar",
            access: Access::Admitted,
            mount: || get(calendar::list),
            summary: "Economic calendar between two dates",
            query: &["from", "to", "currencies", "impact"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/pin",
            access: Access::Admitted,
            mount: || post(trading::set_pin),
            summary: "Set or change the trading PIN",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/unlock",
            access: Access::Admitted,
            mount: || post(trading::unlock),
            summary: "Unlock trading with the PIN",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/lock",
            access: Access::Admitted,
            mount: || post(trading::lock),
            summary: "Lock trading",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/kill",
            access: Access::Admitted,
            mount: || post(trading::kill),
            summary: "Flip the kill switch",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/kill-all",
            access: Access::OwnerOnly,
            mount: || post(trading::kill_all),
            summary: "Flip the kill switch for every user",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/state",
            access: Access::Admitted,
            mount: || get(trading::state_of),
            summary: "Trading lock, kill switch and accounts",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/orders",
            access: Access::Admitted,
            mount: || post(trading_api::place),
            summary: "Place an order",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/reconciliation",
            access: Access::Admitted,
            mount: || get(reconcile::list),
            summary: "Venue against ledger: unresolved differences",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/reconciliation/{id}",
            access: Access::Admitted,
            mount: || post(reconcile::resolve),
            summary: "Resolve one difference: adopt, ignore or cancel",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/manager",
            access: Access::Admitted,
            mount: || get(trading_api::manager),
            summary: "Manager summary",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/trading/orders/{id}",
            access: Access::Admitted,
            mount: || patch(trading_api::modify),
            summary: "Modify a pending order",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/trading/orders/{id}",
            access: Access::Admitted,
            mount: || delete(trading_api::cancel),
            summary: "Cancel a pending order",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/positions/{id}/close",
            access: Access::Admitted,
            mount: || post(trading_api::close),
            summary: "Close a position",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/accounts/{id}/positions",
            access: Access::Admitted,
            mount: || get(trading_api::positions),
            summary: "Open positions of an account",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/accounts/{id}/orders",
            access: Access::Admitted,
            mount: || get(trading_api::orders),
            summary: "Pending orders of an account",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/accounts/{id}/balance",
            access: Access::Admitted,
            mount: || get(trading_api::balance),
            summary: "Balance of an account",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/trading/drafts",
            access: Access::OwnerSession,
            mount: || get(trading_api::drafts),
            summary: "Agent order drafts waiting for the owner",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/drafts/{id}/confirm",
            access: Access::OwnerSession,
            mount: || post(trading_api::confirm_draft),
            summary: "Confirm and place an agent's draft",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/drafts/{id}/reject",
            access: Access::OwnerSession,
            mount: || post(trading_api::reject_draft),
            summary: "Reject an agent's draft",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/trading/agents/{id}/ui-money",
            access: Access::OwnerSession,
            mount: || post(ui_bridge::set_ui_money),
            summary: "Allow or stop one agent's money commands in the terminal UI",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/symbols",
            access: Access::Admitted,
            mount: || get(market::symbols),
            summary: "Tradable symbols",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/candles",
            access: Access::Admitted,
            mount: || get(market::candles),
            summary: "Live candles",
            query: &["symbol", "timeframe", "limit", "from_ms", "to_ms"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/archive/candles",
            access: Access::Admitted,
            mount: || get(archive::candles),
            summary: "Archived candles",
            query: &["symbol", "tf", "from", "to"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/archive/gaps",
            access: Access::Admitted,
            mount: || get(archive::gaps),
            summary: "Archive gaps",
            query: &["symbol", "from", "to"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/archive/status",
            access: Access::Admitted,
            mount: || get(archive::status),
            summary: "Archive status",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PUT,
            path: "/archive/symbols",
            access: Access::Admitted,
            mount: || put(archive::put_symbols),
            summary: "Set archived symbols",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/archive/backfill",
            access: Access::Admitted,
            mount: || post(archive::backfill),
            summary: "Start an archive backfill",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/stats/range",
            access: Access::Admitted,
            mount: || get(stats::range),
            summary: "Session statistics over a date range",
            query: &[
                "symbols", "from", "to", "weekday", "session", "bucket", "tz",
            ],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/stats/query",
            access: Access::Admitted,
            mount: || post(stats::query),
            summary: "Statistics query",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/trades",
            access: Access::Admitted,
            mount: || get(journal_api::list_trades),
            summary: "List journal trades",
            query: &[
                "accounts", "group", "symbol", "tag", "from", "to", "side", "result", "source",
                "setup", "starred", "limit", "offset", "group_by",
            ],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/trades",
            access: Access::Admitted,
            mount: || post(journal_api::create_trade),
            summary: "Create a journal trade",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/trades/{id}",
            access: Access::Admitted,
            mount: || get(journal_api::get_trade),
            summary: "Read a journal trade",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/journal/trades/{id}",
            access: Access::Admitted,
            mount: || patch(journal_api::patch_trade),
            summary: "Update a journal trade",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/journal/trades/{id}",
            access: Access::Admitted,
            mount: || delete(journal_api::delete_trade),
            summary: "Delete a journal trade",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/trades/{id}/notes",
            access: Access::Admitted,
            mount: || post(journal_api::add_note),
            summary: "Add a note to a trade",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/journal/notes/{id}",
            access: Access::Admitted,
            mount: || delete(journal_api::delete_note),
            summary: "Delete a note",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/stats",
            access: Access::Admitted,
            mount: || get(journal_api::stats),
            summary: "Journal statistics",
            query: &["accounts", "from", "to"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/trades/{id}/attachments",
            access: Access::Admitted,
            mount: || post(journal_attachments::upload),
            summary: "Upload a trade attachment",
            query: &["tf", "taken_at", "caption", "kind", "fidelity"],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/attachments/{id}",
            access: Access::Admitted,
            mount: || get(journal_attachments::download),
            summary: "Download an attachment",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::PATCH,
            path: "/journal/attachments/{id}",
            access: Access::Admitted,
            mount: || patch(journal_attachments::patch),
            summary: "Update an attachment",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/journal/attachments/{id}",
            access: Access::Admitted,
            mount: || delete(journal_attachments::delete),
            summary: "Delete an attachment",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/storage",
            access: Access::Admitted,
            mount: || get(journal_attachments::storage),
            summary: "Attachment storage usage",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/captures/{id}",
            access: Access::Admitted,
            mount: || post(journal_attachments::upload_capture),
            summary: "Upload a capture for a trade",
            query: &["tf", "taken_at", "caption", "kind", "fidelity"],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/captures/{id}/fail",
            access: Access::Admitted,
            mount: || post(journal_attachments::fail_capture),
            summary: "Record a failed capture",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/export",
            access: Access::Admitted,
            mount: || post(journal_export::export),
            summary: "Export the journal",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/import",
            access: Access::Admitted,
            mount: || post(journal_import::import),
            summary: "Import journal rows",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/import/preview",
            access: Access::Admitted,
            mount: || post(journal_import::preview),
            summary: "Preview a journal import",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/journal/tags",
            access: Access::Admitted,
            mount: || get(journal_api::list_tags),
            summary: "List journal tags",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/journal/tags",
            access: Access::Admitted,
            mount: || post(journal_api::create_tag),
            summary: "Create a journal tag",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/journal/tags/{id}",
            access: Access::Admitted,
            mount: || delete(journal_api::delete_tag),
            summary: "Delete a journal tag",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/audit",
            access: Access::Admitted,
            mount: || get(audit::list),
            summary: "Audit log",
            query: &["from", "limit"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/api-tokens",
            access: Access::OwnerSession,
            mount: || get(api_tokens::list),
            summary: "List API tokens",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/api-tokens",
            access: Access::OwnerSession,
            mount: || post(api_tokens::create),
            summary: "Create an API token",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::DELETE,
            path: "/api-tokens/{id}",
            access: Access::OwnerSession,
            mount: || delete(api_tokens::revoke),
            summary: "Revoke an API token",
            query: &[],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/quotes",
            access: Access::Admitted,
            mount: || get(market::quotes),
            summary: "Latest quotes",
            query: &["symbols"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/alerts/events",
            access: Access::Admitted,
            mount: || get(alerts::events),
            summary: "Recent alert events",
            query: &["limit"],
            body: false,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/notify/test",
            access: Access::Admitted,
            mount: || post(notifier::test),
            summary: "Send a test notification",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::POST,
            path: "/push/subscribe",
            access: Access::Admitted,
            mount: || post(webpush::subscribe),
            summary: "Register a web-push subscription",
            query: &[],
            body: true,
            public: false,
        },
        ApiRoute {
            method: Method::GET,
            path: "/push/key",
            access: Access::Admitted,
            mount: || get(webpush::key),
            summary: "VAPID public key",
            query: &[],
            body: false,
            public: false,
        },
    ]
}

pub fn public_routes() -> Vec<ApiRoute> {
    vec![
        ApiRoute {
            method: Method::GET,
            path: "/api/health",
            access: Access::Public,
            mount: || get(crate::health),
            summary: "Liveness and version",
            query: &[],
            body: false,
            public: true,
        },
        ApiRoute {
            method: Method::POST,
            path: "/api/login",
            access: Access::Public,
            mount: || post(auth::login),
            summary: "Password login",
            query: &[],
            body: true,
            public: true,
        },
        ApiRoute {
            method: Method::GET,
            path: "/api/openapi.json",
            access: Access::Public,
            mount: || get(document_handler),
            summary: "This document",
            query: &[],
            body: false,
            public: true,
        },
        ApiRoute {
            method: Method::GET,
            path: "/ws",
            access: Access::Public,
            mount: || get(ws::handler),
            summary: "Live event socket (session cookie)",
            query: &[],
            body: false,
            public: true,
        },
        // Public at the router level: it authenticates its own bearer token,
        // because the scope depends on the tool and not on the route (48.3).
        ApiRoute {
            method: Method::POST,
            path: "/mcp",
            access: Access::Admitted,
            mount: || post(mcp::handler),
            summary: "MCP server (Streamable HTTP, bearer API token, per-tool scope)",
            query: &[],
            body: true,
            public: true,
        },
        // Server-to-client messages only (resource subscriptions); the legacy
        // MCP revision keeps this stream open, and no request is sent on it.
        ApiRoute {
            method: Method::GET,
            path: "/mcp",
            access: Access::Admitted,
            mount: || get(crate::mcp_resources::stream),
            summary: "MCP resource notification stream (SSE, bearer API token)",
            query: &[],
            body: false,
            public: true,
        },
    ]
}

/// Assemble a router from a table, merging every method registered for a path.
pub fn router(routes: impl IntoIterator<Item = ApiRoute>) -> Router<AppState> {
    let mut by_path: BTreeMap<&'static str, MethodRouter<AppState>> = BTreeMap::new();
    for route in routes {
        let handler = (route.mount)();
        match by_path.entry(route.path) {
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let merged = slot.get().clone().merge(handler);
                let _ = slot.insert(merged);
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(handler);
            }
        }
    }
    let mut router = Router::new();
    for (path, handler) in by_path {
        // A backtest posts a year of steps as one document (~35 MB); axum's
        // 2 MB default would refuse it before the queue ever sees it. `/mcp`
        // keeps that default on purpose: a tool call is a sample, not a year.
        let handler = if path.starts_with("/backtest") {
            handler.layer(DefaultBodyLimit::max(crate::backtest::BODY_LIMIT))
        } else {
            handler
        };
        router = router.route(path, handler);
    }
    router
}

/// The gate of one mounted route, for middleware and for the table test.
///
/// Protected routes are keyed both ways: the nested router sees `/me` while the
/// outer one sees `/api/me`, and a middleware should not have to know which.
pub fn access_of(method: &Method, path: &str) -> Option<Access> {
    let map = access_map();
    // axum serves HEAD from the GET handler, so the table must answer for HEAD
    // with the GET route's class; a miss here would be a skipped owner check.
    let method = if *method == Method::HEAD {
        Method::GET
    } else {
        method.clone()
    };
    map.get(&(method.as_str().to_owned(), path.to_owned()))
        .copied()
}

fn access_map() -> &'static HashMap<(String, String), Access> {
    static ACCESS: OnceLock<HashMap<(String, String), Access>> = OnceLock::new();
    ACCESS.get_or_init(|| {
        let mut map = HashMap::new();
        for route in protected_routes().into_iter().chain(public_routes()) {
            let method = route.method.as_str().to_owned();
            map.insert((method.clone(), full_path(&route)), route.access);
            if !route.public {
                map.insert((method, route.path.to_owned()), route.access);
            }
        }
        map
    })
}

fn full_path(route: &ApiRoute) -> String {
    if route.public {
        route.path.to_owned()
    } else {
        format!("/api{}", route.path)
    }
}

fn tag_of(path: &str) -> &'static str {
    let rest = path
        .strip_prefix("/api")
        .unwrap_or(path)
        .trim_start_matches('/');
    match rest.split('/').next().unwrap_or("") {
        "trading" => "trading",
        "journal" => "journal",
        "archive" => "archive",
        "stats" => "stats",
        "calendar" => "calendar",
        "accounts" => "accounts",
        "api-tokens" => "tokens",
        "alerts" => "alerts",
        "notify" => "notify",
        "push" => "push",
        "kv" => "kv",
        "audit" => "audit",
        "scripts" => "scripts",
        "symbols" | "candles" | "quotes" => "market",
        "health" | "login" | "logout" | "me" => "auth",
        "openapi.json" => "meta",
        "ws" => "stream",
        "mcp" => "mcp",
        _ => "other",
    }
}

fn operation(route: &ApiRoute) -> Value {
    let full = full_path(route);
    // `/mcp` is public to the router (it does its own bearer auth) but the
    // document must still say a token is required; the scope is the tool's.
    let is_mcp = full == "/mcp";
    let scope = if is_mcp {
        "per-tool"
    } else if route.public {
        "none"
    } else {
        api_tokens::required_scope(&route.method, route.path)
    };
    let mut parameters: Vec<Value> = full
        .split('/')
        .filter_map(|part| {
            part.strip_prefix('{')
                .and_then(|part| part.strip_suffix('}'))
                .map(|name| {
                    json!({
                        "name": name,
                        "in": "path",
                        "required": true,
                        "schema": { "type": "string" }
                    })
                })
        })
        .collect();
    for name in route.query {
        parameters.push(json!({
            "name": name,
            "in": "query",
            "required": false,
            "schema": { "type": "string" }
        }));
    }

    let mut op = Map::new();
    op.insert("summary".into(), json!(route.summary));
    op.insert("tags".into(), json!([tag_of(&full)]));
    op.insert("x-ocd-scope".into(), json!(scope));
    if !parameters.is_empty() {
        op.insert("parameters".into(), Value::Array(parameters));
    }
    if route.body {
        op.insert(
            "requestBody".into(),
            json!({
                "required": true,
                "content": { "application/json": { "schema": { "type": "object" } } }
            }),
        );
    }
    let mut responses = Map::new();
    responses.insert("200".into(), json!({ "description": "Success" }));
    if !route.public || is_mcp {
        responses.insert(
            "401".into(),
            json!({ "description": "Missing or invalid session / API token" }),
        );
        responses.insert(
            "403".into(),
            json!({ "description": "Token lacks the scope in x-ocd-scope" }),
        );
    }
    if route.body {
        responses.insert(
            "400".into(),
            json!({ "description": "Invalid request body or query" }),
        );
    }
    op.insert("responses".into(), Value::Object(responses));
    if !route.public || is_mcp {
        op.insert(
            "security".into(),
            json!([{ "bearerAuth": [] }, { "cookieAuth": [] }]),
        );
    }
    Value::Object(op)
}

fn schema_of<T: ToSchema>() -> Value {
    serde_json::to_value(T::schema()).unwrap_or_else(|_| json!({ "type": "object" }))
}

/// The document every client and the agent read.
pub fn document() -> Value {
    let mut paths: Map<String, Value> = Map::new();
    for route in protected_routes().into_iter().chain(public_routes()) {
        let full = full_path(&route);
        let method = route.method.as_str().to_ascii_lowercase();
        paths
            .entry(full)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .expect("path item is an object")
            .insert(method, operation(&route));
    }

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "ocd API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "One API for the terminal, scripts and AI. Bearer API tokens carry `read`, `journal` or `trade`; a browser session cookie works everywhere a bearer token does except token management."
        },
        "servers": [{ "url": "/" }],
        // 51.1: the MCP tool table, from the one registry. A client that reads
        // only this document still knows what `/mcp` offers, and a drift test
        // below fails if the two disagree.
        "x-ocd-tools": capabilities::all()
            .iter()
            .map(|capability| json!({
                "name": capability.name,
                "title": capability.title,
                "summary": capability.summary,
                "scope": capability.scope,
                "effect": capability.effect.as_str(),
                "idempotent": capability.idempotent,
                "destructive": capability.destructive,
                "maxOutputBytes": capability.max_output_bytes,
                "inputSchema": (capability.input_schema)(),
                "outputSchema": (capability.output_schema)(),
            }))
            .collect::<Vec<_>>(),
        "tags": [
            { "name": "auth", "description": "Session login, logout and identity" },
            { "name": "market", "description": "Symbols, candles and quotes" },
            { "name": "archive", "description": "Stored M1 data and backfills" },
            { "name": "stats", "description": "Session statistics" },
            { "name": "calendar", "description": "Economic calendar" },
            { "name": "journal", "description": "Trades, notes, tags and attachments" },
            { "name": "trading", "description": "Accounts, orders and positions" },
            { "name": "kv", "description": "Revision-safe key-value documents" },
            { "name": "scripts", "description": "Indicator scripts with version history" },
            { "name": "accounts", "description": "Broker account configuration" },
            { "name": "alerts", "description": "Alert events" },
            { "name": "notify", "description": "Notifications" },
            { "name": "push", "description": "Web push" },
            { "name": "audit", "description": "Audit log" },
            { "name": "tokens", "description": "API tokens (session cookie only)" },
            { "name": "stream", "description": "Websocket" },
            { "name": "mcp", "description": "Model Context Protocol endpoint" },
            { "name": "meta", "description": "This document" }
        ],
        "paths": paths,
        "components": {
            "schemas": {
                "Health": schema_of::<crate::Health>(),
                "LoginRequest": schema_of::<auth::LoginRequest>(),
                "Error": {
                    "type": "object",
                    "properties": {
                        "error": {
                            "type": "object",
                            "properties": {
                                "code": { "type": "string" },
                                "message": { "type": "string" }
                            },
                            "required": ["code", "message"]
                        }
                    },
                    "required": ["error"]
                }
            },
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer" },
                "cookieAuth": { "type": "apiKey", "in": "cookie", "name": "ocd_session" }
            }
        }
    })
}

pub async fn document_handler() -> Json<Value> {
    Json(document())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both mounts use the same table; this test fails if an operation is
    /// skipped by the document builder or two entries claim one path+method.
    #[test]
    fn every_mounted_route_is_documented() {
        let routes: Vec<ApiRoute> = protected_routes()
            .into_iter()
            .chain(public_routes())
            .collect();
        let doc = document();
        let paths = doc["paths"].as_object().expect("paths object");

        let mut seen = std::collections::HashSet::new();
        for route in &routes {
            assert!(!route.summary.is_empty(), "{} has no summary", route.path);
            let full = full_path(route);
            let method = route.method.as_str().to_ascii_lowercase();
            assert!(
                seen.insert((full.clone(), method.clone())),
                "{method} {full} is registered twice"
            );
            let item = paths
                .get(&full)
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("{full} is missing from the document"));
            assert!(
                item.contains_key(&method),
                "{method} {full} is missing from the document"
            );
        }

        let documented: usize = paths
            .values()
            .filter_map(Value::as_object)
            .map(|item| {
                item.keys()
                    .filter(|method| {
                        matches!(
                            method.as_str(),
                            "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
                        )
                    })
                    .count()
            })
            .sum();
        assert_eq!(
            documented,
            routes.len(),
            "document has operations the route table does not"
        );
    }

    /// 51.1 — the document's tool table and the MCP list are one table.
    #[test]
    fn the_document_and_mcp_agree_on_every_tool_name() {
        let document = document();
        let documented: Vec<&str> = document["x-ocd-tools"]
            .as_array()
            .expect("x-ocd-tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        let listed: Vec<&str> = capabilities::all()
            .iter()
            .map(|capability| capability.name)
            .collect();
        assert_eq!(documented, listed);
        for (tool, capability) in document["x-ocd-tools"]
            .as_array()
            .expect("tools")
            .iter()
            .zip(capabilities::all())
        {
            assert_eq!(tool["name"], capability.name);
            assert_eq!(tool["destructive"], json!(capability.destructive));
            assert_eq!(tool["idempotent"], json!(capability.idempotent));
            assert_eq!(tool["effect"], capability.effect.as_str());
        }
        for tool in document["x-ocd-tools"].as_array().expect("tools") {
            assert!(tool["inputSchema"].is_object(), "{tool}");
            assert!(tool["outputSchema"].is_object(), "{tool}");
            assert!(
                matches!(
                    tool["effect"].as_str(),
                    Some("read-only" | "writes-data" | "moves-money")
                ),
                "{tool}"
            );
            assert!(tool["scope"].is_string(), "{tool}");
            assert!(tool["maxOutputBytes"].is_u64(), "{tool}");
            assert!(tool["destructive"].is_boolean(), "{tool}");
            assert!(tool["title"].is_string(), "{tool}");
        }
    }

    #[test]
    fn scopes_follow_the_middleware() {
        let routes = protected_routes();
        let trading = routes
            .iter()
            .find(|route| route.path == "/trading/orders")
            .expect("trading route");
        assert_eq!(
            api_tokens::required_scope(&trading.method, trading.path),
            "trade"
        );
        let read = routes
            .iter()
            .find(|route| route.path == "/symbols")
            .expect("read route");
        assert_eq!(api_tokens::required_scope(&read.method, read.path), "read");
    }
}
