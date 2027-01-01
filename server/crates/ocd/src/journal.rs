//! Trade journal ingest (docs/ROADMAP.md → 42.2).
//!
//! Two entry points, one store. `ingest_events` runs on the live broker event
//! stream: `Filled` opens or grows a position, `Closed` reduces it.
//! `sync` runs on start and hourly from the venue's own deal list, which is
//! also what an adapter without a live stream has.
//!
//! Both paths are idempotent on `(trade, ts, kind)`, so a restart, a replay or
//! an overlapping sync never counts an execution twice. After every new fill
//! the trade row is rebuilt by `oc_core::journal::build_trade`, the same
//! arithmetic the fixtures pin.

use std::collections::HashMap;

use oc_core::{
    broker::{BrokerEvent, CloseReason, Deal, Side},
    journal::{build_trade, excursions, Fill, FillKind, SymbolSpec},
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use crate::{
    archive::{Archive, Timeframe},
    now_seconds,
};

use oc_core::journal_view::{fill_kind_text, fit_view_state, side_text, status_text};

pub struct JournalService {
    pool: SqlitePool,
    specs: HashMap<String, SymbolSpec>,
    sessions: oc_core::sessions::Sessions,
    /// Connected tabs for 42.9; `None` in the context-only callers.
    captures: Option<std::sync::Arc<crate::captures::CaptureHub>>,
}

impl JournalService {
    pub fn new(pool: SqlitePool) -> Self {
        JournalService {
            pool,
            specs: HashMap::new(),
            sessions: oc_core::sessions::Sessions::defaults(),
            captures: None,
        }
    }

    pub fn with_captures(mut self, hub: std::sync::Arc<crate::captures::CaptureHub>) -> Self {
        self.captures = Some(hub);
        self
    }

    /// Ask for the automatic screenshots of this trade event (42.9). A capture
    /// failure is logged, never allowed to undo the trade.
    async fn notify_capture(&self, trade_id: &str, event: &str) {
        let Some(hub) = &self.captures else {
            return;
        };
        let service = crate::captures::CaptureService::new(self.pool.clone(), hub.clone());
        match service.on_event(trade_id, event).await {
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, trade = %trade_id, event, "capture request"),
        }
    }

    /// The session list of 38.1 decides the `session` column.
    pub fn with_sessions(mut self, sessions: oc_core::sessions::Sessions) -> Self {
        self.sessions = sessions;
        self
    }

    /// The contract spec the trade is valued with. `/api/symbols` has the same
    /// three numbers; without one a deal cannot be turned into money.
    pub fn set_spec(&mut self, symbol: &str, spec: SymbolSpec) {
        self.specs.insert(symbol.to_owned(), spec);
    }

    /// The chart as the owner saw it at entry (42.7): drawings of this symbol,
    /// the placed indicator instances (params, style, edited source, intervals),
    /// the chart type, the chart theme and the timezone. Read once from the kv
    /// store, so a later edit on the live chart cannot change the copy.
    pub async fn view_state(&self, symbol: &str) -> Value {
        self.view_state_for(symbol, None).await
    }

    /// The same state for the owner of the trade being written; `None` keeps
    /// the legacy owner-plus-unassigned scope.
    async fn view_state_for(&self, symbol: &str, user_id: Option<i64>) -> Value {
        let drawings = self
            .kv_json(user_id, &format!("oc_drawings_{symbol}"))
            .await
            .unwrap_or_else(|| json!([]));
        let indicators = self
            .kv_json(user_id, "oc_indicators")
            .await
            .unwrap_or_else(|| json!([]));
        let prefs = self.chart_prefs(user_id).await;
        let text = |key: &str| prefs.get(key).and_then(Value::as_str).map(str::to_owned);
        let mut state = json!({
            "symbol": symbol,
            // The chart has one style; kept so the field exists for the
            // renderer that asks what was on screen.
            "chartType": "candlestick",
            "drawings": drawings,
            "indicators": indicators,
            "theme": text("themeId").unwrap_or_default(),
            "timezone": text("timezone").unwrap_or_else(|| "local".to_owned()),
            "capturedAt": now_seconds(),
        });
        fit_view_state(&mut state);
        state
    }

    async fn kv_json(&self, user_id: Option<i64>, key: &str) -> Option<Value> {
        let raw = crate::kv::get_value(&self.pool, user_id, key)
            .await
            .ok()
            .flatten()?;
        serde_json::from_str(&raw).ok()
    }

    /// `trader_prefs`: the chart preferences of 42.7, stored as JSON text.
    async fn chart_prefs(&self, user_id: Option<i64>) -> serde_json::Map<String, Value> {
        crate::kv::get_value(&self.pool, user_id, "trader_prefs")
            .await
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Store the state once, at the trade's first write.
    async fn freeze_view_state(
        &self,
        trade_id: &str,
        symbol: &str,
        user_id: Option<i64>,
    ) -> Result<(), String> {
        let state = self.view_state_for(symbol, user_id).await.to_string();
        sqlx::query("UPDATE trades SET view_state = ? WHERE id = ? AND view_state IS NULL")
            .bind(state)
            .bind(trade_id)
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn spec(&self, symbol: &str) -> Result<&SymbolSpec, String> {
        self.specs
            .get(symbol)
            .ok_or_else(|| format!("no symbol spec for {symbol}"))
    }

    /// Live events. A `Filled` with no position id is skipped: the adapter
    /// cannot say which trade it belongs to, and `sync` will bring it.
    pub async fn ingest_events(
        &self,
        account: &str,
        events: &[BrokerEvent],
    ) -> Result<usize, String> {
        let mut written = 0;
        for event in events {
            match event {
                BrokerEvent::Filled {
                    position_id: Some(position_id),
                    symbol,
                    side,
                    price,
                    lots,
                    commission,
                    swap,
                    costs_unknown,
                    entry_time_unknown,
                    ts,
                    ..
                } => {
                    let trade = match self.trade(account, position_id).await? {
                        Some(trade) => trade,
                        None => {
                            self.open_trade(account, position_id, symbol, *side, *ts)
                                .await?
                        }
                    };
                    // An opposite-side fill is a close; the `Closed` event
                    // that follows carries the same execution.
                    if trade.side != *side {
                        continue;
                    }
                    // An entry is the first one by time, so a replay derives
                    // the same kind instead of looking at the fill count.
                    let earlier: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM trade_fills WHERE trade_id = ? AND ts < ? \
                         AND kind IN ('entry', 'add')",
                    )
                    .bind(&trade.id)
                    .bind(ts)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(|error| error.to_string())?;
                    let kind = if earlier == 0 {
                        FillKind::Entry
                    } else {
                        FillKind::Add
                    };
                    written += self
                        .append_fill(
                            &trade.id,
                            &Fill {
                                ts: *ts,
                                kind,
                                side: *side,
                                price: *price,
                                lots: *lots,
                                gross: None,
                                // The broker's cost is positive; the journal
                                // stores a cost as a negative contribution to
                                // `net`.
                                commission: -commission,
                                swap: -swap,
                                costs_unknown: *costs_unknown,
                                entry_time_unknown: *entry_time_unknown,
                            },
                            &trade.symbol,
                        )
                        .await?;
                }
                BrokerEvent::Closed {
                    position_id,
                    price,
                    lots,
                    reason,
                    gross,
                    commission,
                    swap,
                    costs_unknown,
                    ts,
                } => {
                    let Some(trade) = self.trade(account, position_id).await? else {
                        // The entry was never seen; there is no symbol or side
                        // to invent a trade from.
                        continue;
                    };
                    written += self
                        .append_fill(
                            &trade.id,
                            &Fill {
                                ts: *ts,
                                kind: match reason {
                                    CloseReason::Partial => FillKind::Partial,
                                    CloseReason::Full => FillKind::Exit,
                                },
                                side: trade.side.opposite(),
                                price: *price,
                                lots: *lots,
                                gross: *gross,
                                commission: -commission,
                                swap: -swap,
                                costs_unknown: *costs_unknown,
                                entry_time_unknown: false,
                            },
                            &trade.symbol,
                        )
                        .await?;
                }
                BrokerEvent::Cancelled { order_id, ts } => {
                    written += self
                        .record_broker_event(account, "cancelled", order_id, "", *ts)
                        .await?;
                }
                BrokerEvent::Rejected {
                    idempotency_key,
                    reason,
                    ts,
                } => {
                    written += self
                        .record_broker_event(account, "rejected", idempotency_key, reason, *ts)
                        .await?;
                }
                BrokerEvent::Disconnected { reason, ts, .. } => {
                    written += self
                        .record_broker_event(account, "disconnected", "", reason, *ts)
                        .await?;
                }
                _ => {}
            }
        }
        Ok(written)
    }

    /// 72.1: persist events that are not fills. They used to vanish on the
    /// transient stream; an idempotency key makes a replay harmless.
    async fn record_broker_event(
        &self,
        account: &str,
        kind: &str,
        key: &str,
        reason: &str,
        ts: i64,
    ) -> Result<usize, String> {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM broker_events WHERE account_id = ? AND kind = ? \
             AND idempotency_key = ? AND reason = ? AND ts = ?",
        )
        .bind(account)
        .bind(kind)
        .bind(key)
        .bind(reason)
        .bind(ts)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        if exists > 0 {
            return Ok(0);
        }
        sqlx::query(
            "INSERT INTO broker_events (account_id, kind, idempotency_key, reason, ts, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(account)
        .bind(kind)
        .bind(key)
        .bind(reason)
        .bind(ts)
        .bind(now_seconds())
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(1)
    }

    /// Backfill and reconciliation. Deals come from the venue, so their gross
    /// is trusted over tick arithmetic.
    pub async fn sync(&self, account: &str, deals: &[Deal]) -> Result<usize, String> {
        let mut written = 0;
        for deal in deals {
            let trade = match self.trade(account, &deal.position_id).await? {
                Some(trade) => trade,
                None => {
                    self.open_trade(account, &deal.position_id, &deal.symbol, deal.side, deal.ts)
                        .await?
                }
            };
            written += self
                .append_fill(
                    &trade.id,
                    &Fill {
                        ts: deal.ts,
                        kind: deal.kind,
                        side: deal.side,
                        price: deal.price,
                        lots: deal.lots,
                        gross: deal.gross,
                        // `Deal` states costs as positive money out;
                        // `Fill` states them as negative money in `net`.
                        commission: -deal.commission,
                        swap: -deal.swap,
                        costs_unknown: false,
                        entry_time_unknown: false,
                    },
                    &trade.symbol,
                )
                .await?;
        }
        Ok(written)
    }

    /// The owner of an account row, for stamping new journal rows (69.3).
    async fn account_user(&self, account: Option<&str>) -> Option<i64> {
        let account = account?;
        sqlx::query_scalar::<_, Option<i64>>("SELECT user_id FROM accounts WHERE id = ?")
            .bind(account)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .flatten()
    }

    /// The owner of a trade row.
    async fn trade_user(&self, trade_id: &str) -> Option<i64> {
        sqlx::query_scalar::<_, Option<i64>>("SELECT user_id FROM trades WHERE id = ?")
            .bind(trade_id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .flatten()
    }

    /// The trade row behind one broker position.
    async fn trade(&self, account: &str, external_ref: &str) -> Result<Option<TradeRow>, String> {
        let row = sqlx::query(
            "SELECT id, symbol, side FROM trades WHERE account_id = ? AND external_ref = ?",
        )
        .bind(account)
        .bind(external_ref)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        row.map(|row| {
            let side: String = row.get(2);
            Ok(TradeRow {
                id: row.get(0),
                symbol: row.get(1),
                side: if side == "sell" {
                    Side::Sell
                } else {
                    Side::Buy
                },
            })
        })
        .transpose()
    }

    async fn open_trade(
        &self,
        account: &str,
        external_ref: &str,
        symbol: &str,
        side: Side,
        ts: i64,
    ) -> Result<TradeRow, String> {
        let spec = self.spec(symbol)?;
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        let now = now_seconds();
        let account_row: Option<(String, Option<i64>)> =
            sqlx::query_as("SELECT platform, user_id FROM accounts WHERE id = ?")
                .bind(account)
                .fetch_optional(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
        let user_id = match &account_row {
            Some((_, Some(user_id))) => Some(*user_id),
            _ => match crate::users::resolve_owner_id(&self.pool).await {
                Some(user_id) => Some(user_id),
                None => self.account_user(Some(account)).await,
            },
        };
        let source = if account_row
            .as_ref()
            .is_some_and(|(platform, _)| platform == "paper")
        {
            "paper"
        } else {
            "broker"
        };
        let replay_session: Option<String> = sqlx::query_scalar(
            "SELECT id FROM replay_sessions WHERE account_id = ? AND status = 'active'              ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(account)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let mut tx = self.pool.begin().await.map_err(|error| error.to_string())?;
        let inserted = sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, status, \
             tick_size, lots_total, entry_avg, gross, commission, swap, net, source, \
             created_at, updated_at, user_id) \
             VALUES (?, ?, ?, ?, ?, ?, 'open', ?, 0, 0, 0, 0, 0, 0, ?, ?, ?, ?) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(account)
        .bind(external_ref)
        .bind(symbol)
        .bind(match side {
            Side::Buy => "buy",
            Side::Sell => "sell",
        })
        .bind(ts)
        .bind(spec.tick_size.to_string())
        .bind(source)
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?
        .rows_affected();
        if inserted > 0 {
            if let Some(user_id) = user_id {
                crate::links::insert_on(
                    &mut tx, user_id, "account", account, "trade", &id, "trade", "engine",
                )
                .await
                .map_err(|error| error.to_string())?;
            }
            if let Some(session) = replay_session.as_deref() {
                sqlx::query(
                    "INSERT OR IGNORE INTO replay_session_trades (session_id, trade_id)                      VALUES (?, ?)",
                )
                .bind(session)
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(|error| error.to_string())?;
                if let Some(user_id) = user_id {
                    crate::links::insert_on(
                        &mut tx, user_id, "session", session, "trade", &id, "trade", "engine",
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                }
            }
        }
        tx.commit().await.map_err(|error| error.to_string())?;
        // Another caller may have won the insert; the row is what matters.
        let row = self
            .trade(account, external_ref)
            .await?
            .ok_or_else(|| "the trade row vanished after insert".to_owned())?;
        // 42.7: frozen at entry; a failure here must not lose the trade.
        if let Err(error) = self.freeze_view_state(&row.id, symbol, user_id).await {
            tracing::warn!(%error, "view state capture");
        }
        self.notify_capture(&row.id, "entry").await;
        Ok(row)
    }

    /// 78.2: copy the protective levels of the filled order/position onto its
    /// trade row, then rebuild so risk and R are derived from the stop.
    pub async fn set_protection(
        &self,
        account: &str,
        external_ref: &str,
        stop: Option<f64>,
        take: Option<f64>,
    ) -> Result<(), String> {
        let Some(trade) = self.trade(account, external_ref).await? else {
            return Ok(());
        };
        let spec = self.spec(&trade.symbol)?;
        let ticks = |price: Option<f64>| price.map(|price| (price / spec.tick_size).round() as i64);
        sqlx::query(
            "UPDATE trades SET initial_stop = COALESCE(initial_stop, ?), \
             initial_take = COALESCE(initial_take, ?), updated_at = ? WHERE id = ?",
        )
        .bind(ticks(stop))
        .bind(ticks(take))
        .bind(now_seconds())
        .bind(&trade.id)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        self.rebuild(&trade.id, &trade.symbol).await
    }

    /// Insert one execution unless this `(trade, ts, kind)` is already stored,
    /// then rebuild the trade. Returns 1 when something was written.
    async fn append_fill(
        &self,
        trade_id: &str,
        fill: &Fill,
        symbol: &str,
    ) -> Result<usize, String> {
        let spec = self.spec(symbol)?;
        let ticks = (fill.price / spec.tick_size).round() as i64;
        let user_id = self.trade_user(trade_id).await;
        let inserted = sqlx::query(
            "INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots, gross, \
             commission, swap, costs_unknown, entry_time_unknown, user_id) \
             SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? \
             WHERE NOT EXISTS (SELECT 1 FROM trade_fills WHERE trade_id = ? AND ts = ? \
             AND kind = ?)",
        )
        .bind(trade_id)
        .bind(fill.ts)
        .bind(fill_kind_text(fill.kind))
        .bind(match fill.side {
            Side::Buy => "buy",
            Side::Sell => "sell",
        })
        .bind(ticks)
        .bind(fill.lots)
        .bind(fill.gross.unwrap_or(0.0))
        .bind(fill.commission)
        .bind(fill.swap)
        .bind(i64::from(fill.costs_unknown))
        .bind(i64::from(fill.entry_time_unknown))
        .bind(user_id)
        .bind(trade_id)
        .bind(fill.ts)
        .bind(fill_kind_text(fill.kind))
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?
        .rows_affected() as usize;
        if inserted == 0 {
            return Ok(0);
        }
        self.rebuild(trade_id, symbol).await?;
        // Context is derived, so a failure here must not undo the fill.
        if let Err(error) = self.refresh_trade(trade_id, None).await {
            tracing::warn!(%error, "trade context refresh");
        }
        if matches!(fill.kind, FillKind::Exit | FillKind::Partial) {
            let status: Option<String> =
                sqlx::query_scalar("SELECT status FROM trades WHERE id = ?")
                    .bind(trade_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|error| error.to_string())?;
            if status.as_deref() == Some("closed") {
                self.notify_capture(trade_id, "exit").await;
            }
        }
        Ok(1)
    }

    async fn rebuild(&self, trade_id: &str, symbol: &str) -> Result<(), String> {
        let spec = self.spec(symbol)?;
        let rows = sqlx::query(
            "SELECT ts, kind, side, price, lots, gross, commission, swap, costs_unknown, \
             entry_time_unknown FROM trade_fills WHERE trade_id = ? ORDER BY ts, id",
        )
        .bind(trade_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let mut fills = Vec::with_capacity(rows.len());
        for row in rows {
            let kind: String = row.get(1);
            let side: String = row.get(2);
            let ticks: i64 = row.get(3);
            let gross: f64 = row.get(5);
            fills.push(Fill {
                ts: row.get(0),
                kind: match kind.as_str() {
                    "entry" => FillKind::Entry,
                    "add" => FillKind::Add,
                    "partial" => FillKind::Partial,
                    _ => FillKind::Exit,
                },
                side: if side == "sell" {
                    Side::Sell
                } else {
                    Side::Buy
                },
                price: ticks as f64 * spec.tick_size,
                lots: row.get(4),
                gross: (gross != 0.0).then_some(gross),
                commission: row.get(6),
                swap: row.get(7),
                costs_unknown: row.get::<i64, _>(8) != 0,
                entry_time_unknown: row.get::<i64, _>(9) != 0,
            });
        }
        let stop: Option<i64> = sqlx::query_scalar("SELECT initial_stop FROM trades WHERE id = ?")
            .bind(trade_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        let built = build_trade(
            &fills,
            spec,
            stop.map(|ticks| ticks as f64 * spec.tick_size),
        )?;
        sqlx::query(
            "UPDATE trades SET opened_at = ?, closed_at = ?, status = ?, lots_total = ?, \
             entry_avg = ?, exit_avg = ?, gross = ?, commission = ?, swap = ?, net = ?, \
             risk_amount = ?, r_multiple = ?, costs_unknown = ?, entry_time_unknown = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(built.opened_at)
        .bind(built.closed_at)
        .bind(match built.status {
            oc_core::journal::TradeStatus::Open => "open",
            oc_core::journal::TradeStatus::Closed => "closed",
        })
        .bind(built.lots_total)
        .bind((built.entry_avg / spec.tick_size).round() as i64)
        .bind(
            built
                .exit_avg
                .map(|avg| (avg / spec.tick_size).round() as i64),
        )
        .bind(built.gross)
        .bind(built.commission)
        .bind(built.swap)
        .bind(built.net)
        .bind(built.risk_amount)
        .bind(built.r_multiple)
        .bind(i64::from(built.costs_unknown))
        .bind(i64::from(built.entry_time_unknown))
        .bind(now_seconds())
        .bind(trade_id)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(())
    }
}

struct TradeRow {
    id: String,
    symbol: String,
    side: Side,
}

/// A hand-written trade (42.3). The spec travels with it because the journal
/// API has no venue list of its own; the UI copies the three numbers from
/// `/api/symbols`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualTrade {
    #[serde(default)]
    pub account_id: Option<String>,
    pub symbol: String,
    pub tick_size: f64,
    pub tick_value: f64,
    #[serde(default = "one")]
    pub contract_size: f64,
    pub fills: Vec<Fill>,
    #[serde(default)]
    pub initial_stop: Option<f64>,
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// 69.3: set by the handler/dispatcher, never by the client body.
    #[serde(skip)]
    pub user_id: Option<i64>,
}

fn one() -> f64 {
    1.0
}

impl ManualTrade {
    fn spec(&self) -> SymbolSpec {
        SymbolSpec {
            tick_size: self.tick_size,
            tick_value: self.tick_value,
            contract_size: self.contract_size,
            swap: None,
        }
    }
}

impl JournalService {
    /// Insert a trade the owner typed in. `build_trade` runs first, so a
    /// malformed fill set is refused before anything is written.
    pub async fn add_manual(&self, input: &ManualTrade) -> Result<String, String> {
        let spec = input.spec();
        if input.symbol.trim().is_empty() {
            return Err("a trade needs a symbol".to_owned());
        }
        if !spec.tick_size.is_finite()
            || !spec.tick_value.is_finite()
            || !spec.contract_size.is_finite()
            || spec.tick_size <= 0.0
            || spec.tick_value <= 0.0
            || spec.contract_size <= 0.0
        {
            return Err(
                "the symbol needs a positive finite tick size, tick value and contract size"
                    .to_owned(),
            );
        }
        if input
            .initial_stop
            .is_some_and(|stop| !stop.is_finite() || stop <= 0.0)
        {
            return Err("the initial stop must be a positive finite price".to_owned());
        }
        for fill in &input.fills {
            let finite = |value: f64| value.is_finite();
            if !finite(fill.price)
                || fill.price <= 0.0
                || !finite(fill.lots)
                || fill.lots <= 0.0
                || !finite(fill.commission)
                || !finite(fill.swap)
                || fill.gross.is_some_and(|gross| !finite(gross))
            {
                return Err(
                    "every fill needs a positive finite price and lots and finite costs".to_owned(),
                );
            }
        }
        let built = build_trade(&input.fills, &spec, input.initial_stop)?;
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        let now = now_seconds();
        // 69.3: the handler stamps the acting user; an account row or the
        // configured owner covers the server-side callers (MCP, tests).
        let user_id = match input.user_id {
            Some(id) => Some(id),
            None => match self.account_user(input.account_id.as_deref()).await {
                Some(id) => Some(id),
                None => crate::users::resolve_owner_id(&self.pool).await,
            },
        };
        let mut tx = self.pool.begin().await.map_err(|error| error.to_string())?;
        sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, \
             closed_at, status, tick_size, lots_total, entry_avg, exit_avg, initial_stop, \
             risk_amount, gross, commission, swap, net, r_multiple, entry_time_unknown, \
             setup, source, created_at, updated_at, user_id) \
             VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
             'manual', ?, ?, ?)",
        )
        .bind(&id)
        .bind(&input.account_id)
        .bind(&input.symbol)
        .bind(side_text(built.side))
        .bind(built.opened_at)
        .bind(built.closed_at)
        .bind(status_text(built.status))
        .bind(spec.tick_size.to_string())
        .bind(built.lots_total)
        .bind((built.entry_avg / spec.tick_size).round() as i64)
        .bind(
            built
                .exit_avg
                .map(|avg| (avg / spec.tick_size).round() as i64),
        )
        .bind(
            input
                .initial_stop
                .map(|stop| (stop / spec.tick_size).round() as i64),
        )
        .bind(built.risk_amount)
        .bind(built.gross)
        .bind(built.commission)
        .bind(built.swap)
        .bind(built.net)
        .bind(built.r_multiple)
        .bind(i64::from(built.entry_time_unknown))
        .bind(&input.setup)
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;

        for fill in &input.fills {
            sqlx::query(
                "INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots, gross, \
                 commission, swap, entry_time_unknown, user_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(fill.ts)
            .bind(fill_kind_text(fill.kind))
            .bind(side_text(fill.side))
            .bind((fill.price / spec.tick_size).round() as i64)
            .bind(fill.lots)
            .bind(fill.gross.unwrap_or(0.0))
            .bind(fill.commission)
            .bind(fill.swap)
            .bind(i64::from(fill.entry_time_unknown))
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
        }
        self.set_tags_on(&mut tx, &id, &input.tags, user_id).await?;
        if let (Some(account), Some(user_id)) = (input.account_id.as_deref(), user_id) {
            crate::links::insert_on(
                &mut tx, user_id, "account", account, "trade", &id, "trade", "owner",
            )
            .await
            .map_err(|error| error.to_string())?;
        }
        tx.commit().await.map_err(|error| error.to_string())?;
        if let Err(error) = self.freeze_view_state(&id, &input.symbol, user_id).await {
            tracing::warn!(%error, "view state capture");
        }
        self.notify_capture(&id, "entry").await;
        if built.closed_at.is_some() {
            self.notify_capture(&id, "exit").await;
        }
        if let Err(error) = self.refresh_trade(&id, None).await {
            tracing::warn!(%error, "trade context refresh");
        }
        Ok(id)
    }

    /// Recompute every trade of an archive symbol that is open or waiting for
    /// a hole to be filled. `archive_symbol` is `source:symbol`.
    pub async fn refresh_symbol(&self, archive_symbol: &str) -> Result<usize, String> {
        let (source, symbol) = match archive_symbol.split_once(':') {
            Some((source, symbol)) => (Some(source), symbol),
            None => (None, archive_symbol),
        };
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM trades WHERE symbol = ? AND close_time_unknown = 0 \
             AND entry_time_unknown = 0 AND (status = 'open' OR pending_context = 1)",
        )
        .bind(symbol)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        for id in &ids {
            self.refresh_trade(id, source).await?;
        }
        Ok(ids.len())
    }

    /// MAE/MFE from the archive M1 bars, the session by 38.1 at entry and the
    /// weekday in the account's timezone. A hole touching the trade leaves the
    /// excursions absent and the trade pending, never zero.
    pub async fn refresh_trade(&self, trade_id: &str, source: Option<&str>) -> Result<(), String> {
        let row = sqlx::query(
            "SELECT symbol, side, opened_at, closed_at, tick_size, entry_avg, account_id, \
             close_time_unknown, entry_time_unknown FROM trades WHERE id = ?",
        )
        .bind(trade_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let Some(row) = row else {
            return Ok(());
        };
        let symbol: String = row.get(0);
        let side: String = row.get(1);
        let opened_at: i64 = row.get(2);
        let closed_at: Option<i64> = row.get(3);
        let tick: f64 = row
            .get::<String, _>(4)
            .parse()
            .ok()
            .filter(|tick: &f64| tick.is_finite() && *tick > 0.0)
            .ok_or_else(|| "the trade has an invalid tick size".to_owned())?;
        let account_id: Option<String> = row.get(6);
        // A closed trade imported without a close time, or a trade whose entry
        // time is unknown, has no window to scan; MAE/MFE stay absent instead
        // of being computed over zero seconds or a guessed start.
        if (closed_at.is_none() && row.get::<i64, _>(7) != 0) || row.get::<i64, _>(8) != 0 {
            return Ok(());
        }
        let from = opened_at;
        let to = closed_at.unwrap_or_else(now_seconds).max(from + 60);

        let resolved: Option<String> = match source {
            Some(source) => Some(source.to_owned()),
            None => {
                // `archive_ranges`, not `archive_candles`: the range table holds
                // one row per symbol and day range, while a symbol lookup on the
                // candle table has no index to use (`source` leads the primary
                // key) and scanned 6 M rows — 123 s on the box, holding the one
                // write connection and timing out every other request (49.1).
                sqlx::query_scalar("SELECT source FROM archive_ranges WHERE symbol = ? LIMIT 1")
                    .bind(&symbol)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|error| error.to_string())?
            }
        };

        let (mae, mfe, pending) = match resolved.as_deref() {
            None => (None, None, true),
            Some(source) => {
                let archive = Archive::new(self.pool.clone());
                let holes = archive
                    .gaps(source, &symbol, Some(from), Some(to))
                    .await
                    .map_err(|error| error.to_string())?;
                if !holes.is_empty() {
                    (None, None, true)
                } else {
                    let bars = archive
                        .read(source, &symbol, from, to, Timeframe::M1)
                        .await
                        .map_err(|error| error.to_string())?;
                    let pairs: Vec<(f64, f64)> =
                        bars.iter().map(|bar| (bar.high, bar.low)).collect();
                    match excursions(
                        if side == "sell" {
                            Side::Sell
                        } else {
                            Side::Buy
                        },
                        &pairs,
                    ) {
                        None => (None, None, true),
                        Some(extreme) => (
                            Some((extreme.mae / tick).round() as i64),
                            Some((extreme.mfe / tick).round() as i64),
                            false,
                        ),
                    }
                }
            }
        };

        let session = self
            .sessions
            .list()
            .iter()
            .find(|session| session.contains(opened_at))
            .map(|session| session.id.clone());

        let timezone: Option<String> = match &account_id {
            Some(account) => sqlx::query_scalar("SELECT timezone FROM accounts WHERE id = ?")
                .bind(account)
                .fetch_optional(&self.pool)
                .await
                .map_err(|error| error.to_string())?,
            None => None,
        };
        let weekday =
            oc_core::sessions::weekday_in(timezone.as_deref().unwrap_or("UTC"), opened_at);

        sqlx::query(
            "UPDATE trades SET mae = ?, mfe = ?, session = ?, weekday = ?, pending_context = ? \
             WHERE id = ?",
        )
        .bind(mae)
        .bind(mfe)
        .bind(session)
        .bind(weekday)
        .bind(i64::from(pending))
        .bind(trade_id)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub(crate) async fn set_tags(&self, trade_id: &str, names: &[String]) -> Result<(), String> {
        let user_id = self.trade_user(trade_id).await;
        let mut tx = self.pool.begin().await.map_err(|error| error.to_string())?;
        self.set_tags_on(&mut tx, trade_id, names, user_id).await?;
        tx.commit().await.map_err(|error| error.to_string())
    }

    async fn set_tags_on(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        trade_id: &str,
        names: &[String],
        user_id: Option<i64>,
    ) -> Result<(), String> {
        sqlx::query("DELETE FROM trade_tags WHERE trade_id = ?")
            .bind(trade_id)
            .execute(&mut **tx)
            .await
            .map_err(|error| error.to_string())?;
        for name in names {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let existing: Option<String> = match user_id {
                Some(user_id) => {
                    sqlx::query_scalar("SELECT id FROM tags WHERE name = ? AND user_id = ?")
                        .bind(name)
                        .bind(user_id)
                        .fetch_optional(&mut **tx)
                        .await
                        .map_err(|error| error.to_string())?
                }
                None => sqlx::query_scalar("SELECT id FROM tags WHERE name = ?")
                    .bind(name)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(|error| error.to_string())?,
            };
            let tag_id = match existing {
                Some(id) => id,
                None => {
                    let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                        .fetch_one(&mut **tx)
                        .await
                        .map_err(|error| error.to_string())?;
                    sqlx::query(
                        "INSERT INTO tags (id, name, user_id) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
                    )
                    .bind(&id)
                    .bind(name)
                    .bind(user_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(|error| error.to_string())?;
                    id
                }
            };
            sqlx::query("INSERT OR IGNORE INTO trade_tags (trade_id, tag_id) VALUES (?, ?)")
                .bind(trade_id)
                .bind(&tag_id)
                .execute(&mut **tx)
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use oc_core::broker::{BrokerAdapter, OrderIntent, OrderType, PaperBroker, PartClose};

    use super::*;
    use crate::db;

    const EURUSD: SymbolSpec = SymbolSpec {
        tick_size: 0.0001,
        tick_value: 10.0,
        contract_size: 100_000.0,
        swap: None,
    };

    fn intent(side: Side, lots: f64) -> OrderIntent {
        OrderIntent {
            symbol: "EURUSD".to_owned(),
            side,
            kind: OrderType::Market,
            lots,
            price: None,
            stop: None,
            take: None,
        }
    }

    async fn service() -> JournalService {
        let pool = db::open_memory().await.expect("memory db");
        let mut service = JournalService::new(pool);
        service.set_spec("EURUSD", EURUSD);
        service
    }

    /// Open 1.0, add 0.5, take 0.4 off, close the rest, then a second trade
    /// stopped out. Returns the broker so its deals can be replayed.
    fn script() -> PaperBroker {
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        broker.set_symbol_spec("EURUSD", EURUSD);

        broker.set_time(1_000);
        broker.on_tick("EURUSD", 1.1000, 1.1002);
        broker
            .place("demo", &intent(Side::Buy, 1.0), "j-1")
            .expect("entry");

        broker.set_time(1_060);
        broker.on_tick("EURUSD", 1.1004, 1.1005);
        broker
            .place("demo", &intent(Side::Buy, 0.5), "j-2")
            .expect("add");

        broker.set_time(1_120);
        broker.on_tick("EURUSD", 1.1010, 1.1012);
        let position = broker.positions("demo")[0].clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position.id.clone(),
                    lots: 0.4,
                },
            )
            .expect("partial close");

        broker.set_time(1_180);
        broker.on_tick("EURUSD", 1.0995, 1.0997);
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position.id,
                    lots: 1.1,
                },
            )
            .expect("full close");

        // A second trade, stopped out.
        broker.set_time(2_000);
        broker.on_tick("EURUSD", 1.0999, 1.1000);
        broker
            .place("demo", &intent(Side::Buy, 0.5), "j-3")
            .expect("entry");
        broker.set_time(2_100);
        broker.on_tick("EURUSD", 1.0950, 1.0952);
        let stopped = broker.positions("demo")[0].clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: stopped.id,
                    lots: 0.5,
                },
            )
            .expect("stop hit");
        broker
    }

    type TradeRow = (String, f64, i64, Option<i64>, f64, i64, Option<i64>, String);

    async fn rows(service: &JournalService) -> Vec<TradeRow> {
        sqlx::query_as(
            "SELECT status, lots_total, entry_avg, exit_avg, net, opened_at, closed_at, side \
             FROM trades ORDER BY opened_at",
        )
        .fetch_all(&service.pool)
        .await
        .expect("rows")
    }

    async fn fills(service: &JournalService) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM trade_fills")
            .fetch_one(&service.pool)
            .await
            .expect("count")
    }

    /// 70.17: a fill whose costs the venue never stated marks the trade, and
    /// the wrong number is not passed off as a free execution.
    #[tokio::test]
    async fn unknown_costs_are_stored_on_the_trade() {
        let service = service().await;
        let events = [
            BrokerEvent::Filled {
                order_id: "u-1".to_owned(),
                position_id: Some("p-1".to_owned()),
                symbol: "EURUSD".to_owned(),
                side: Side::Buy,
                price: 1.1000,
                lots: 1.0,
                commission: 0.0,
                swap: 0.0,
                costs_unknown: false,
                entry_time_unknown: false,
                ts: 1_000,
            },
            BrokerEvent::Closed {
                position_id: "p-1".to_owned(),
                price: 1.1100,
                lots: 1.0,
                reason: CloseReason::Full,
                gross: None,
                commission: 0.0,
                swap: 0.0,
                costs_unknown: true,
                ts: 1_100,
            },
        ];
        assert_eq!(service.ingest_events("demo", &events).await.unwrap(), 2);
        let flag: i64 = sqlx::query_scalar("SELECT costs_unknown FROM trades")
            .fetch_one(&service.pool)
            .await
            .expect("flag");
        assert_eq!(flag, 1);
    }

    /// The broker books the commission against the balance, so the trade's
    /// `net` must include it too — else the journal reports a profit the
    /// account never had.
    #[tokio::test]
    async fn a_paper_commission_lands_in_the_trade_net() {
        async fn net_of(costs: oc_core::broker::CostModel) -> f64 {
            let service = service().await;
            let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
            broker.set_symbol_spec("EURUSD", EURUSD);
            broker.set_costs(costs);
            broker.on_tick("EURUSD", 1.1000, 1.1000);
            broker.place("demo", &intent(Side::Buy, 1.0), "c").unwrap();
            let position = broker.positions("demo")[0].id.clone();
            broker
                .close(
                    "demo",
                    &PartClose {
                        position_id: position,
                        lots: 1.0,
                    },
                )
                .unwrap();
            service
                .ingest_events("demo", &broker.events())
                .await
                .unwrap();
            sqlx::query_scalar("SELECT net FROM trades")
                .fetch_one(&service.pool)
                .await
                .expect("one trade")
        }

        let free = net_of(oc_core::broker::CostModel::default()).await;
        let costed = net_of(oc_core::broker::CostModel {
            commission_per_lot: 7.0,
            ..Default::default()
        })
        .await;
        // A round turn: the commission is charged on the entry and on the
        // exit, so `net` falls by twice the per-lot rate.
        assert!((free - costed - 14.0).abs() < 1e-9, "{free} vs {costed}");
    }

    /// 70.3: the broker charges financing on a close, so the trade's `net`
    /// must carry it. The event used to carry the commission and not the
    /// swap, and the journal wrote a zero, so every overnight charge vanished
    /// from the trade and from the daily-loss cap that sums `net`.
    #[tokio::test]
    async fn a_paper_swap_lands_in_the_trade_net() {
        /// The `net` of one round turn held for three nights, and the swap the
        /// broker charged on the closing deal.
        async fn net_of(swap_long: f64) -> (f64, f64) {
            let service = service().await;
            let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
            broker.set_symbol_spec("EURUSD", EURUSD);
            broker.set_costs(oc_core::broker::CostModel {
                swap_long,
                ..Default::default()
            });
            broker.set_time(1_717_000_000);
            broker.on_tick("EURUSD", 1.1000, 1.1000);
            broker.place("demo", &intent(Side::Buy, 1.0), "c").unwrap();
            let position = broker.positions("demo")[0].id.clone();
            broker.set_time(1_717_000_000 + 3 * 86_400);
            broker.on_tick("EURUSD", 1.1000, 1.1000);
            broker
                .close(
                    "demo",
                    &PartClose {
                        position_id: position,
                        lots: 1.0,
                    },
                )
                .unwrap();
            let charged = broker
                .deals("demo", 0)
                .iter()
                .map(|deal| deal.swap)
                .sum::<f64>();
            service
                .ingest_events("demo", &broker.events())
                .await
                .unwrap();
            let net = sqlx::query_scalar("SELECT net FROM trades")
                .fetch_one(&service.pool)
                .await
                .expect("one trade");
            (net, charged)
        }

        let (free, no_charge) = net_of(0.0).await;
        let (charged, swap) = net_of(5.0).await;
        assert_eq!(no_charge, 0.0);
        assert!(swap > 0.0, "the broker charged {swap}");
        // The journal's `net` loses exactly the money the balance paid.
        assert!(
            (free - charged - swap).abs() < 1e-9,
            "{free} {charged} {swap}"
        );
    }

    #[tokio::test]
    async fn one_paper_trade_builds_and_a_replay_changes_nothing() {
        let service = service().await;
        let mut broker = script();
        let events = broker.events();
        assert_eq!(service.ingest_events("demo", &events).await.unwrap(), 6);

        let trades = rows(&service).await;
        assert_eq!(trades.len(), 2, "two positions, two trades");
        let (status, lots, entry, exit, net, opened, closed, side) = &trades[0];
        assert_eq!(status, "closed");
        assert!((lots - 1.5).abs() < 1e-9);
        assert_eq!(*entry, 11_003, "average entry in ticks");
        assert_eq!(*exit, Some(10_999), "average exit in ticks");
        assert!((net + 60.0).abs() < 1e-9, "28 - 88");
        assert_eq!((*opened, *closed), (1_000, Some(1_180)));
        assert_eq!(side, "buy");

        let (status, lots, entry, exit, net, _, _, _) = &trades[1];
        assert_eq!(status, "closed");
        assert!((lots - 0.5).abs() < 1e-9);
        assert_eq!(*entry, 11_000);
        assert_eq!(*exit, Some(10_950));
        assert!((net + 250.0).abs() < 1e-9);

        // The same events again, then the venue's deals on top: no new fill.
        assert_eq!(service.ingest_events("demo", &events).await.unwrap(), 0);
        let deals = broker.deals("demo", 0);
        assert_eq!(service.sync("demo", &deals).await.unwrap(), 0);
        assert_eq!(fills(&service).await, 6);
        assert_eq!(rows(&service).await.len(), 2);
    }

    #[tokio::test]
    async fn a_deal_that_arrives_late_updates_the_trade() {
        let service = service().await;
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        broker.set_symbol_spec("EURUSD", EURUSD);
        broker.set_time(1_000);
        broker.on_tick("EURUSD", 1.1000, 1.1002);
        broker
            .place("demo", &intent(Side::Buy, 1.0), "late")
            .expect("entry");

        // The first sync only knows the entry.
        let entry_only = broker.deals("demo", 0);
        assert_eq!(service.sync("demo", &entry_only).await.unwrap(), 1);
        let trades = rows(&service).await;
        assert_eq!(trades[0].0, "open");
        assert_eq!(trades[0].6, None);

        // The close lands later; the next sync brings it and closes the trade.
        broker.set_time(1_500);
        broker.on_tick("EURUSD", 1.1050, 1.1052);
        let position = broker.positions("demo")[0].clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position.id,
                    lots: 1.0,
                },
            )
            .expect("close");
        let all = broker.deals("demo", 0);
        assert_eq!(service.sync("demo", &all).await.unwrap(), 1);
        let trades = rows(&service).await;
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].0, "closed");
        assert_eq!(trades[0].3, Some(11_050));
        assert_eq!(trades[0].5, 1_000);
        assert_eq!(trades[0].6, Some(1_500));
        assert_eq!(fills(&service).await, 2);
    }
}

