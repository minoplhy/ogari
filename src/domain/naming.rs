// SPDX-License-Identifier: MIT
//! File naming: random object names, extension cleaning and original-name sanitizing.

use crate::util::random_alnum;

/// The cleaned lowercase extension of `original` (`"Photo.JPG"` → `Some("jpg")`).
/// Only `[a-z0-9]{1,10}` survives; anything else means "no extension".
pub fn clean_extension(original: &str) -> Option<String> {
    let base = original.rsplit(['/', '\\']).next().unwrap_or(original);
    let (stem, ext) = base.rsplit_once('.')?;
    if stem.is_empty() {
        return None; // ".bashrc" has no extension
    }
    let ext = ext.to_ascii_lowercase();
    (1..=10).contains(&ext.len()).then_some(())?;
    ext.chars()
        .all(|c| c.is_ascii_alphanumeric())
        .then_some(ext)
}

/// A new random object name: `<random>[.<ext>]`.
pub fn generate_name(len: usize, mixed_case: bool, original: &str) -> String {
    let id = random_alnum(len, mixed_case);
    match clean_extension(original) {
        Some(ext) => format!("{id}.{ext}"),
        None => id,
    }
}

/// Keep only the final path component, drop control characters, cap at 255 chars.
pub fn sanitize_original(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base.chars().filter(|c| !c.is_control()).take(255).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Whether `s` looks like a stored file name (used by the legacy `/<name>` redirect).
pub fn is_plausible_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(clean_extension("Photo.JPG").as_deref(), Some("jpg"));
        assert_eq!(clean_extension("a.tar.gz").as_deref(), Some("gz"));
        assert_eq!(clean_extension(".bashrc"), None);
        assert_eq!(clean_extension("noext"), None);
        assert_eq!(clean_extension("x.p@p"), None);
        assert_eq!(clean_extension("x.verylongextension"), None);
        assert_eq!(clean_extension("dir.d/file"), None);
    }

    #[test]
    fn names() {
        let n = generate_name(12, true, "cat.PNG");
        assert_eq!(&n[12..], ".png", "extension is lowercased");
        assert_eq!(n.len(), 16);
        assert_eq!(generate_name(8, false, "README").len(), 8);
    }

    #[test]
    fn originals() {
        assert_eq!(sanitize_original("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_original("C:\\x\\a\u{0}b.txt"), "ab.txt");
        assert_eq!(sanitize_original("   "), "file");
        assert!(is_plausible_name("aB3x.jpg"));
        assert!(!is_plausible_name("../x"));
        assert!(!is_plausible_name(".env"));
    }
}
