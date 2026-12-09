// SPDX-License-Identifier: MIT
//! Short-link slugs: validation of custom slugs and generation of new ones.

use crate::config::SlugStyle;
use crate::domain::words::{ADJECTIVES, NOUNS};
use crate::util::{random_alnum, random_index};

/// Maximum slug length for new links (imported slugs may be up to 128).
pub const MAX_LEN: usize = 64;

/// Slugs that would be confusing or collide with well-known paths.
pub const RESERVED: &[&str] = &[
    "api",
    "static",
    "admin",
    "login",
    "logout",
    "auth",
    "delete",
    "files",
    "links",
    "account",
    "users",
    "storage",
    "health",
    "favicon.ico",
    "robots.txt",
    "index",
    "well-known",
];

/// Validate a user-chosen slug: `^[a-z0-9_-]{1,64}$` and not reserved.
pub fn validate_custom(slug: &str) -> Result<(), &'static str> {
    if slug.is_empty() || slug.len() > MAX_LEN {
        return Err("slug must be 1-64 characters");
    }
    if !slug
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err("slug may only contain a-z, 0-9, - and _");
    }
    if RESERVED.contains(&slug) {
        return Err("this slug is reserved");
    }
    Ok(())
}

/// Whether an imported slug can be served as a single path segment.
pub fn is_servable(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && slug != "."
        && slug != ".."
        && !slug.chars().any(|c| {
            c == '/' || c == '?' || c == '#' || c == '%' || c.is_control() || c.is_whitespace()
        })
}

/// Generate a slug. `attempt` grows on collisions: readable slugs get a numeric suffix
/// after a few tries, so generation always terminates quickly.
pub fn generate(style: SlugStyle, len: usize, attempt: u32) -> String {
    match style {
        SlugStyle::Uid => random_alnum(len, false),
        SlugStyle::Readable => {
            let base = format!(
                "{}-{}",
                ADJECTIVES[random_index(ADJECTIVES.len())],
                NOUNS[random_index(NOUNS.len())]
            );
            if attempt < 3 {
                base
            } else {
                format!("{base}-{}", random_alnum(2 + attempt as usize / 3, false))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_validation() {
        assert!(validate_custom("my-link_1").is_ok());
        assert!(validate_custom("").is_err());
        assert!(validate_custom("Upper").is_err());
        assert!(validate_custom("a/b").is_err());
        assert!(validate_custom("api").is_err());
        assert!(validate_custom(&"a".repeat(65)).is_err());
    }

    #[test]
    fn generation() {
        let r = generate(SlugStyle::Readable, 8, 0);
        assert!(r.contains('-'));
        assert!(validate_custom(&r).is_ok());
        assert_eq!(generate(SlugStyle::Readable, 8, 5).matches('-').count(), 2);
        let u = generate(SlugStyle::Uid, 8, 0);
        assert_eq!(u.len(), 8);
        assert!(validate_custom(&u).is_ok());
    }

    #[test]
    fn servable_imports() {
        assert!(is_servable("Old_Link"));
        assert!(!is_servable("a/b"));
        assert!(!is_servable(".."));
        assert!(!is_servable("a b"));
    }
}
