//! Journal export formatting and store-only zip (docs/ROADMAP.md -> 42.12, 67.4).

/// One row as the export sees it; prices are already display numbers.
pub struct ExportTrade {
    pub id: String,
    pub account: String,
    pub symbol: String,
    pub side: String,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub lots: f64,
    pub entry: f64,
    pub exit: Option<f64>,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub gross: f64,
    pub commission: f64,
    pub swap: f64,
    pub net: f64,
    pub r: Option<f64>,
    pub mae: Option<f64>,
    pub mfe: Option<f64>,
    pub session: Option<String>,
    pub weekday: Option<i64>,
    pub setup: Option<String>,
    pub rating: Option<i64>,
    pub starred: bool,
    pub source: String,
    pub tags: Vec<String>,
    pub notes: Vec<String>,
    pub attachments: Vec<(String, Vec<u8>)>,
}

pub fn iso(seconds: Option<i64>) -> String {
    seconds
        .and_then(|value| chrono::DateTime::<chrono::Utc>::from_timestamp(value, 0))
        .map(|value| value.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

pub fn stamp(seconds: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
        .map(|value| value.format("%Y-%m-%d %H%M").to_string())
        .unwrap_or_else(|| seconds.to_string())
}

pub fn number(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.5}")).unwrap_or_default()
}

/// Text that a spreadsheet would evaluate as a formula. The `'` prefix makes
/// Excel and LibreOffice render it as text; numeric columns never go through
/// here, so a negative number stays a number (43.1).
pub fn csv_text(value: &str) -> String {
    let trimmed = value.trim_start_matches([' ', '\t', '\r', '\n']);
    let starts_control = value.starts_with(['\t', '\r', '\n']);
    let neutralised = if starts_control || trimmed.starts_with(['=', '+', '-', '@']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if neutralised.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralised.replace('"', "\"\""))
    } else {
        neutralised
    }
}

/// A string as JSON: valid YAML, so `: `, `#`, a comma or a newline in a
/// label, symbol, setup or tag cannot break the frontmatter (43.1).
pub fn yaml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

pub fn markdown(trade: &ExportTrade, assets: &[String]) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("id: {}\n", yaml_string(&trade.id)));
    out.push_str(&format!("account: {}\n", yaml_string(&trade.account)));
    out.push_str(&format!("symbol: {}\n", yaml_string(&trade.symbol)));
    out.push_str(&format!("side: {}\n", yaml_string(&trade.side)));
    out.push_str(&format!("opened: {}\n", iso(Some(trade.opened_at))));
    out.push_str(&format!("closed: {}\n", iso(trade.closed_at)));
    out.push_str(&format!("lots: {:.2}\n", trade.lots));
    out.push_str(&format!("entry: {:.5}\n", trade.entry));
    out.push_str(&format!("exit: {}\n", number(trade.exit)));
    out.push_str(&format!("stop: {}\n", number(trade.stop)));
    out.push_str(&format!("take: {}\n", number(trade.take)));
    out.push_str(&format!("gross: {:.2}\n", trade.gross));
    out.push_str(&format!("commission: {:.2}\n", trade.commission));
    out.push_str(&format!("swap: {:.2}\n", trade.swap));
    out.push_str(&format!("net: {:.2}\n", trade.net));
    out.push_str(&format!("r: {}\n", number(trade.r)));
    out.push_str(&format!("mae: {}\n", number(trade.mae)));
    out.push_str(&format!("mfe: {}\n", number(trade.mfe)));
    out.push_str(&format!(
        "session: {}\n",
        yaml_string(trade.session.as_deref().unwrap_or(""))
    ));
    out.push_str(&format!(
        "weekday: {}\n",
        trade.weekday.map(|day| day.to_string()).unwrap_or_default()
    ));
    out.push_str(&format!(
        "setup: {}\n",
        yaml_string(trade.setup.as_deref().unwrap_or(""))
    ));
    out.push_str(&format!(
        "rating: {}\n",
        trade
            .rating
            .map(|rating| rating.to_string())
            .unwrap_or_default()
    ));
    out.push_str(&format!("starred: {}\n", trade.starred));
    out.push_str(&format!("source: {}\n", yaml_string(&trade.source)));
    out.push_str(&format!(
        "tags: {}\n",
        serde_json::to_string(&trade.tags).unwrap_or_else(|_| "[]".to_owned())
    ));
    out.push_str("---\n\n");
    out.push_str(&format!(
        "# {} {} — {}\n\n",
        trade.symbol,
        trade.side,
        stamp(trade.opened_at)
    ));
    out.push_str(&trade.notes.join("\n\n"));
    if !trade.notes.is_empty() {
        out.push('\n');
    }
    for asset in assets {
        out.push_str(&format!("\n![[assets/{asset}]]"));
    }
    if !assets.is_empty() {
        out.push('\n');
    }
    out
}

