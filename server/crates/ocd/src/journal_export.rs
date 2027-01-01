//! Journal export (docs/ROADMAP.md → 42.12).
//!
//! `POST /api/journal/export {format, filters}` answers a zip. Obsidian: one
//! markdown per trade with the frontmatter from docs/JOURNAL.md, the notes,
//! the attachments under `assets/`, and `index.md`. CSV: one flat file.
//!
//! The output is built from trades, tags, notes and attachment files only —
//! never `accounts`, `secrets` or `trading_state` — so a secret cannot leak by
//! construction. The test greps the bytes for both markers anyway.

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use sqlx::Row;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
use oc_core::journal_export::{crc32, csv_text};
use oc_core::journal_export::{
    csv, filename, iso, markdown, safe_component, stamp, ExportTrade, MAX_EXPORT_BYTES,
};

use crate::{
    auth::ApiError,
    journal_api::{where_of, TradeQuery},
    now_seconds, AppState,
};

#[derive(Deserialize)]
pub struct ExportBody {
    /// `obsidian` or `csv`.
    pub format: String,
    #[serde(default)]
    pub filters: Option<TradeQuery>,
    /// 69.9: the account screen exports settings too; the journal page's own
    /// downloads stay journals.
    #[serde(default, rename = "includeSettings")]
    pub include_settings: bool,
}

fn too_large(message: &str) -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message)
}

/// A store-only zip (no compression), with HTTP error mapping kept here.
fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, ApiError> {
    oc_core::journal_export::zip(files).map_err(|message| too_large(&message))
}

async fn load(state: &AppState, query: &TradeQuery) -> Result<Vec<ExportTrade>, ApiError> {
    let (where_sql, binds) = where_of(query)?;
    let sql = format!(
        "SELECT id, COALESCE(account_id, ''), symbol, side, opened_at, closed_at, tick_size, \
         lots_total, entry_avg, exit_avg, initial_stop, initial_take, gross, commission, swap, \
         net, r_multiple, mae, mfe, session, weekday, setup, rating, starred, source \
         FROM trades WHERE {where_sql} ORDER BY opened_at, id"
    );
    let mut select = sqlx::query(&sql);
    for bind in &binds {
        select = select.bind(bind);
    }
    let rows = select
        .fetch_all(state.reader())
        .await
        .map_err(ApiError::internal)?;

    // One query per relation instead of three per trade.
    let mut tags: HashMap<String, Vec<String>> = HashMap::new();
    for (trade_id, name) in sqlx::query_as::<_, (String, String)>(
        "SELECT tt.trade_id, t.name FROM trade_tags tt \
         JOIN tags t ON t.id = tt.tag_id JOIN trades tr ON tr.id = tt.trade_id \
         WHERE tr.user_id = ? ORDER BY tt.trade_id, t.name",
    )
    .bind(query.user_id)
    .fetch_all(state.reader())
    .await
    .map_err(ApiError::internal)?
    {
        tags.entry(trade_id).or_default().push(name);
    }
    let mut notes: HashMap<String, Vec<String>> = HashMap::new();
    for (trade_id, body) in sqlx::query_as::<_, (String, String)>(
        "SELECT n.trade_id, n.body_md FROM notes n JOIN trades tr ON tr.id = n.trade_id \
         WHERE tr.user_id = ? ORDER BY n.trade_id, n.ts, n.id",
    )
    .bind(query.user_id)
    .fetch_all(state.reader())
    .await
    .map_err(ApiError::internal)?
    {
        notes.entry(trade_id).or_default().push(body);
    }
    let mut attachments: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for (attachment_id, path, trade_id) in sqlx::query_as::<_, (String, String, String)>(
        "SELECT a.id, a.path, a.trade_id FROM attachments a \
         JOIN trades tr ON tr.id = a.trade_id WHERE tr.user_id = ? AND a.trade_id IS NOT NULL \
         UNION \
         SELECT a.id, a.path, tc.trade_id FROM attachments a \
         JOIN trade_captures tc ON tc.request_id = a.capture_id \
         JOIN trades tr ON tr.id = tc.trade_id WHERE tr.user_id = ? \
         ORDER BY 3, 1",
    )
    .bind(query.user_id)
    .bind(query.user_id)
    .fetch_all(state.reader())
    .await
    .map_err(ApiError::internal)?
    {
        if seen.insert((trade_id.clone(), attachment_id.clone())) {
            attachments
                .entry(trade_id)
                .or_default()
                .push((attachment_id, path));
        }
    }

    let mut total_bytes: usize = 0;
    let mut trades = Vec::with_capacity(rows.len());
    for row in rows {
        let tick: f64 = row.get::<String, _>("tick_size").parse().unwrap_or(1e-5);
        let price = |ticks: Option<i64>| ticks.map(|ticks| ticks as f64 * tick);
        let id: String = row.get("id");
        let mut files = Vec::new();
        for (attachment_id, path) in attachments.remove(&id).unwrap_or_default() {
            let full =
                match crate::journal_attachments::safe_attachment_path(&state.data_dir(), &path) {
                    Ok(full) => full,
                    Err(_) => {
                        tracing::warn!(%path, "export: attachment path is not safe");
                        continue;
                    }
                };
            let metadata = match std::fs::metadata(&full) {
                Ok(metadata) => metadata,
                Err(error) => {
                    tracing::warn!(%error, %path, "export: attachment file missing");
                    continue;
                }
            };
            let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
            if total_bytes.saturating_add(size) > MAX_EXPORT_BYTES {
                return Err(too_large("the journal export is too large; filter it"));
            }
            match std::fs::read(&full) {
                Ok(bytes) => {
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    let raw = path.rsplit('/').next().unwrap_or("attachment");
                    files.push((safe_component(raw, 96), bytes));
                }
                Err(error) => {
                    tracing::warn!(%error, %path, attachment_id = %attachment_id, "export: attachment unreadable");
                }
            }
        }
        trades.push(ExportTrade {
            account: row.get(1),
            symbol: row.get("symbol"),
            side: row.get("side"),
            opened_at: row.get("opened_at"),
            closed_at: row.get("closed_at"),
            entry: row.get::<i64, _>("entry_avg") as f64 * tick,
            exit: price(row.get("exit_avg")),
            stop: price(row.get("initial_stop")),
            take: price(row.get("initial_take")),
            lots: row.get("lots_total"),
            gross: row.get("gross"),
            commission: row.get("commission"),
            swap: row.get("swap"),
            net: row.get("net"),
            r: row.get("r_multiple"),
            mae: price(row.get("mae")),
            mfe: price(row.get("mfe")),
            session: row.get("session"),
            weekday: row.get("weekday"),
            setup: row.get("setup"),
            rating: row.get("rating"),
            starred: row.get::<i64, _>("starred") != 0,
            source: row.get("source"),
            tags: tags.remove(&id).unwrap_or_default(),
            notes: notes.remove(&id).unwrap_or_default(),
            attachments: files,
            id,
        });
    }
    Ok(trades)
}

