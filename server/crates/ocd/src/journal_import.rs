//! Journal CSV import (docs/ROADMAP.md → 42.13).
//!
//! `POST /api/journal/import/preview` answers the header row, the first rows
//! and the mapping to use (a saved preset for this file shape, else a guess
//! from the generic column names). `POST /api/journal/import` writes the rows
//! as `source = 'import'` and reports imported, skipped and failed.
//!
//! Idempotency is the hash of the row's canonical fields plus the account, in
//! `import_rows`: the same file imported twice adds nothing. There is no CSV
//! dependency; the parser below handles quotes, escaped quotes and CRLF.

use std::collections::HashMap;

use axum::{extract::State, Extension, Json};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{auth::ApiError, journal_api::bad, now_seconds, AppState};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Mapping {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lots: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pnl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commission: Option<String>,
}

impl Mapping {
    fn is_complete(&self) -> bool {
        self.time.is_some()
            && self.symbol.is_some()
            && self.side.is_some()
            && self.lots.is_some()
            && self.entry.is_some()
    }

    fn fields(&self) -> Vec<(String, Option<String>)> {
        vec![
            ("time".to_owned(), self.time.clone()),
            ("symbol".to_owned(), self.symbol.clone()),
            ("side".to_owned(), self.side.clone()),
            ("lots".to_owned(), self.lots.clone()),
            ("entry".to_owned(), self.entry.clone()),
            ("exit".to_owned(), self.exit.clone()),
            ("closed".to_owned(), self.closed.clone()),
            ("pnl".to_owned(), self.pnl.clone()),
            ("commission".to_owned(), self.commission.clone()),
        ]
    }
}

/// The generic preset's shape: the header row, lower-cased and trimmed.
fn shape_of(headers: &[String]) -> String {
    headers
        .iter()
        .map(|header| header.trim().to_lowercase())
        .collect::<Vec<_>>()
        .join(",")
}

fn sha256(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Split one CSV document. The last empty line is not a row.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                other => field.push(other),
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    rows
}

fn column(headers: &[String], name: &Option<String>) -> Option<usize> {
    let name = name.as_deref()?.trim();
    headers
        .iter()
        .position(|header| header.trim().eq_ignore_ascii_case(name))
}

fn guess(headers: &[String]) -> Mapping {
    let find = |aliases: &[&str]| {
        aliases
            .iter()
            .find_map(|alias| column(headers, &Some((*alias).to_owned())))
            .map(|index| headers[index].trim().to_owned())
    };
    Mapping {
        time: find(&["time", "date", "opened_at", "opened", "open_time"]),
        symbol: find(&["symbol", "instrument", "ticker", "pair"]),
        side: find(&["side", "type", "direction"]),
        lots: find(&["lots", "volume", "size", "qty", "quantity"]),
        entry: find(&["entry", "entry_price", "open", "open_price", "price"]),
        exit: find(&["exit", "exit_price", "close", "close_price"]),
        closed: find(&["closed", "close_time", "closed_at", "exit_time"]),
        pnl: find(&["pnl", "profit", "net", "profit_loss"]),
        commission: find(&["commission", "fee", "fees", "comm"]),
    }
}

fn parse_time(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(number) = raw.parse::<i64>() {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    if let Ok(value) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(value.timestamp());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
        "%d.%m.%Y",
    ] {
        if let Ok(value) = chrono::NaiveDateTime::parse_from_str(raw, format) {
            return Some(value.and_utc().timestamp());
        }
        if let Ok(value) = chrono::NaiveDate::parse_from_str(raw, format) {
            return value
                .and_hms_opt(0, 0, 0)
                .map(|value| value.and_utc().timestamp());
        }
    }
    None
}

fn parse_side(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "buy" | "b" | "long" | "l" => Some("buy"),
        "sell" | "s" | "short" => Some("sell"),
        _ => None,
    }
}

fn decimal_places(raw: &str) -> u32 {
    let raw = raw.trim();
    let fraction = raw.split(['.', ',']).nth(1).unwrap_or_default();
    fraction.trim_end_matches('0').len() as u32
}