/// One safe path component for a zip entry or Obsidian link: no separators,
/// no `..`, no control characters, and a bounded length. Characters outside
/// the safe set collapse into `_`; dots are kept only inside a name so an
/// extension like `.png` survives.
pub fn safe_component(value: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if out.len() >= max {
            break;
        }
        let mapped = if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch
        } else if ch == '.' && !out.is_empty() && !out.ends_with('.') && !out.ends_with('_') {
            '.'
        } else if out.ends_with('_') || out.is_empty() {
            continue;
        } else {
            '_'
        };
        out.push(mapped);
    }
    let trimmed = out.trim_matches(|ch| ch == '_' || ch == '.').to_owned();
    if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed
    }
}

pub fn filename(trade: &ExportTrade) -> String {
    format!(
        "{} {} {} {}.md",
        stamp(trade.opened_at),
        safe_component(&trade.symbol, 40),
        safe_component(&trade.side, 12),
        safe_component(&trade.id, 40)
    )
}

pub fn csv(trades: &[ExportTrade]) -> String {
    let mut out = String::from(
        "id,account,symbol,side,opened,closed,lots,entry,exit,stop,take,gross,commission,swap,net,r,mae,mfe,session,weekday,setup,rating,starred,source,tags,notes\n",
    );
    for trade in trades {
        // (value, is text): only text is neutralised, numeric columns keep
        // their sign and are never prefixed.
        let fields: Vec<(String, bool)> = vec![
            (trade.id.clone(), true),
            (trade.account.clone(), true),
            (trade.symbol.clone(), true),
            (trade.side.clone(), true),
            (iso(Some(trade.opened_at)), true),
            (iso(trade.closed_at), true),
            (format!("{:.2}", trade.lots), false),
            (format!("{:.5}", trade.entry), false),
            (number(trade.exit), false),
            (number(trade.stop), false),
            (number(trade.take), false),
            (format!("{:.2}", trade.gross), false),
            (format!("{:.2}", trade.commission), false),
            (format!("{:.2}", trade.swap), false),
            (format!("{:.2}", trade.net), false),
            (number(trade.r), false),
            (number(trade.mae), false),
            (number(trade.mfe), false),
            (trade.session.clone().unwrap_or_default(), true),
            (
                trade.weekday.map(|day| day.to_string()).unwrap_or_default(),
                false,
            ),
            (trade.setup.clone().unwrap_or_default(), true),
            (
                trade
                    .rating
                    .map(|rating| rating.to_string())
                    .unwrap_or_default(),
                false,
            ),
            (trade.starred.to_string(), false),
            (trade.source.clone(), true),
            (trade.tags.join("; "), true),
            (trade.notes.join("\n\n"), true),
        ];
        let mut cells = Vec::with_capacity(fields.len());
        for (value, text) in &fields {
            cells.push(if *text {
                csv_text(value)
            } else {
                value.clone()
            });
        }
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Exports are held in memory once; refuse anything larger instead of
/// growing without bound. `ponytail: bounded in-memory zip, stream it if real
/// journals outgrow 64 MiB`.
pub const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;

/// A store-only zip (no compression): the exports are small and every unzip
/// accepts it without a compression dependency.
pub fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(files.len())
        .map_err(|_| "too many files in one journal export".to_owned())?;
    let total: usize = files.iter().map(|(_, data)| data.len()).sum();
    if total > MAX_EXPORT_BYTES {
        return Err("the journal export is too large; filter it".to_owned());
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in files {
        let offset =
            u32::try_from(out.len()).map_err(|_| "the journal export is too large".to_owned())?;
        let crc = crc32(data);
        let size =
            u32::try_from(data.len()).map_err(|_| "the journal export is too large".to_owned())?;
        let name = name.as_bytes();
        let name_len = u16::try_from(name.len())
            .map_err(|_| "a journal export entry name is too long".to_owned())?;
        out.extend_from_slice(&0x0403_4B50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0x0800_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0x0021_u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4B50_u32.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes());
        central.extend_from_slice(&0x0800_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0x0021_u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let cd_offset =
        u32::try_from(out.len()).map_err(|_| "the journal export is too large".to_owned())?;
    let central_len =
        u32::try_from(central.len()).map_err(|_| "the journal export is too large".to_owned())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4B50_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    Ok(out)
}