#[cfg(test)]
mod context_tests {
    use oc_core::broker::Side;

    use super::*;
    use crate::db;

    const TICK: f64 = 0.0001;
    const TICK_VALUE: f64 = 10.0;

    async fn service() -> JournalService {
        let mut service = JournalService::new(db::open_memory().await.expect("db"));
        service.set_spec(
            "EURUSD",
            SymbolSpec {
                tick_size: TICK,
                tick_value: TICK_VALUE,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        service
    }

    /// One buy: entry 1.1000 at 120, stop 1.0980 (20 ticks, 200 money), closed
    /// at 600. The bars below dip 30 ticks and peak 45 ticks from the entry.
    async fn buy(service: &JournalService) -> String {
        let id = "trade-1";
        sqlx::query(
            "INSERT INTO trades (id, symbol, side, opened_at, closed_at, status, tick_size, \
             lots_total, entry_avg, initial_stop, risk_amount, gross, commission, swap, net, \
             source, created_at, updated_at) \
             VALUES (?, 'EURUSD', 'buy', 120, 600, 'closed', '0.0001', 1.0, 11000, 10980, \
             200.0, 0, 0, 0, 0, 'manual', 1, 1)",
        )
        .bind(id)
        .execute(&service.pool)
        .await
        .expect("trade");
        let bars = [
            (60, 11_030, 10_990),
            (120, 11_020, 10_970),
            (180, 11_045, 11_000),
            (240, 11_010, 10_995),
            (300, 11_040, 10_980),
            (360, 11_020, 10_990),
        ];
        for (ts, high, low) in bars {
            sqlx::query(
                "INSERT INTO archive_candles (source, symbol, ts, open, high, low, close, \
                 volume, tick_size) VALUES ('oanda', 'EURUSD', ?, ?, ?, ?, ?, 0, '0.0001')",
            )
            .bind(ts)
            .bind(low)
            .bind(high)
            .bind(low)
            .bind(high)
            .execute(&service.pool)
            .await
            .expect("bar");
        }
        sqlx::query(
            "INSERT INTO archive_ranges (source, symbol, from_ts, to_ts) \
             VALUES ('oanda', 'EURUSD', 0, 600)",
        )
        .execute(&service.pool)
        .await
        .expect("range");
        id.to_owned()
    }

    type Context = (Option<i64>, Option<i64>, Option<String>, Option<i64>, i64);

    async fn context(service: &JournalService, id: &str) -> Context {
        sqlx::query_as(
            "SELECT mae, mfe, session, weekday, pending_context FROM trades WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&service.pool)
        .await
        .expect("context")
    }

    #[tokio::test]
    async fn a_closed_trade_gets_its_excursions_session_and_weekday() {
        let service = service().await;
        let id = buy(&service).await;
        service.refresh_trade(&id, None).await.expect("context");
        let (mae, mfe, session, weekday, pending) = context(&service, &id).await;
        assert_eq!(mae, Some(10_970), "30 ticks against the long");
        assert_eq!(mfe, Some(11_045), "45 ticks for the long");
        assert_eq!(pending, 0);
        // 1970-01-01T00:02:00Z is a Thursday, inside the Asian session.
        assert_eq!(weekday, Some(3));
        assert_eq!(session.as_deref(), Some("asia"));
    }

    /// 5058134: the source is a row in `archive_ranges`; a symbol lookup over
    /// the candle table has no index and scanned 6 M rows on the box. A decoy
    /// candle row under another source would win that scan and find no bars.
    #[tokio::test]
    async fn the_source_comes_from_the_range_table_not_a_candle_scan() {
        let service = service().await;
        let id = buy(&service).await;
        sqlx::query(
            "INSERT INTO archive_candles (source, symbol, ts, open, high, low, close, volume, \
             tick_size) VALUES ('aaa', 'EURUSD', 60, 11000, 11000, 11000, 11000, 0, '0.0001')",
        )
        .execute(&service.pool)
        .await
        .expect("decoy bar");

        service.refresh_trade(&id, None).await.expect("context");
        let (mae, mfe, _, _, pending) = context(&service, &id).await;
        assert_eq!((mae, mfe), (Some(10_970), Some(11_045)));
        assert_eq!(pending, 0, "the range table named the bars' source");
    }

    #[tokio::test]
    async fn a_trade_in_a_gap_has_no_excursion_and_a_pending_flag() {
        let service = service().await;
        let id = buy(&service).await;
        // The archive only reaches 300; the trade lives to 600.
        sqlx::query("UPDATE archive_ranges SET to_ts = 300 WHERE symbol = 'EURUSD'")
            .execute(&service.pool)
            .await
            .expect("shrink");
        service.refresh_trade(&id, None).await.expect("context");
        let (mae, mfe, _, _, pending) = context(&service, &id).await;
        assert_eq!((mae, mfe), (None, None), "an unknown excursion is absent");
        assert_eq!(pending, 1);
    }

    #[tokio::test]
    async fn the_account_timezone_decides_the_weekday() {
        let service = service().await;
        let id = buy(&service).await;
        // 2024-01-01T02:00:00Z: Monday in UTC, Sunday 21:00 in New York.
        sqlx::query("UPDATE trades SET opened_at = 1704074400 WHERE id = ?")
            .bind(&id)
            .execute(&service.pool)
            .await
            .expect("move");
        sqlx::query(
            "INSERT INTO accounts (id, label, platform, mode, timezone, created_at) \
             VALUES ('acc', 'Acc', 'paper', 'demo', 'America/New_York', 1)",
        )
        .execute(&service.pool)
        .await
        .expect("account");
        sqlx::query("UPDATE trades SET account_id = 'acc' WHERE id = ?")
            .bind(&id)
            .execute(&service.pool)
            .await
            .expect("owner");
        service.refresh_trade(&id, None).await.expect("context");
        let (_, _, _, weekday, _) = context(&service, &id).await;
        assert_eq!(weekday, Some(6), "Sunday is 6, counted from Monday");
    }

    #[test]
    fn the_short_mirror_uses_the_same_bars() {
        assert_eq!(
            excursions(Side::Sell, &[(101.0, 99.0), (103.0, 100.0)]),
            Some(oc_core::journal::Excursion {
                mae: 103.0,
                mfe: 99.0
            })
        );
    }
}

#[cfg(test)]
mod view_state_tests {
    use super::*;
    use crate::db;

    async fn service() -> JournalService {
        let mut service = JournalService::new(db::open_memory().await.expect("db"));
        service.set_spec(
            "EURUSD",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        service
    }

    async fn put(service: &JournalService, key: &str, value: &str) {
        sqlx::query(
            "INSERT INTO kv (key, value, rev, updated_at, deleted) VALUES (?, ?, 1, 1, 0) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, deleted = 0",
        )
        .bind(key)
        .bind(value)
        .execute(&service.pool)
        .await
        .expect("kv");
    }

    async fn stored(service: &JournalService, id: &str) -> Value {
        let raw: Option<String> = sqlx::query_scalar("SELECT view_state FROM trades WHERE id = ?")
            .bind(id)
            .fetch_one(&service.pool)
            .await
            .expect("view state");
        serde_json::from_str(&raw.expect("captured")).expect("json")
    }

    #[tokio::test]
    async fn the_state_is_frozen_when_the_trade_opens() {
        let service = service().await;
        put(
            &service,
            "oc_drawings_EURUSD",
            r#"[{"id":"d1","tool":"trendLine"}]"#,
        )
        .await;
        put(
            &service,
            "oc_indicators",
            r##"[{"uid":"u1","type":"EMA","params":{"length":20},
                "style":{"line":"#fff"},"source":"edited","intervals":{"mode":"all","base":"15m"}}]"##,
        )
        .await;
        put(
            &service,
            "trader_prefs",
            r#"{"timezone":"utc","themeId":"night"}"#,
        )
        .await;

        let row = service
            .open_trade("acc", "ref-1", "EURUSD", Side::Buy, 1_000)
            .await
            .expect("open");
        let state = stored(&service, &row.id).await;
        assert_eq!(state["drawings"][0]["id"], "d1");
        assert_eq!(state["indicators"][0]["params"]["length"], 20);
        assert_eq!(state["indicators"][0]["style"]["line"], "#fff");
        assert_eq!(state["indicators"][0]["source"], "edited");
        assert_eq!(state["indicators"][0]["intervals"]["base"], "15m");
        assert_eq!(state["chartType"], "candlestick");
        assert_eq!(state["theme"], "night");
        assert_eq!(state["timezone"], "utc");
        assert_eq!(state["truncated"], Value::Null);

        // A later edit of the live drawing cannot reach the stored copy.
        put(
            &service,
            "oc_drawings_EURUSD",
            r#"[{"id":"d2","tool":"ray"}]"#,
        )
        .await;
        let later = stored(&service, &row.id).await;
        assert_eq!(later, state);
        assert_eq!(later["drawings"][0]["id"], "d1");
    }

    #[tokio::test]
    async fn chart_prefs_do_not_fall_back_to_another_users_row() {
        let service = service().await;
        sqlx::query(
            "INSERT INTO users (id, name, password_hash, created_at, disabled)              VALUES (999, 'other', '', 1, 0)",
        )
        .execute(&service.pool)
        .await
        .expect("other user");
        sqlx::query(
            "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted)              VALUES (999, 'trader_prefs:other', '{\"timezone\":\"utc\",\"themeId\":\"leak\"}', 1, 1, 0)",
        )
        .execute(&service.pool)
        .await
        .expect("other prefs");

        let state = service.view_state("EURUSD").await;
        assert_eq!(state["theme"], "");
        assert_eq!(state["timezone"], "local");
    }

    #[tokio::test]
    async fn manual_trades_refuse_non_finite_numbers_and_roll_back() {
        let service = service().await;
        let fill = |price: f64, lots: f64| Fill {
            ts: 1_000,
            kind: FillKind::Entry,
            side: Side::Buy,
            price,
            lots,
            gross: None,
            commission: 0.0,
            swap: 0.0,
            costs_unknown: false,
            entry_time_unknown: false,
        };
        let manual = |price: f64, lots: f64, tick: f64| ManualTrade {
            account_id: None,
            symbol: "EURUSD".to_owned(),
            tick_size: tick,
            tick_value: 10.0,
            contract_size: 100_000.0,
            fills: vec![fill(price, lots)],
            initial_stop: None,
            setup: None,
            tags: Vec::new(),
            user_id: None,
        };
        assert!(service
            .add_manual(&manual(f64::NAN, 1.0, 0.0001))
            .await
            .is_err());
        assert!(service
            .add_manual(&manual(1.1, f64::INFINITY, 0.0001))
            .await
            .is_err());
        assert!(service
            .add_manual(&manual(1.1, 1.0, f64::NAN))
            .await
            .is_err());
        assert!(service
            .add_manual(&manual(-1.1, 1.0, 0.0001))
            .await
            .is_err());

        // A failure while writing a fill leaves no half trade behind.
        sqlx::query(
            "CREATE TRIGGER fail_fill BEFORE INSERT ON trade_fills \
             BEGIN SELECT RAISE(ABORT, 'boom'); END",
        )
        .execute(&service.pool)
        .await
        .expect("trigger");
        assert!(service.add_manual(&manual(1.1, 1.0, 0.0001)).await.is_err());
        let trades: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trades")
            .fetch_one(&service.pool)
            .await
            .expect("count");
        assert_eq!(trades, 0, "the failed insert rolled back the trade row");
    }

    #[tokio::test]
    async fn a_state_over_256_kb_is_cut_and_flagged() {
        let service = service().await;
        let drawings: Vec<Value> = (0..4_000)
            .map(|index| {
                json!({"id": format!("d{index}"), "tool": "trendLine",
                "points": [{"time": index, "price": 1.1}, {"time": index, "price": 1.2}]})
            })
            .collect();
        let drawings = serde_json::to_string(&drawings).expect("json");
        put(&service, "oc_drawings_EURUSD", &drawings).await;
        let state = service.view_state("EURUSD").await;
        let bytes = serde_json::to_vec(&state).expect("json").len();
        assert!(bytes <= 256 * 1024, "state is {bytes} bytes");
        assert_eq!(state["truncated"], true);
        assert!(
            !state["drawings"].as_array().unwrap().is_empty(),
            "keeps the oldest first"
        );
        assert!(
            state["drawings"].as_array().unwrap().len() < 4_000,
            "the list was cut"
        );
    }
}
