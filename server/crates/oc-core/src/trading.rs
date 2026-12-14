//! Trading unlock: the cookie and the PIN rules (docs/ROADMAP.md → 39.3,
//! moved here by 67.3).
//!
//! Argon2, the unlock row and the kill switch are the server's; what is here
//! is the shape of the cookie and the rule a PIN has to satisfy, so the
//! browser's copy of the contract cannot drift from the server's.

/// The unlock cookie's name.
pub const COOKIE: &str = "ocd_trading";
/// A PIN shorter than this is refused.
pub const MIN_PIN_DIGITS: usize = 6;

/// The unlock token out of the `Cookie` header values. The first value wins;
/// a malformed pair is skipped rather than aborting the search.
pub fn trading_cookie<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<String> {
    values
        .into_iter()
        .flat_map(|value| value.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == COOKIE).then(|| value.to_owned())
        })
}

/// The `Set-Cookie` value that issues (or, with `max_age = 0`, revokes) the
/// unlock token. `HttpOnly` keeps it out of scripts; `Secure` is why the site
/// is served over TLS.
pub fn pin_cookie(token: &str, max_age: i64) -> String {
    format!("{COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age}")
}

/// The PIN rule: at least six digits, nothing else.
pub fn validate_pin(pin: &str) -> Result<(), String> {
    if pin.len() < MIN_PIN_DIGITS || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("the PIN must be at least 6 digits".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 39.3: the token is read from the cookie with that name, whoever else
    /// shares the header, and a malformed pair cannot hide it.
    #[test]
    fn the_unlock_cookie_is_found_among_others() {
        assert_eq!(
            trading_cookie(["theme=dark; ocd_trading=abc123"]).as_deref(),
            Some("abc123")
        );
        assert_eq!(
            trading_cookie(["theme=dark", "ocd_trading=abc123; x=1"]).as_deref(),
            Some("abc123")
        );
        assert_eq!(trading_cookie(["theme=dark; junk"]), None);
        assert_eq!(trading_cookie(["ocd_session=abc"]), None);
        assert_eq!(trading_cookie([]), None);
    }

    /// 39.3: the cookie is httpOnly, same-site strict and bounded in time.
    #[test]
    fn the_pin_cookie_carries_the_contract() {
        let cookie = pin_cookie("abc", 900);
        assert!(cookie.starts_with("ocd_trading=abc;"));
        for flag in ["HttpOnly", "Secure", "SameSite=Strict", "Max-Age=900"] {
            assert!(cookie.contains(flag), "{cookie} lacks {flag}");
        }
        assert!(pin_cookie("", 0).contains("Max-Age=0"));
    }

    /// 39.3: five digits, letters and an empty PIN are refused at the boundary.
    #[test]
    fn a_pin_is_six_digits_and_nothing_else() {
        assert!(validate_pin("123456").is_ok());
        assert!(validate_pin("12345").is_err());
        assert!(validate_pin("12345a").is_err());
        assert!(validate_pin("").is_err());
    }
}
