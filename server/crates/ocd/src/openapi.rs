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
    costs, experiments, history_api, history_jobs, journal_api, journal_attachments,
    journal_export, journal_import, kv, lab_api, links, market, mcp, notifier, oauth, proxies,
    reconcile, replay_api, robustness, scripts, settings, sources, stats, trading, trading_api,
    ui_bridge, webpush, ws, AppState,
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
    /// The token capability row (`api_tokens::required_scope`), or `none` /
    /// `per-tool` for the public and self-gating routes.
    pub scope: &'static str,
    pub mount: fn() -> MethodRouter<AppState>,
    pub summary: &'static str,
    pub query: &'static [&'static str],
    pub body: bool,
    /// Health, login, the socket and the document itself need no bearer token.
    pub public: bool,
}

/// One protected route admission row: method, path, access, capability scope,
/// mount, summary, query and body.
type ProtectedRow = (
    Method,
    &'static str,
    Access,
    &'static str,
    fn() -> MethodRouter<AppState>,
    &'static str,
    &'static [&'static str],
    bool,
);

#[rustfmt::skip]
const PROTECTED_ROUTES: &[ProtectedRow] = &[
    (Method::POST, "/logout", Access::OwnerSession, "trade", || post(auth::logout), "End the current session", &[], false),
    (Method::GET, "/account", Access::OwnerSession, "read", || get(auth::account), "This user's name and live sessions", &[], false),
    (Method::POST, "/account/password", Access::OwnerSession, "trade", || post(auth::change_password), "Change the password and end the other sessions", &[], true),
    (Method::DELETE, "/sessions/{id}", Access::OwnerSession, "trade", || delete(auth::revoke_session), "End one of this user's sessions", &[], false),
    (Method::GET, "/me", Access::Admitted, "read", || get(auth::me), "Who the request authenticated as", &[], false),
    (Method::GET, "/kv", Access::Admitted, "read", || get(kv::list), "List key-value entries", &["prefix"], false),
    (Method::GET, "/kv/{key}", Access::Admitted, "read", || get(kv::get), "Read one key-value entry", &[], false),
    (Method::PUT, "/kv/{key}", Access::Admitted, "journal", || put(kv::put), "Write a key-value entry", &[], true),
    (Method::DELETE, "/kv/{key}", Access::Admitted, "journal", || delete(kv::delete), "Delete a key-value entry", &[], true),
    (Method::GET, "/settings", Access::Admitted, "read", || get(settings::list), "List the caller's settings namespaces", &[], false),
    (Method::GET, "/settings/{ns}", Access::Admitted, "read", || get(settings::get), "Read one synced settings document", &[], false),
    (Method::PUT, "/settings/{ns}", Access::Admitted, "journal", || put(settings::put), "Write a synced settings document", &[], true),
    (Method::DELETE, "/settings/{ns}", Access::Admitted, "journal", || delete(settings::delete), "Delete a synced settings document", &["baseRev"], false),
    (Method::GET, "/scripts", Access::Admitted, "read", || get(scripts::list), "List the caller's indicator scripts", &[], false),
    (Method::GET, "/scripts/{id}", Access::Admitted, "read", || get(scripts::get), "Read one script with its versions", &[], false),
    (Method::GET, "/scripts/{id}/diff", Access::Admitted, "read", || get(scripts::diff), "Diff a script version against the applied version", &["from", "to"], false),
    (Method::POST, "/scripts", Access::Admitted, "journal", || post(scripts::create), "Create a script with version 1", &[], true),
    (Method::POST, "/scripts/{id}/versions", Access::Admitted, "journal", || post(scripts::save_version), "Save a new script version when the source changed", &[], true),
    (Method::POST, "/scripts/{id}/restore", Access::Admitted, "journal", || post(scripts::restore), "Restore an older script version as a new version", &[], true),
    (Method::POST, "/scripts/{id}/apply", Access::OwnerSession, "journal", || post(scripts::apply), "Apply a script version as the owner", &[], true),
    (Method::GET, "/scripts/apply-requests", Access::OwnerSession, "read", || get(scripts::apply_requests), "Agent script apply requests waiting for the owner", &[], false),
    (Method::GET, "/scripts/armed", Access::OwnerSession, "read", || get(scripts::armed), "Server-armed scripts with their last run, duration and errors", &[], false),
    (Method::PATCH, "/scripts/{id}/arm", Access::OwnerSession, "journal", || patch(scripts::arm), "Arm or disarm a script for server bar-close alerts as the owner", &[], true),
    (Method::POST, "/scripts/apply-requests/{id}/confirm", Access::OwnerSession, "journal", || post(scripts::confirm_apply_request_route), "Confirm an agent script apply request", &[], false),
    (Method::POST, "/scripts/apply-requests/{id}/reject", Access::OwnerSession, "journal", || post(scripts::reject_apply_request_route), "Reject an agent script apply request", &[], false),
    (Method::PATCH, "/scripts/{id}", Access::Admitted, "journal", || patch(scripts::patch), "Rename a script or point it at an applied version", &[], true),
    (Method::PATCH, "/scripts/{id}/versions/{number}", Access::Admitted, "journal", || patch(scripts::label_version), "Name or tag one script version", &[], true),
    (Method::DELETE, "/scripts/{id}", Access::OwnerSession, "journal", || delete(scripts::delete), "Delete a script and its versions", &[], false),
    (Method::GET, "/sources", Access::Admitted, "read", || get(sources::list), "List data sources", &[], false),
    (Method::GET, "/sources/kinds", Access::Admitted, "read", || get(sources::kinds), "Source kinds and their fields", &[], false),
    (Method::POST, "/sources", Access::Admitted, "trade", || post(sources::create), "Add a data source", &[], true),
    (Method::PATCH, "/sources/{id}", Access::Admitted, "trade", || patch(sources::patch), "Change or re-key a data source", &[], true),
    (Method::DELETE, "/sources/{id}", Access::Admitted, "trade", || delete(sources::remove), "Delete a data source", &[], false),
    (Method::POST, "/sources/{id}/test", Access::Admitted, "trade", || post(sources::test), "Test a data source", &[], false),
    (Method::GET, "/proxies", Access::Admitted, "read", || get(proxies::list), "List outbound proxy profiles", &[], false),
    (Method::POST, "/proxies", Access::OwnerSession, "trade", || post(proxies::create), "Add a proxy profile", &[], true),
    (Method::PATCH, "/proxies/{id}", Access::OwnerSession, "trade", || patch(proxies::patch), "Change a proxy profile or its password", &[], true),
    (Method::DELETE, "/proxies/{id}", Access::OwnerSession, "trade", || delete(proxies::remove), "Delete a proxy profile", &[], false),
    (Method::POST, "/proxies/{id}/test", Access::OwnerSession, "trade", || post(proxies::test), "Test a proxy against a target host", &[], true),
    (Method::GET, "/costs/profiles", Access::Admitted, "read", || get(costs::list), "List cost profiles", &[], false),
    (Method::POST, "/costs/profiles", Access::OwnerSession, "trade", || post(costs::create), "Add a cost profile", &[], true),
    (Method::PATCH, "/costs/profiles/{id}", Access::OwnerSession, "trade", || patch(costs::patch), "Change a cost profile's name, notes or rules", &[], true),
    (Method::DELETE, "/costs/profiles/{id}", Access::OwnerSession, "trade", || delete(costs::remove), "Delete an unused cost profile", &[], false),
    (Method::GET, "/costs/spread", Access::Admitted, "read", || get(costs::spread), "What one decision costs now, and where the number came from", &["symbol", "profile", "at"], false),
    (Method::GET, "/costs/stats", Access::Admitted, "read", || get(costs::stats), "Median and p90 recorded spreads per condition", &["symbol", "from", "to"], false),
    (Method::GET, "/costs/coverage", Access::Admitted, "read", || get(costs::coverage_handler), "Recorded / profile / default share of one symbol's period", &["symbol", "from", "to", "profile"], false),
    (Method::GET, "/accounts", Access::Admitted, "read", || get(accounts::list), "List broker accounts", &[], false),
    (Method::POST, "/accounts", Access::Admitted, "trade", || post(accounts::create), "Create a broker account", &[], true),
    (Method::GET, "/accounts/{id}", Access::Admitted, "read", || get(accounts::get_one), "Read one broker account", &[], false),
    (Method::PATCH, "/accounts/{id}", Access::Admitted, "trade", || patch(accounts::patch), "Update a broker account", &[], true),
    (Method::DELETE, "/accounts/{id}", Access::Admitted, "trade", || delete(accounts::remove), "Delete a broker account", &[], false),
    (Method::POST, "/accounts/{id}/finish", Access::Admitted, "trade", || post(lab_api::finish), "Finish a lab account with a closing note (read-only after)", &[], true),
    (Method::POST, "/accounts/{id}/clone", Access::Admitted, "trade", || post(lab_api::clone), "Clone a lab account's settings into a new one", &[], true),
    (Method::POST, "/accounts/{id}/notes", Access::Admitted, "trade", || post(lab_api::add_note), "Add a dated note to a lab account", &[], true),
    (Method::PATCH, "/accounts/{id}/notes/{noteId}", Access::Admitted, "trade", || patch(lab_api::edit_note), "Edit a dated lab account note", &[], true),
    (Method::DELETE, "/accounts/{id}/notes/{noteId}", Access::Admitted, "trade", || delete(lab_api::delete_note), "Delete a dated lab account note", &[], false),
    (Method::POST, "/admin/backup", Access::OwnerOnly, "admin", || post(backup::route), "Snapshot the databases and the attachment index (admin scope)", &["withArchive"], false),
    (Method::GET, "/admin/backup/status", Access::OwnerOnly, "admin", || get(backup::status_route), "The newest completed snapshot and its age (admin scope)", &[], false),
    (Method::GET, "/lab/accounts", Access::Admitted, "read", || get(lab_api::list), "Every paper account with its headline numbers", &[], false),
    (Method::GET, "/lab/accounts/{id}", Access::Admitted, "read", || get(lab_api::get), "One paper account: book, curve and drawdown", &[], false),
    (Method::POST, "/backtest/jobs", Access::Admitted, "journal", || post(backtest::submit), "Queue a backtest run (refused if it does not fit memory)", &[], true),
    (Method::GET, "/backtest/jobs", Access::Admitted, "read", || get(backtest::list), "Every backtest job, oldest first", &[], false),
    (Method::GET, "/backtest/jobs/{id}", Access::Admitted, "read", || get(backtest::get), "One backtest job: state, progress and report", &[], false),
    (Method::DELETE, "/backtest/jobs/{id}", Access::Admitted, "journal", || delete(backtest::cancel), "Cancel a queued or running backtest", &[], false),
    (Method::POST, "/backtest/split", Access::Admitted, "journal", || post(robustness::split_route), "Split steps into tuning and holdout halves", &[], true),
    (Method::POST, "/backtest/sweeps", Access::Admitted, "journal", || post(robustness::sweep), "Queue one tuning job per parameter set, with a trial counter", &[], true),
    (Method::POST, "/backtest/holdout", Access::Admitted, "journal", || post(robustness::holdout), "Run the test period, only when the caller asks for it", &[], true),
    (Method::GET, "/backtest/windows", Access::Admitted, "read", || get(robustness::windows), "Walk-forward train/test windows as step indices", &["bars", "train", "test"], false),
    (Method::POST, "/backtest/runs/{id}/monte-carlo", Access::Admitted, "journal", || post(robustness::monte_carlo_route), "Reordered-trade drawdown range for a recorded run", &[], true),
    (Method::GET, "/backtest/runs", Access::Admitted, "read", || get(experiments::list), "Recorded experiments, newest first", &[], false),
    (Method::GET, "/backtest/runs/{id}", Access::Admitted, "read", || get(experiments::get), "One experiment record with its trade list", &[], false),
    (Method::GET, "/backtest/runs/{id}/report", Access::Admitted, "read", || get(experiments::report_route), "Equity, drawdown and grouped statistics of one run", &[], false),
    (Method::POST, "/backtest/runs/{id}/rerun", Access::Admitted, "journal", || post(experiments::rerun), "Queue the recorded run again", &[], false),
    (Method::POST, "/backtest/runs/{id}/journal", Access::Admitted, "journal", || post(experiments::journal), "Copy a run's trades into the journal as source=backtest", &[], true),
    (Method::GET, "/backtest/strategies/{name}", Access::Admitted, "read", || get(experiments::strategy), "A strategy file from the lab repository", &[], false),
    (Method::PUT, "/backtest/strategies/{name}", Access::Admitted, "journal", || put(experiments::save_strategy), "Save a strategy file and commit the edit", &[], true),
    (Method::POST, "/accounts/{id}/balance", Access::Admitted, "trade", || post(accounts::balance), "Deposit, withdraw or reset a lab balance", &[], true),
    (Method::POST, "/accounts/{id}/test", Access::Admitted, "trade", || post(accounts::test), "Test a broker connection", &[], true),
    (Method::GET, "/oauth/ctrader/start", Access::Admitted, "read", || get(oauth::start), "Start a cTrader OAuth authorisation", &["account"], false),
    (Method::GET, "/oauth/ctrader/callback", Access::Admitted, "read", || get(oauth::callback), "cTrader OAuth redirect", &["code", "state", "error"], false),
    (Method::GET, "/calendar", Access::Admitted, "read", || get(calendar::list), "Economic calendar between two dates", &["from", "to", "currencies", "impact"], false),
    (Method::POST, "/trading/pin", Access::Admitted, "trade", || post(trading::set_pin), "Set or change the trading PIN", &[], true),
    (Method::POST, "/trading/unlock", Access::Admitted, "trade", || post(trading::unlock), "Unlock trading with the PIN", &[], true),
    (Method::POST, "/trading/lock", Access::Admitted, "trade", || post(trading::lock), "Lock trading", &[], false),
    (Method::POST, "/trading/kill", Access::Admitted, "trade", || post(trading::kill), "Flip the kill switch", &[], true),
    (Method::POST, "/trading/kill-all", Access::OwnerOnly, "trade", || post(trading::kill_all), "Flip the kill switch for every user", &[], false),
    (Method::GET, "/trading/state", Access::Admitted, "trade", || get(trading::state_of), "Trading lock, kill switch and accounts", &[], false),
    (Method::POST, "/trading/orders", Access::Admitted, "trade", || post(trading_api::place), "Place an order", &[], true),
    (Method::GET, "/trading/reconciliation", Access::Admitted, "trade", || get(reconcile::list), "Venue against ledger: unresolved differences", &[], false),
    (Method::POST, "/trading/reconciliation/{id}", Access::Admitted, "trade", || post(reconcile::resolve), "Resolve one difference: adopt, ignore or cancel", &[], true),
    (Method::GET, "/trading/manager", Access::Admitted, "trade", || get(trading_api::manager), "Manager summary", &[], false),
    (Method::PATCH, "/trading/orders/{id}", Access::Admitted, "trade", || patch(trading_api::modify), "Modify a pending order", &[], true),
    (Method::DELETE, "/trading/orders/{id}", Access::Admitted, "trade", || delete(trading_api::cancel), "Cancel a pending order", &[], false),
    (Method::POST, "/trading/positions/{id}/close", Access::Admitted, "trade", || post(trading_api::close), "Close a position", &[], true),
    (Method::GET, "/trading/accounts/{id}/positions", Access::Admitted, "trade", || get(trading_api::positions), "Open positions of an account", &[], false),
    (Method::GET, "/trading/accounts/{id}/orders", Access::Admitted, "trade", || get(trading_api::orders), "Pending orders of an account", &[], false),
    (Method::GET, "/trading/accounts/{id}/balance", Access::Admitted, "trade", || get(trading_api::balance), "Balance of an account", &[], false),
    (Method::GET, "/trading/drafts", Access::OwnerSession, "trade", || get(trading_api::drafts), "Agent order drafts waiting for the owner", &[], false),
    (Method::POST, "/trading/drafts/{id}/confirm", Access::OwnerSession, "trade", || post(trading_api::confirm_draft), "Confirm and place an agent's draft", &[], true),
    (Method::POST, "/trading/drafts/{id}/reject", Access::OwnerSession, "trade", || post(trading_api::reject_draft), "Reject an agent's draft", &[], false),
    (Method::POST, "/trading/agents/{id}/ui-money", Access::OwnerSession, "trade", || post(ui_bridge::set_ui_money), "Allow or stop one agent's money commands in the terminal UI", &[], true),
    (Method::POST, "/trading/agents/stop-all", Access::OwnerSession, "trade", || post(crate::agent_trade::stop_all), "Stop every agent of this user and disarm server scripts", &[], false),
    (Method::GET, "/symbols", Access::Admitted, "read", || get(market::symbols), "Tradable symbols", &[], false),
    (Method::GET, "/links", Access::Admitted, "read", || get(links::list_links), "Links between runs, accounts, trades and sessions", &["from", "to"], false),
    (Method::POST, "/replay/sessions", Access::Admitted, "trade", || post(replay_api::create), "Start a replay session on a lab account", &[], true),
    (Method::GET, "/replay/sessions", Access::Admitted, "read", || get(replay_api::list), "List replay sessions with their trade counts", &["accountId"], false),
    (Method::PATCH, "/replay/sessions/{id}", Access::Admitted, "trade", || patch(replay_api::patch), "Update a replay session cursor or state", &[], true),
    (Method::POST, "/replay/sessions/{id}/bars", Access::Admitted, "trade", || post(replay_api::bars), "Feed revealed replay bars to the lab broker", &[], true),
    (Method::POST, "/replay/sessions/{id}/end", Access::Admitted, "trade", || post(replay_api::end), "End a replay session and keep its trades", &[], false),
    (Method::DELETE, "/replay/sessions/{id}", Access::Admitted, "trade", || delete(replay_api::discard), "Discard a replay session and remove its trades", &[], false),
    (Method::GET, "/history/symbols", Access::Admitted, "read", || get(history_api::symbols), "History series with dataset kinds", &[], false),
    (Method::GET, "/history/read", Access::Admitted, "read", || get(history_api::read), "Read history bars in single or composite mode", &["symbol", "tf", "from", "to", "mode", "adjust", "source"], false),
    (Method::GET, "/history/quality", Access::Admitted, "read", || get(history_api::quality), "History quality report: coverage, gaps, jumps and live overlap", &["symbol", "from", "to", "source", "session", "holidays"], false),
    (Method::GET, "/history/jobs", Access::Admitted, "read", || get(history_jobs::list), "List this user's background history download jobs", &[], false),
    (Method::POST, "/history/jobs", Access::Admitted, "journal", || post(history_jobs::create), "Create a history download job or a dry-run estimate", &[], true),
    (Method::GET, "/history/jobs/{id}", Access::Admitted, "read", || get(history_jobs::get), "One history download job", &[], false),
    (Method::GET, "/history/jobs/{id}/log", Access::Admitted, "read", || get(history_jobs::log_route), "The import log of one history job", &[], false),
    (Method::POST, "/history/jobs/{id}/start", Access::Admitted, "journal", || post(history_jobs::start), "Start a pending history job (paid sources need spend)", &[], false),
    (Method::POST, "/history/jobs/{id}/pause", Access::Admitted, "journal", || post(history_jobs::pause), "Pause a history job after its current day", &[], false),
    (Method::POST, "/history/jobs/{id}/resume", Access::Admitted, "journal", || post(history_jobs::resume), "Resume a paused history job on its next day", &[], false),
    (Method::POST, "/history/jobs/{id}/cancel", Access::Admitted, "journal", || post(history_jobs::cancel), "Cancel a history job", &[], false),
    (Method::GET, "/candles", Access::Admitted, "read", || get(market::candles), "Live candles", &["symbol", "timeframe", "limit", "from_ms", "to_ms"], false),
    (Method::GET, "/archive/candles", Access::Admitted, "read", || get(archive::candles), "Archived candles", &["symbol", "tf", "from", "to"], false),
    (Method::GET, "/archive/gaps", Access::Admitted, "read", || get(archive::gaps), "Archive gaps", &["symbol", "from", "to"], false),
    (Method::GET, "/archive/status", Access::Admitted, "read", || get(archive::status), "Archive status", &[], false),
    (Method::PUT, "/archive/symbols", Access::Admitted, "trade", || put(archive::put_symbols), "Set archived symbols", &[], true),
    (Method::POST, "/archive/backfill", Access::Admitted, "trade", || post(archive::backfill), "Start an archive backfill", &[], true),
    (Method::GET, "/stats/range", Access::Admitted, "read", || get(stats::range), "Session statistics over a date range", &["symbols", "from", "to", "weekday", "session", "bucket", "tz"], false),
    (Method::POST, "/stats/query", Access::Admitted, "read", || post(stats::query), "Statistics query", &[], true),
    (Method::GET, "/journal/trades", Access::Admitted, "journal:read", || get(journal_api::list_trades), "List journal trades", &["accounts", "group", "symbol", "tag", "from", "to", "side", "result", "source", "includePaper", "setup", "starred", "limit", "offset", "group_by"], false),
    (Method::POST, "/journal/trades", Access::Admitted, "journal", || post(journal_api::create_trade), "Create a journal trade", &[], true),
    (Method::GET, "/journal/trades/{id}", Access::Admitted, "journal:read", || get(journal_api::get_trade), "Read a journal trade", &[], false),
    (Method::PATCH, "/journal/trades/{id}", Access::Admitted, "journal", || patch(journal_api::patch_trade), "Update a journal trade", &[], true),
    (Method::DELETE, "/journal/trades/{id}", Access::Admitted, "journal", || delete(journal_api::delete_trade), "Delete a journal trade", &[], false),
    (Method::POST, "/journal/trades/{id}/notes", Access::Admitted, "journal", || post(journal_api::add_note), "Add a note to a trade", &[], true),
    (Method::DELETE, "/journal/notes/{id}", Access::Admitted, "journal", || delete(journal_api::delete_note), "Delete a note", &[], false),
    (Method::GET, "/journal/stats", Access::Admitted, "journal:read", || get(journal_api::stats), "Journal statistics", &["accounts", "from", "to", "includePaper"], false),
    (Method::POST, "/journal/trades/{id}/attachments", Access::Admitted, "journal", || post(journal_attachments::upload), "Upload a trade attachment", &["tf", "taken_at", "caption", "kind", "fidelity"], true),
    (Method::GET, "/journal/attachments/{id}", Access::Admitted, "journal:read", || get(journal_attachments::download), "Download an attachment", &[], false),
    (Method::PATCH, "/journal/attachments/{id}", Access::Admitted, "journal", || patch(journal_attachments::patch), "Update an attachment", &[], true),
    (Method::DELETE, "/journal/attachments/{id}", Access::Admitted, "journal", || delete(journal_attachments::delete), "Delete an attachment", &[], false),
    (Method::GET, "/journal/storage", Access::Admitted, "journal:read", || get(journal_attachments::storage), "Attachment storage usage", &[], false),
    (Method::POST, "/journal/captures/{id}", Access::Admitted, "journal", || post(journal_attachments::upload_capture), "Upload a capture for a trade", &["tf", "taken_at", "caption", "kind", "fidelity"], true),
    (Method::POST, "/journal/captures/{id}/fail", Access::Admitted, "journal", || post(journal_attachments::fail_capture), "Record a failed capture", &[], true),
    (Method::POST, "/journal/export", Access::Admitted, "journal", || post(journal_export::export), "Export the journal", &[], true),
    (Method::POST, "/journal/import", Access::Admitted, "journal", || post(journal_import::import), "Import journal rows", &[], true),
    (Method::POST, "/journal/import/preview", Access::Admitted, "journal", || post(journal_import::preview), "Preview a journal import", &[], true),
    (Method::GET, "/journal/tags", Access::Admitted, "journal:read", || get(journal_api::list_tags), "List journal tags", &[], false),
    (Method::POST, "/journal/tags", Access::Admitted, "journal", || post(journal_api::create_tag), "Create a journal tag", &[], true),
    (Method::DELETE, "/journal/tags/{id}", Access::Admitted, "journal", || delete(journal_api::delete_tag), "Delete a journal tag", &[], false),
    (Method::GET, "/audit", Access::Admitted, "read", || get(audit::list), "Audit log", &["from", "limit"], false),
    (Method::GET, "/api-tokens", Access::OwnerSession, "read", || get(api_tokens::list), "List API tokens", &[], false),
    (Method::POST, "/api-tokens", Access::OwnerSession, "trade", || post(api_tokens::create), "Create an API token", &[], true),
    (Method::DELETE, "/api-tokens/{id}", Access::OwnerSession, "trade", || delete(api_tokens::revoke), "Revoke an API token", &[], false),
    (Method::GET, "/quotes", Access::Admitted, "read", || get(market::quotes), "Latest quotes", &["symbols"], false),
    (Method::GET, "/alerts/events", Access::Admitted, "read", || get(alerts::events), "Recent alert events", &["limit", "drawingId"], false),
    (Method::POST, "/alerts/preview", Access::Admitted, "read", || post(alerts::preview), "Preview what a drawing alert would have fired on the archive", &[], true),
    (Method::POST, "/notify/test", Access::Admitted, "trade", || post(notifier::test), "Send a test notification", &[], true),
    (Method::POST, "/push/subscribe", Access::Admitted, "trade", || post(webpush::subscribe), "Register a web-push subscription", &[], true),
    (Method::GET, "/push/key", Access::Admitted, "read", || get(webpush::key), "VAPID public key", &[], false),
];

/// Everything under `/api` except health, login and the document.
pub fn protected_routes() -> Vec<ApiRoute> {
    PROTECTED_ROUTES
        .iter()
        .map(|row| ApiRoute {
            method: row.0.clone(),
            path: row.1,
            access: row.2,
            scope: row.3,
            mount: row.4,
            summary: row.5,
            query: row.6,
            body: row.7,
            public: false,
        })
        .collect()
}
pub fn public_routes() -> Vec<ApiRoute> {
    vec![
        ApiRoute {
            method: Method::GET,
            path: "/api/health",
            access: Access::Public,
            scope: "none",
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
            scope: "none",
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
            scope: "none",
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
            scope: "none",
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
            scope: "per-tool",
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
            scope: "per-tool",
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
    let scope = route.scope;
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
            json!({
                "description": "Forbidden: token scope, wrong_pin, wrong_password, or a rule refusal"
            }),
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
            { "name": "history", "description": "Deep history store and seam" },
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
