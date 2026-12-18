//! The paper lab's account model and its limits (docs/ROADMAP.md → 52.1,
//! moved here by 67.3).
//!
//! Forty-four-two already stores a paper account's starting balance, currency
//! and accounting mode; this module owns what it never had. Limits are checked
//! once, in front of the broker, so every order path is covered by the same
//! code and a refusal names the limit that fired.
//!
//! A total-drawdown breach is the one that changes the account; the caller
//! pauses it. Nothing here reads a database or an HTTP status: the row is the
//! caller's `StoredAccount`, flattened into [`LabAccount`].

use serde::{Deserialize, Serialize};

use crate::broker::{BrokerAdapter, OrderIntent, PaperBroker};

/// `kind` and `status` are fixed sets: the columns decide behaviour, so a free
/// string would be a setting nothing reads.
pub const KINDS: [&str; 3] = ["human", "agent", "strategy"];
pub const STATUSES: [&str; 3] = ["active", "paused", "finished"];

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

    pub fn reason(&self) -> String {
        format!("{} limit breached: {}", self.limit, self.detail)
    }
}

/// The fields of the account row the checks read. The caller owns the row.
pub struct LabAccount<'a> {
    pub id: &'a str,
    pub status: &'a str,
    pub status_reason: &'a str,
    pub limits: &'a Limits,
}

/// The account's lifecycle on its own: every order path needs it, including a
/// modify of an existing order.
pub fn status(account: &LabAccount) -> Result<(), Breach> {
    if account.status == "paused" {
        return Err(Breach {
            code: "account_paused",
            limit: "status",
            detail: format!(
                "the account is paused: {}",
                if account.status_reason.is_empty() {
                    "no reason recorded"
                } else {
                    account.status_reason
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
pub fn check_intent(account: &LabAccount, symbol: &str, lots: f64, now: i64) -> Result<(), Breach> {
    let limits = account.limits;
    if let Some(max) = limits.max_lots {
        if lots > max + f64::EPSILON {
            return Err(Breach::refused(
                "maxLots",
                format!("{max} lots for an order of {lots} lots"),
            ));
        }
    }
    let canonical = crate::costs::canonical_symbol(symbol);
    if !limits.allowed_symbols.is_empty()
        && !limits
            .allowed_symbols
            .iter()
            .any(|allowed| crate::costs::canonical_symbol(allowed) == canonical)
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
    account: &LabAccount,
    broker: &PaperBroker,
    intent: &OrderIntent,
    now: i64,
) -> Result<(), Breach> {
    status(account)?;
    check_intent(account, &intent.symbol, intent.lots, now)?;
    let limits = account.limits;
    if let Some(max) = limits.max_open_positions {
        let open = broker.positions(account.id).len() as u32;
        if open >= max {
            return Err(Breach::refused(
                "maxOpenPositions",
                format!("{open} open for a limit of {max}"),
            ));
        }
    }
    if let Some(max) = limits.max_daily_loss {
        let start = now - now.rem_euclid(86_400);
        // `broker.deals` already takes the window from `start`.
        let realized: f64 = broker
            .deals(account.id, start)
            .iter()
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
            .balance(account.id)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::Side;

    fn account(limits: &Limits) -> LabAccount<'_> {
        LabAccount {
            id: "demo",
            status: "active",
            status_reason: "",
            limits,
        }
    }

    /// 52.1: a trading window that crosses midnight is open on both sides.
    #[test]
    fn trading_hours_cross_midnight() {
        let limits = Limits {
            trading_hours: Some(TradingHours {
                from: "22:00".to_owned(),
                to: "06:00".to_owned(),
            }),
            ..Limits::default()
        };
        let account = account(&limits);
        // 23:00 UTC and 05:00 UTC are inside; 12:00 is not.
        assert!(check_intent(&account, "EURUSD", 1.0, 23 * 3_600).is_ok());
        assert!(check_intent(&account, "EURUSD", 1.0, 5 * 3_600).is_ok());
        assert!(matches!(
            check_intent(&account, "EURUSD", 1.0, 12 * 3_600),
            Err(Breach {
                limit: "tradingHours",
                ..
            })
        ));
    }

    /// 52.1: the status comes before every other limit and a paused account
    /// cannot place.
    #[test]
    fn a_paused_account_is_refused_before_the_caps() {
        let limits = Limits {
            max_lots: Some(0.1),
            ..Limits::default()
        };
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        broker.set_symbol_spec(
            "EURUSD",
            crate::journal::SymbolSpec {
                tick_size: 1e-4,
                tick_value: 1.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1);
        let intent = OrderIntent {
            symbol: "EURUSD".into(),
            side: Side::Buy,
            kind: crate::broker::OrderType::Market,
            lots: 1.0,
            price: None,
            stop: None,
            take: None,
        };
        let paused = LabAccount {
            id: "demo",
            status: "paused",
            status_reason: "the desk said so",
            limits: &limits,
        };
        assert!(matches!(
            check(&paused, &broker, &intent, 0),
            Err(Breach {
                code: "account_paused",
                ..
            })
        ));
        let active = account(&limits);
        assert!(matches!(
            check(&active, &broker, &intent, 0),
            Err(Breach {
                limit: "maxLots",
                ..
            })
        ));
    }
}