/// A price-only CSV has no symbol spec, so the tick size is the finest
/// fraction the file itself shows, capped at 1e-8.
fn tick_size(entry: &str, exit: &str) -> f64 {
    let places = decimal_places(entry).max(decimal_places(exit)).clamp(0, 8);
    10f64.powi(-(places as i32))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewBody {
    pub csv: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub mapping: Mapping,
    pub saved: bool,
}

/// `POST /api/journal/import/preview`.
pub async fn preview(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(body): Json<PreviewBody>,
) -> Result<Json<Preview>, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let mut rows = parse_csv(&body.csv);
    if rows.len() < 2 {
        return Err(bad("a CSV needs a header row and at least one data row"));
    }
    let headers = rows.remove(0);
    let shape = shape_of(&headers);
    let saved: Option<String> =
        sqlx::query_scalar("SELECT mapping FROM import_presets WHERE shape = ? AND user_id = ?")
            .bind(&shape)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let (mapping, saved) = match saved {
        Some(text) => match serde_json::from_str::<Mapping>(&text) {
            Ok(mapping) if mapping.is_complete() => (mapping, true),
            _ => (guess(&headers), false),
        },
        None => (guess(&headers), false),
    };
    Ok(Json(Preview {
        headers,
        rows: rows.into_iter().take(5).collect(),
        mapping,
        saved,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    pub csv: String,
    pub mapping: Mapping,
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowError {
    /// 1-based line number as an editor shows it (header is line 1).
    pub row: usize,
    pub message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
    pub errors: Vec<RowError>,
    pub preset: bool,
}

/// `POST /api/journal/import`.
pub async fn import(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(body): Json<ImportBody>,
) -> Result<Json<Report>, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let mapping = body.mapping;
    if !mapping.is_complete() {
        return Err(bad("map at least time, symbol, side, lots and entry"));
    }
    let mut rows = parse_csv(&body.csv);
    if rows.len() < 2 {
        return Err(bad("a CSV needs a header row and at least one data row"));
    }
    let headers = rows.remove(0);
    let shape = shape_of(&headers);
    let account = body.account_id.unwrap_or_default();
    if !account.is_empty() {
        let owner: Option<Option<i64>> =
            sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ?")
                .bind(&account)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        match owner {
            // Another user's existing account is refused; a name with no row
            // (or a legacy unowned one) imports as it always did — the key
            // includes the account either way.
            Some(Some(row_user)) if row_user != user_id => {
                return Err(bad("that account is not yours"))
            }
            _ => {}
        }
    }
    let fields = mapping.fields();
    let cache: HashMap<&str, Option<usize>> = fields
        .iter()
        .map(|(field, name)| (field.as_str(), column(&headers, name)))
        .collect();
    let index = |field: &str| cache.get(field).copied().flatten();
    let Some(time_col) = index("time") else {
        return Err(bad("the mapped time column is not in the header"));
    };
    let Some(symbol_col) = index("symbol") else {
        return Err(bad("the mapped symbol column is not in the header"));
    };
    let Some(side_col) = index("side") else {
        return Err(bad("the mapped side column is not in the header"));
    };
    let Some(lots_col) = index("lots") else {
        return Err(bad("the mapped lots column is not in the header"));
    };
    let Some(entry_col) = index("entry") else {
        return Err(bad("the mapped entry column is not in the header"));
    };

    let mut report = Report {
        imported: 0,
        skipped: 0,
        failed: 0,
        errors: Vec::new(),
        preset: false,
    };
    let mut transaction = state.pool.begin().await.map_err(ApiError::internal)?;
    for (offset, row) in rows.iter().enumerate() {
        let line = offset + 2;
        let cell = |column: Option<usize>| {
            column
                .and_then(|column| row.get(column))
                .map(|cell| cell.trim().to_owned())
                .unwrap_or_default()
        };
        let time_raw = cell(Some(time_col));
        let symbol = cell(Some(symbol_col));
        let side_raw = cell(Some(side_col));
        let lots_raw = cell(Some(lots_col));
        let entry_raw = cell(Some(entry_col));
        let exit_raw = cell(index("exit"));
        let closed_raw = cell(index("closed"));
        let pnl_raw = cell(index("pnl"));
        let commission_raw = cell(index("commission"));

        let Some(opened_at) = parse_time(&time_raw) else {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: format!("cannot read the time `{time_raw}`"),
            });
            continue;
        };
        if symbol.is_empty() {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: "missing symbol".to_owned(),
            });
            continue;
        }
        let Some(side) = parse_side(&side_raw) else {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: format!("cannot read the side `{side_raw}`"),
            });
            continue;
        };
        let Ok(lots) = lots_raw.parse::<f64>() else {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: format!("cannot read the lots `{lots_raw}`"),
            });
            continue;
        };
        if lots <= 0.0 {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: "lots must be positive".to_owned(),
            });
            continue;
        }
        let Ok(entry) = entry_raw.parse::<f64>() else {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: format!("cannot read the entry `{entry_raw}`"),
            });
            continue;
        };
        let exit = if exit_raw.is_empty() {
            None
        } else {
            match exit_raw.parse::<f64>() {
                Ok(exit) => Some(exit),
                Err(_) => {
                    report.failed += 1;
                    report.errors.push(RowError {
                        row: line,
                        message: format!("cannot read the exit `{exit_raw}`"),
                    });
                    continue;
                }
            }
        };
        let closed_at = if closed_raw.is_empty() {
            None
        } else {
            match parse_time(&closed_raw) {
                Some(closed_at) => Some(closed_at),
                None => {
                    report.failed += 1;
                    report.errors.push(RowError {
                        row: line,
                        message: format!("cannot read the close time `{closed_raw}`"),
                    });
                    continue;
                }
            }
        };
        let pnl = if pnl_raw.is_empty() {
            None
        } else {
            match pnl_raw.parse::<f64>() {
                Ok(pnl) => Some(pnl),
                Err(_) => {
                    report.failed += 1;
                    report.errors.push(RowError {
                        row: line,
                        message: format!("cannot read the pnl `{pnl_raw}`"),
                    });
                    continue;
                }
            }
        };
        let commission = if commission_raw.is_empty() {
            0.0
        } else {
            match commission_raw.parse::<f64>() {
                Ok(commission) => commission,
                Err(_) => {
                    report.failed += 1;
                    report.errors.push(RowError {
                        row: line,
                        message: format!("cannot read the commission `{commission_raw}`"),
                    });
                    continue;
                }
            }
        };

        let hash = sha256(&format!(
            "{account}\u{1}{opened_at}\u{1}{symbol}\u{1}{side}\u{1}{lots}\u{1}{entry}\u{1}{}\u{1}{}\u{1}{}\u{1}{commission}",
            exit.map(|value| value.to_string()).unwrap_or_default(),
            closed_at.map(|value| value.to_string()).unwrap_or_default(),
            pnl.map(|value| value.to_string()).unwrap_or_default(),
        ));
        let exists: Option<String> = sqlx::query_scalar(
            "SELECT trade_id FROM import_rows WHERE account_id = ? AND hash = ? AND user_id = ?",
        )
        .bind(&account)
        .bind(&hash)
        .bind(user_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(ApiError::internal)?;
        if exists.is_some() {
            report.skipped += 1;
            continue;
        }

        let tick = tick_size(&entry_raw, &exit_raw);
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&mut *transaction)
            .await
            .map_err(ApiError::internal)?;
        let now = now_seconds();
        // A closed row without a close-time column keeps it unknown; the flag
        // makes 42.4 skip it and the UI show "?", never a guessed hold.
        let close_time_unknown = exit.is_some() && closed_at.is_none();
        let gross = pnl.unwrap_or(0.0);
        let net = gross + commission;
        let weekday = chrono::DateTime::<chrono::Utc>::from_timestamp(opened_at, 0)
            .map(|value| value.format("%u").to_string().parse::<i64>().unwrap_or(0) - 1);
        let result = sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, \
             closed_at, status, tick_size, lots_total, entry_avg, exit_avg, initial_stop, \
             initial_take, risk_amount, gross, commission, swap, net, r_multiple, mae, mfe, \
             session, weekday, setup, rating, starred, source, close_time_unknown, \
             created_at, updated_at, user_id) \
             VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, ?, ?, 0, ?, \
             NULL, NULL, NULL, NULL, ?, NULL, NULL, 0, 'import', ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(if account.is_empty() {
            None
        } else {
            Some(account.clone())
        })
        .bind(&symbol)
        .bind(side)
        .bind(opened_at)
        .bind(closed_at)
        .bind(if exit.is_some() { "closed" } else { "open" })
        .bind(tick.to_string())
        .bind(lots)
        .bind((entry / tick).round() as i64)
        .bind(exit.map(|exit| (exit / tick).round() as i64))
        .bind(gross)
        .bind(commission)
        .bind(net)
        .bind(weekday)
        .bind(i64::from(close_time_unknown))
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(&mut *transaction)
        .await;
        if let Err(error) = result {
            report.failed += 1;
            report.errors.push(RowError {
                row: line,
                message: format!("not stored: {error}"),
            });
            continue;
        }
        sqlx::query(
            "INSERT INTO import_rows (account_id, hash, trade_id, imported_at, user_id) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&account)
        .bind(&hash)
        .bind(&id)
        .bind(now)
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::internal)?;
        report.imported += 1;
    }
    let mapping_text = serde_json::to_string(&mapping).expect("mapping serialises");
    let preset_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM import_presets WHERE shape = ? AND user_id = ?)",
    )
    .bind(&shape)
    .bind(user_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(ApiError::internal)?;
    if preset_exists {
        sqlx::query(
            "UPDATE import_presets SET mapping = ?, updated_at = ? WHERE shape = ? AND user_id = ?",
        )
        .bind(&mapping_text)
        .bind(now_seconds())
        .bind(&shape)
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::internal)?;
    } else {
        sqlx::query(
            "INSERT INTO import_presets (shape, mapping, updated_at, user_id) VALUES (?, ?, ?, ?)",
        )
        .bind(&shape)
        .bind(mapping_text)
        .bind(now_seconds())
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::internal)?;
    }
    transaction.commit().await.map_err(ApiError::internal)?;
    report.preset = true;
    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_handles_quotes_commas_and_crlf() {
        let rows = parse_csv("a,b\r\n\"x,y\",\"say \"\"hi\"\"\"\r\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], vec!["x,y".to_owned(), "say \"hi\"".to_owned()]);
    }

    #[test]
    fn the_guess_uses_the_generic_column_names() {
        let headers: Vec<String> = [
            "Date",
            "Instrument",
            "Type",
            "Volume",
            "Open",
            "Close",
            "Profit",
            "Fee",
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let mapping = guess(&headers);
        assert_eq!(mapping.time.as_deref(), Some("Date"));
        assert_eq!(mapping.symbol.as_deref(), Some("Instrument"));
        assert_eq!(mapping.side.as_deref(), Some("Type"));
        assert_eq!(mapping.lots.as_deref(), Some("Volume"));
        assert_eq!(mapping.entry.as_deref(), Some("Open"));
        assert_eq!(mapping.exit.as_deref(), Some("Close"));
        assert_eq!(mapping.pnl.as_deref(), Some("Profit"));
        assert_eq!(mapping.commission.as_deref(), Some("Fee"));
    }

    #[test]
    fn timestamps_accept_seconds_iso_and_day_first() {
        assert_eq!(parse_time("1700000000"), Some(1_700_000_000));
        assert_eq!(parse_time("1700000000000"), Some(1_700_000_000));
        assert_eq!(parse_time("2023-11-14 22:13:20"), Some(1_700_000_000));
        assert_eq!(parse_time("14.11.2023 22:13:20"), Some(1_700_000_000));
        assert!(parse_time("yesterday").is_none());
    }
}
