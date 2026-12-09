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
    journal::{build_trade, Fill, FillKind, SymbolSpec},
};
use serde::Deserialize;
use sqlx::{Row, SqlitePool};

use crate::now_seconds;

pub struct JournalService {
    pool: SqlitePool,
    specs: HashMap<String, SymbolSpec>,
}

impl JournalService {
    pub fn new(pool: SqlitePool) -> Self {
        JournalService {
            pool,
            specs: HashMap::new(),
        }
    }

    /// The contract spec the trade is valued with. `/api/symbols` has the same
    /// three numbers; without one a deal cannot be turned into money.
    pub fn set_spec(&mut self, symbol: &str, spec: SymbolSpec) {
        self.specs.insert(symbol.to_owned(), spec);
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
                                commission: 0.0,
                                swap: 0.0,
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
                                gross: None,
                                commission: 0.0,
                                swap: 0.0,
                            },
                            &trade.symbol,
                        )
                        .await?;
                }
                _ => {}
            }
        }
        Ok(written)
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
                        commission: deal.commission,
                        swap: deal.swap,
                    },
                    &trade.symbol,
                )
                .await?;
        }
        Ok(written)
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
        sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, status, \
             tick_size, lots_total, entry_avg, gross, commission, swap, net, source, \
             created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, 'open', ?, 0, 0, 0, 0, 0, 0, 'broker', ?, ?) \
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
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        // Another caller may have won the insert; the row is what matters.
        self.trade(account, external_ref)
            .await?
            .ok_or_else(|| "the trade row vanished after insert".to_owned())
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
        let inserted = sqlx::query(
            "INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots, gross, \
             commission, swap) \
             SELECT ?, ?, ?, ?, ?, ?, ?, ?, ? \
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
        Ok(1)
    }

    async fn rebuild(&self, trade_id: &str, symbol: &str) -> Result<(), String> {
        let spec = self.spec(symbol)?;
        let rows = sqlx::query(
            "SELECT ts, kind, side, price, lots, gross, commission, swap \
             FROM trade_fills WHERE trade_id = ? ORDER BY ts, id",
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
             risk_amount = ?, r_multiple = ?, updated_at = ? WHERE id = ?",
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
        if spec.tick_size <= 0.0 || spec.tick_value <= 0.0 {
            return Err("the symbol needs a positive tick size and tick value".to_owned());
        }
        let built = build_trade(&input.fills, &spec, input.initial_stop)?;
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        let now = now_seconds();
        sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, \
             closed_at, status, tick_size, lots_total, entry_avg, exit_avg, initial_stop, \
             risk_amount, gross, commission, swap, net, r_multiple, setup, source, \
             created_at, updated_at) \
             VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
             'manual', ?, ?)",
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
        .bind(&input.setup)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;

        for fill in &input.fills {
            sqlx::query(
                "INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots, gross, \
                 commission, swap) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        }
        self.set_tags(&id, &input.tags).await?;
        Ok(id)
    }

    pub(crate) async fn set_tags(&self, trade_id: &str, names: &[String]) -> Result<(), String> {
        sqlx::query("DELETE FROM trade_tags WHERE trade_id = ?")
            .bind(trade_id)
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        for name in names {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let existing: Option<String> = sqlx::query_scalar("SELECT id FROM tags WHERE name = ?")
                .bind(name)
                .fetch_optional(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
            let tag_id = match existing {
                Some(id) => id,
                None => {
                    let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                        .fetch_one(&self.pool)
                        .await
                        .map_err(|error| error.to_string())?;
                    sqlx::query("INSERT INTO tags (id, name) VALUES (?, ?) ON CONFLICT DO NOTHING")
                        .bind(&id)
                        .bind(name)
                        .execute(&self.pool)
                        .await
                        .map_err(|error| error.to_string())?;
                    id
                }
            };
            sqlx::query("INSERT OR IGNORE INTO trade_tags (trade_id, tag_id) VALUES (?, ?)")
                .bind(trade_id)
                .bind(&tag_id)
                .execute(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn status_text(status: oc_core::journal::TradeStatus) -> &'static str {
    match status {
        oc_core::journal::TradeStatus::Open => "open",
        oc_core::journal::TradeStatus::Closed => "closed",
    }
}

fn fill_kind_text(kind: FillKind) -> &'static str {
    match kind {
        FillKind::Entry => "entry",
        FillKind::Add => "add",
        FillKind::Partial => "partial",
        FillKind::Exit => "exit",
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
