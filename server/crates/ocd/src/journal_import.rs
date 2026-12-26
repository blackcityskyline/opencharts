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

pub use oc_core::journal_import::Mapping;
use oc_core::journal_import::{
    column, finite, guess, parse_csv, parse_side, parse_time, shape_of, tick_size,
};

fn sha256(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Bounds on one import: rows read and row errors kept in the reply.
const MAX_IMPORT_ROWS: usize = 20_000;
const MAX_ERRORS: usize = 200;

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
    if rows.len() > MAX_IMPORT_ROWS + 1 {
        return Err(bad("the CSV has too many rows"));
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

impl Report {
    fn fail(&mut self, row: usize, message: String) {
        self.failed += 1;
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(RowError { row, message });
        }
    }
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
    if rows.len() > MAX_IMPORT_ROWS + 1 {
        return Err(bad("the CSV has too many rows"));
    }
    let headers = rows.remove(0);
    let shape = shape_of(&headers);
    let account = body.account_id.unwrap_or_default();
    if !account.is_empty() {
        let owner: Option<Option<i64>> =
            sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ? AND lab_owner IS NULL")
                .bind(&account)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        // An import names an existing account of the caller; a missing row or
        // another user's account is refused instead of attaching orphan rows.
        if owner.flatten() != Some(user_id) {
            return Err(bad("that account is not yours"));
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
            report.fail(line, format!("cannot read the time `{time_raw}`"));
            continue;
        };
        if symbol.is_empty() {
            report.fail(line, "missing symbol".to_owned());
            continue;
        }
        let Some(side) = parse_side(&side_raw) else {
            report.fail(line, format!("cannot read the side `{side_raw}`"));
            continue;
        };
        let Some(lots) = finite(&lots_raw) else {
            report.fail(line, format!("cannot read the lots `{lots_raw}`"));
            continue;
        };
        if lots <= 0.0 {
            report.fail(line, "lots must be positive".to_owned());
            continue;
        }
        let Some(entry) = finite(&entry_raw).filter(|price| *price > 0.0) else {
            report.fail(line, format!("cannot read the entry `{entry_raw}`"));
            continue;
        };
        let exit = if exit_raw.is_empty() {
            None
        } else {
            match finite(&exit_raw).filter(|price| *price > 0.0) {
                Some(exit) => Some(exit),
                None => {
                    report.fail(line, format!("cannot read the exit `{exit_raw}`"));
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
                    report.fail(line, format!("cannot read the close time `{closed_raw}`"));
                    continue;
                }
            }
        };
        let pnl = if pnl_raw.is_empty() {
            None
        } else {
            match finite(&pnl_raw) {
                Some(pnl) => Some(pnl),
                None => {
                    report.fail(line, format!("cannot read the pnl `{pnl_raw}`"));
                    continue;
                }
            }
        };
        let commission = if commission_raw.is_empty() {
            0.0
        } else {
            match finite(&commission_raw) {
                Some(commission) => commission,
                None => {
                    report.fail(
                        line,
                        format!("cannot read the commission `{commission_raw}`"),
                    );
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
            report.fail(line, format!("not stored: {error}"));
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
