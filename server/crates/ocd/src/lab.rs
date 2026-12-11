//! The paper lab's account model and its limits (docs/ROADMAP.md → 52.1).
//!
//! Forty-four-two already stores a paper account's starting balance, currency
//! and accounting mode; this module owns what it never had. Costs are a setting
//! the fills of 52.3 read; limits are checked once, in front of the broker, so
//! every order path is covered by the same code and a refusal names the limit
//! that fired.
//!
//! A total-drawdown breach is the one that changes the account: it is paused,
//! the reason goes to `lab_journal` (and the row's own `status_reason`), and
//! later orders are refused by the status check without touching the broker.

use axum::http::StatusCode;
use oc_core::broker::{BrokerAdapter, OrderIntent, PaperBroker};
use serde::{Deserialize, Serialize};

use crate::{accounts::StoredAccount, auth::ApiError, now_seconds};

/// A hundredth of a pip, so a cost model compares exactly.
pub const PIP: f64 = 1e-4;

/// `kind` and `status` are fixed sets: the columns decide behaviour, so a free
/// string would be a setting nothing reads.
pub const KINDS: [&str; 3] = ["human", "agent", "strategy"];
pub const STATUSES: [&str; 3] = ["active", "paused", "finished"];

/// What one fill costs (52.3 reads this). `spread` is `fixed` (the pips below)
/// or `archive` (the spread of the bar being filled against).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CostModel {
    pub spread: String,
    pub spread_pips: f64,
    pub commission_per_lot: f64,
    pub swap: bool,
    pub slippage_pips: f64,
}

impl Default for CostModel {
    fn default() -> Self {
        Self {
            spread: "fixed".to_owned(),
            spread_pips: 0.0,
            commission_per_lot: 0.0,
            swap: true,
            slippage_pips: 0.0,
        }
    }
}

impl CostModel {
    pub fn check(&self) -> Result<(), String> {
        if self.spread != "fixed" && self.spread != "archive" {
            return Err(format!(
                "`costModel.spread` must be fixed or archive, not {:?}",
                self.spread
            ));
        }
        for (name, value) in [
            ("spreadPips", self.spread_pips),
            ("commissionPerLot", self.commission_per_lot),
            ("slippagePips", self.slippage_pips),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("`costModel.{name}` must be zero or positive"));
            }
        }
        Ok(())
    }
}

/// The hours a lab account may trade, as UTC `HH:MM` (`from` inclusive, `to`
/// exclusive; `to` before `from` crosses midnight).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TradingHours {
    pub from: String,
    pub to: String,
}

fn minutes(hhmm: &str) -> Option<i64> {
    let (hours, rest) = hhmm.split_once(':')?;
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    // A negative or padded `-1:00` would land in the crossing-midnight branch
    // and read as open all day, so both parts are digits only.
    if hours.is_empty() || hours.len() > 2 || !digits(hours) || rest.len() != 2 || !digits(rest) {
        return None;
    }
    let hour: i64 = hours.parse().ok()?;
    let minute: i64 = rest.parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// What a lab account may do. Every field is optional: a missing limit is not
/// enforced. `allowedSymbols` empty means any symbol.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Limits {
    pub max_daily_loss: Option<f64>,
    pub max_total_drawdown: Option<f64>,
    pub max_open_positions: Option<u32>,
    pub max_lots: Option<f64>,
    pub allowed_symbols: Vec<String>,
    pub trading_hours: Option<TradingHours>,
}

impl Limits {
    pub fn check(&self) -> Result<(), String> {
        for (name, value) in [
            ("maxDailyLoss", self.max_daily_loss),
            ("maxTotalDrawdown", self.max_total_drawdown),
            ("maxLots", self.max_lots),
        ] {
            if let Some(value) = value {
                if !value.is_finite() || value < 0.0 {
                    return Err(format!("`limits.{name}` must be zero or positive"));
                }
            }
        }
        if let Some(hours) = &self.trading_hours {
            for (name, value) in [("from", &hours.from), ("to", &hours.to)] {
                if minutes(value).is_none() {
                    return Err(format!("`limits.tradingHours.{name}` must be HH:MM"));
                }
            }
        }
        Ok(())
    }
}

/// A refused order: which limit fired, why, and whether it pauses the account.
pub struct Breach {
    pub code: &'static str,
    pub limit: &'static str,
    pub detail: String,
    pub pause: bool,
}

impl Breach {
    fn refused(limit: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code: "limit_breach",
            limit,
            detail: detail.into(),
            pause: false,
        }
    }

    pub fn api(&self) -> ApiError {
        ApiError::new(
            if self.code == "account_paused" {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            },
            self.code,
            format!("{} limit breached: {}", self.limit, self.detail),
        )
    }

    pub fn reason(&self) -> String {
        format!("{} limit breached: {}", self.limit, self.detail)
    }
}

