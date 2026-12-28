//! 64.5 — agent deletes need the exact current name of the object.
//! A near name is refused with the current name and the first difference.

use axum::http::StatusCode;
use serde_json::json;

use crate::auth::ApiError;

/// Compare the caller's spelling with the current name and name the difference.
pub fn require_exact(kind: &str, current: &str, given: &str) -> Result<(), ApiError> {
    if current == given {
        return Ok(());
    }
    let expected: Vec<char> = current.chars().collect();
    let got: Vec<char> = given.chars().collect();
    let prefix = expected
        .iter()
        .zip(got.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let difference = if current.to_lowercase() == given.to_lowercase() {
        "difference: only letter case differs".to_owned()
    } else if prefix == expected.len() {
        format!(
            "difference: extra suffix {:?}",
            got[prefix..].iter().collect::<String>()
        )
    } else if prefix == got.len() {
        format!(
            "difference: missing suffix {:?}",
            expected[prefix..].iter().collect::<String>()
        )
    } else {
        format!(
            "difference at character {}: expected {:?}, got {:?}",
            prefix + 1,
            expected[prefix],
            got[prefix]
        )
    };
    let message = format!("the current {kind} name is {current:?}; {given:?}: {difference}");
    let mut error = ApiError::new(StatusCode::BAD_REQUEST, "name_mismatch", message);
    // The MCP error message already carries this; the extra keeps the same
    // fields structured for clients that read them.
    error = error.with_extra(json!({
        "expected": current,
        "got": given,
        "difference": difference,
    }));
    Err(error)
}