/// `POST /api/journal/export`.
pub async fn export(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(body): Json<ExportBody>,
) -> Result<Response, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let filters = body.filters.unwrap_or(TradeQuery {
        accounts: None,
        group: None,
        symbol: None,
        tag: None,
        from: None,
        to: None,
        side: None,
        result: None,
        source: None,
        include_paper: None,
        run: None,
        setup: None,
        starred: None,
        limit: None,
        offset: None,
        group_by: None,
        visible_accounts: None,
        include_unassigned: false,
        user_id: Some(user_id),
    });
    let filters = TradeQuery {
        user_id: Some(user_id),
        ..filters
    };
    let trades = load(&state, &filters).await?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let filename = match body.format.as_str() {
        "obsidian" => {
            let mut index = String::from("# Journal\n\n");
            for trade in &trades {
                let name = filename(trade);
                index.push_str(&format!(
                    "- [[{name}|{} {} {}]]\n",
                    trade.symbol,
                    trade.side,
                    stamp(trade.opened_at)
                ));
                let assets: Vec<String> = trade
                    .attachments
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect();
                files.push((name.clone(), markdown(trade, &assets).into_bytes()));
                for (asset, bytes) in &trade.attachments {
                    files.push((format!("assets/{asset}"), bytes.clone()));
                }
            }
            index.push_str(&format!(
                "\nExported {} trade{} on {}.\n",
                trades.len(),
                if trades.len() == 1 { "" } else { "s" },
                iso(Some(now_seconds()))
            ));
            files.insert(0, ("index.md".to_owned(), index.into_bytes()));
            "journal-obsidian.zip"
        }
        "csv" => {
            files.push(("journal.csv".to_owned(), csv(&trades).into_bytes()));
            "journal.csv.zip"
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "format must be `obsidian` or `csv`",
            ));
        }
    };

    // 69.9: the settings documents are the account's data too. The encrypted
    // secrets are in another table and never appear here.
    if body.include_settings {
        let docs: Vec<(String, String)> = sqlx::query_as(
            "SELECT ns, doc FROM settings WHERE user_id = ? AND deleted = 0 ORDER BY ns",
        )
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        for (ns, doc) in docs {
            files.push((
                format!("settings/{}.json", safe_component(&ns, 64)),
                doc.into_bytes(),
            ));
        }
    }

    let bytes = zip(&files)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            .map_err(ApiError::internal)?,
    );
    Ok((StatusCode::OK, headers, bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zip_has_a_local_header_and_a_central_directory() {
        let bytes = zip(&[("a.txt".to_owned(), b"hello".to_vec())]).expect("zip");
        assert_eq!(&bytes[..4], &[0x50, 0x4b, 0x03, 0x04]);
        assert!(bytes.windows(4).any(|window| window == b"PK\x01\x02"));
        assert_eq!(&bytes[bytes.len() - 22..bytes.len() - 18], b"PK\x05\x06");
        // CRC of "hello" is 0x3610a686.
        assert_eq!(crc32(b"hello"), 0x3610_A686);
    }

    fn sample() -> ExportTrade {
        ExportTrade {
            id: "t1".to_owned(),
            account: "Prop: \"FTMO\" #2".to_owned(),
            symbol: "EURUSD".to_owned(),
            side: "buy".to_owned(),
            opened_at: 1_700_000_000,
            closed_at: Some(1_700_100_000),
            lots: 1.0,
            entry: 1.1,
            exit: Some(1.12),
            stop: Some(-1.09),
            take: None,
            gross: 300.0,
            commission: -2.0,
            swap: 0.0,
            net: 298.0,
            r: Some(2.98),
            mae: None,
            mfe: None,
            session: Some("london".to_owned()),
            weekday: Some(1),
            setup: Some("=HYPERLINK(\"http://x\",\"y\")".to_owned()),
            rating: Some(4),
            starred: true,
            source: "import".to_owned(),
            tags: vec!["a, b]".to_owned()],
            notes: vec!["+cmd|' /C calc'!A0".to_owned()],
            attachments: Vec::new(),
        }
    }

    #[test]
    fn the_text_columns_are_neutralised_and_numbers_are_not() {
        let csv = csv(&[sample()]);
        let line = csv.lines().nth(1).expect("one row");
        // setup, tags and notes were quoted; the negative commission is intact.
        assert!(line.contains("'=HYPERLINK("), "{line}");
        assert!(line.contains("'+cmd|' /C calc'!A0"), "{line}");
        assert!(line.contains(",-2.00,"), "{line}");
        assert!(line.contains("\"a, b]\""), "{line}");
    }

    #[test]
    fn the_frontmatter_round_trips_through_yaml() {
        let trade = sample();
        let text = markdown(&trade, &[]);
        let frontmatter = text
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .map(|(yaml, _)| yaml)
            .expect("frontmatter");
        let parsed: serde_json::Value = serde_yaml_ng::from_str(frontmatter).expect("valid YAML");
        assert_eq!(parsed["account"], trade.account);
        assert_eq!(parsed["symbol"], trade.symbol);
        assert_eq!(parsed["setup"], trade.setup.clone().unwrap());
        assert_eq!(parsed["tags"], serde_json::json!(trade.tags));
        assert_eq!(parsed["commission"], -2.0);
    }

    #[test]
    fn csv_quotes_commas_and_newlines() {
        assert_eq!(csv_text("plain"), "plain");
        assert_eq!(csv_text("a,b"), "\"a,b\"");
        assert_eq!(csv_text("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_text("two\nlines"), "\"two\nlines\"");
        // Formula-neutralised only for text; a negative number never is.
        assert_eq!(
            csv_text("=HYPERLINK(\"http://x\",\"y\")"),
            "\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\""
        );
        assert_eq!(csv_text("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
        assert_eq!(csv_text("-42"), "'-42");
        assert_eq!(csv_text("@SUM(A1)"), "'@SUM(A1)");
        // Leading whitespace before a formula trigger is still a formula.
        assert_eq!(csv_text(" =SUM(A1)"), "' =SUM(A1)");
        assert_eq!(csv_text("\n=SUM(A1)"), "\"'\n=SUM(A1)\"");
    }

    #[test]
    fn obsidian_filenames_are_safe_breadcrumbs() {
        let mut trade = sample();
        trade.symbol = "../EVIL\n../x".to_owned();
        let name = filename(&trade);
        assert!(!name.contains('/'), "{name}");
        assert!(!name.contains('\\'), "{name}");
        assert!(!name.contains('\n'), "{name}");
        assert!(!name.contains(".."), "{name}");
        assert!(name.ends_with(".md"), "{name}");
    }
}