/// The lab row of one account, parsed. `None` is not an error: a non-paper
/// account has the default (empty) limits and is never refused here.
pub async fn account(pool: &sqlx::SqlitePool, id: &str) -> Result<StoredAccount, ApiError> {
    crate::accounts::require(pool, id).await
}

/// The account's lifecycle on its own: every order path needs it, including a
/// modify of an existing order.
pub fn status(account: &StoredAccount) -> Result<(), Breach> {
    if account.status == "paused" {
        return Err(Breach {
            code: "account_paused",
            limit: "status",
            detail: format!(
                "the account is paused: {}",
                if account.status_reason.is_empty() {
                    "no reason recorded"
                } else {
                    &account.status_reason
                }
            ),
            pause: false,
        });
    }
    if account.status == "finished" {
        return Err(Breach {
            code: "account_finished",
            limit: "status",
            detail: "the account is finished and read-only".to_owned(),
            pause: false,
        });
    }
    Ok(())
}

/// What this order asks for: size, symbol and time of day. Shared by `place`
/// and `modify`, which can raise a working order past the same `maxLots`.
pub fn check_intent(
    account: &StoredAccount,
    symbol: &str,
    lots: f64,
    now: i64,
) -> Result<(), Breach> {
    let limits = &account.limits;
    if let Some(max) = limits.max_lots {
        if lots > max + f64::EPSILON {
            return Err(Breach::refused(
                "maxLots",
                format!("{max} lots for an order of {lots} lots"),
            ));
        }
    }
    if !limits.allowed_symbols.is_empty()
        && !limits
            .allowed_symbols
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(symbol))
    {
        return Err(Breach::refused(
            "allowedSymbols",
            format!("{symbol} is not in [{}]", limits.allowed_symbols.join(", ")),
        ));
    }
    if let Some(hours) = &limits.trading_hours {
        let minute = now.rem_euclid(86_400) / 60;
        if let (Some(from), Some(to)) = (minutes(&hours.from), minutes(&hours.to)) {
            let open = if from <= to {
                minute >= from && minute < to
            } else {
                minute >= from || minute < to
            };
            if !open {
                return Err(Breach::refused(
                    "tradingHours",
                    format!(
                        "{:02}:{:02} UTC is outside {}–{}",
                        minute / 60,
                        minute % 60,
                        hours.from,
                        hours.to
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The whole check, in front of the broker: status first, then what the order
/// asks for, then the state the account is in. Closing and risk-reducing
/// orders never route through here.
pub fn check(
    account: &StoredAccount,
    broker: &PaperBroker,
    intent: &OrderIntent,
    now: i64,
) -> Result<(), Breach> {
    status(account)?;
    check_intent(account, &intent.symbol, intent.lots, now)?;
    let limits = &account.limits;
    if let Some(max) = limits.max_open_positions {
        let open = broker.positions(&account.id).len() as u32;
        if open >= max {
            return Err(Breach::refused(
                "maxOpenPositions",
                format!("{open} open for a limit of {max}"),
            ));
        }
    }
    if let Some(max) = limits.max_daily_loss {
        let start = now - now.rem_euclid(86_400);
        let realized: f64 = broker
            .deals(&account.id, start)
            .iter()
            .filter(|deal| deal.ts >= start)
            .map(|deal| deal.gross.unwrap_or_default() - deal.commission - deal.swap)
            .sum();
        if realized < 0.0 && -realized > max {
            return Err(Breach::refused(
                "maxDailyLoss",
                format!("{:.2} lost today for a limit of {max:.2}", -realized),
            ));
        }
    }
    if let Some(max) = limits.max_total_drawdown {
        // ponytail: drawdown is measured against the starting balance, not a
        // running peak; 52.2's equity record is where a peak becomes available.
        let equity = broker
            .balance(&account.id)
            .map(|balance| balance.equity)
            .unwrap_or_default();
        let drawdown = broker.initial_balance() - equity;
        if drawdown > max {
            let mut breach = Breach::refused(
                "maxTotalDrawdown",
                format!("{drawdown:.2} below the start for a limit of {max:.2}"),
            );
            breach.pause = true;
            return Err(breach);
        }
    }
    Ok(())
}

/// Pause the account and keep the reason: the row is what a card reads, the
/// journal row is what the 52.5 report keeps once the row moves on.
pub async fn pause(pool: &sqlx::SqlitePool, id: &str, breach: &Breach) -> Result<(), ApiError> {
    let reason = breach.reason();
    sqlx::query("UPDATE accounts SET status = 'paused', status_reason = ? WHERE id = ?")
        .bind(&reason)
        .bind(id)
        .execute(pool)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("INSERT INTO lab_journal (account_id, ts, kind, body) VALUES (?, ?, 'pause', ?)")
        .bind(id)
        .bind(now_seconds())
        .bind(&reason)
        .execute(pool)
        .await
        .map_err(ApiError::internal)?;
    tracing::warn!(account = %id, reason = %reason, "lab account paused by its drawdown limit");
    Ok(())
}
