// SPDX-License-Identifier: MIT
//! Which destinations a short link may point to. Unlike an unanchored regex, the whole
//! string is parsed: only absolute `http`/`https` URLs with a host are accepted.

/// Maximum accepted destination length.
pub const MAX_URL_LEN: usize = 2048;

/// Validate a destination URL and return its normalized form.
pub fn validate_target(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("URL is required");
    }
    if raw.len() > MAX_URL_LEN {
        return Err("URL is too long (max 2048 characters)");
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL must not contain spaces or control characters");
    }
    let u = url::Url::parse(raw).map_err(|_| "not a valid absolute URL")?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http and https URLs are allowed");
    }
    if u.host_str().is_none_or(str::is_empty) {
        return Err("URL must have a host");
    }
    let out = u.to_string();
    if out.len() > MAX_URL_LEN {
        return Err("URL is too long (max 2048 characters)");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_web_urls() {
        assert_eq!(
            validate_target("https://example.com/a?b=c#d").unwrap(),
            "https://example.com/a?b=c#d"
        );
        assert_eq!(
            validate_target(" http://example.com ").unwrap(),
            "http://example.com/"
        );
    }

    #[test]
    fn rejects_dangerous_or_malformed() {
        for bad in [
            "javascript:alert(1)",
            "javascript:alert('http://x')", // the unanchored-regex bypass
            "data:text/html,<script>",
            "ftp://example.com",
            "//example.com",
            "example.com",
            "http://",
            "https://exa mple.com",
            "file:///etc/passwd",
            "",
        ] {
            assert!(validate_target(bad).is_err(), "{bad}");
        }
        assert!(validate_target(&format!("https://e.com/{}", "a".repeat(2100))).is_err());
    }
}
