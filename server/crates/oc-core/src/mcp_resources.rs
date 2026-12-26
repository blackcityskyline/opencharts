//! Pure MCP resource helpers (docs/ROADMAP.md -> 51.2, 67.5).

/// The indicator SDK documentation resource URI.
pub const DOC_INDICATOR_URI: &str = "ocd://docs/indicator-sdk";

/// Whether an id is safe to put in a resource URI or path.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
