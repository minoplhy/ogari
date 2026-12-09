// SPDX-License-Identifier: MIT
//! Where a thumbnail lives. Each file row remembers its own location, so changing
//! `OGARI_THUMB_STORAGE` never breaks thumbnails made earlier.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ThumbStore {
    /// `DATA_DIR/thumbs/<name>.jpg`, served by the panel at `<base>/thumbs/<name>.jpg`.
    Local,
    /// `thumbs/<name>.jpg` in the bucket, served from `OGARI_PUBLIC_URL`.
    S3,
}

impl ThumbStore {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::S3 => "s3",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "s3" => Some(Self::S3),
            _ => None,
        }
    }
}

/// Current thumbnail format version (360×270 4:3 crop, progressive 4:2:0 JPEG).
pub const THUMB_VERSION: u32 = 2;

/// Key of thumbnails made before versioned keys: `thumbs/<name>.jpg`.
pub fn legacy_thumb_key(name: &str) -> String {
    format!("thumbs/{name}.jpg")
}

/// A fresh thumbnail key `thumbs/<name>.t2-<tag>.jpg`. Every (re)generated thumbnail gets
/// a new `tag` (lower-case alphanumerics, from the caller), so its URL is new and an
/// `immutable` cache can never serve a stale image.
pub fn new_thumb_key(name: &str, tag: &str) -> String {
    format!("thumbs/{name}.t{THUMB_VERSION}-{tag}.jpg")
}

/// `t<version>[-<tag>]` (tag: lower-case alphanumerics); returns the version.
fn is_version_tag(s: &str) -> Option<u32> {
    let rest = s.strip_prefix('t')?;
    let (version, tag) = rest.split_once('-').unwrap_or((rest, ""));
    let tag_ok = tag
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) || !tag_ok {
        return None;
    }
    version.parse().ok()
}

/// Whether a thumbnail key is of the current format version.
pub fn is_current(key: &str) -> bool {
    key.strip_suffix(".jpg")
        .and_then(|k| k.rsplit_once('.'))
        .and_then(|(_, tag)| is_version_tag(tag))
        == Some(THUMB_VERSION)
}

/// File names a request for `thumbs/<file>` could belong to: `<file>` minus `.jpg`, and
/// that minus a trailing version tag. Callers must still check the row's exact key.
pub fn thumb_file_candidates(file: &str) -> Vec<String> {
    let Some(stem) = file.strip_suffix(".jpg") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some((name, tag)) = stem.rsplit_once('.')
        && is_version_tag(tag).is_some()
        && local_file_name(name).is_some()
    {
        out.push(name.to_string());
    }
    if local_file_name(stem).is_some() {
        out.push(stem.to_string());
    }
    out
}

/// File name of a local thumbnail (`<name>.jpg`) if `name` is safe to use as a path
/// component: no separators, no leading dot, limited alphabet.
pub fn local_file_name(name: &str) -> Option<String> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| format!("{name}.jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_names() {
        assert_eq!(ThumbStore::parse("LOCAL"), Some(ThumbStore::Local));
        assert_eq!(ThumbStore::parse("s3"), Some(ThumbStore::S3));
        assert_eq!(ThumbStore::parse("disk"), None);
        assert_eq!(legacy_thumb_key("aB3.png"), "thumbs/aB3.png.jpg");
        let k = new_thumb_key("aB3.png", "x7k2q9");
        assert_eq!(k, "thumbs/aB3.png.t2-x7k2q9.jpg");
        assert!(is_current(&k) && !is_current("thumbs/aB3.png.jpg"));
        // a tag starting with digits must not change the version
        assert!(is_current(&new_thumb_key("aB3.png", "5oy98u")));
        assert!(!is_current("thumbs/aB3.png.t1-abc.jpg"));
        assert_eq!(
            thumb_file_candidates("aB3.png.t2-x7k2q9.jpg"),
            vec!["aB3.png".to_string(), "aB3.png.t2-x7k2q9".to_string()]
        );
        assert_eq!(
            thumb_file_candidates("aB3.png.jpg"),
            vec!["aB3.png".to_string()]
        );
        for bad in ["../x.jpg", "a/b.jpg", ".tmp-x.jpg", "x.png", "a b.jpg"] {
            assert!(thumb_file_candidates(bad).is_empty(), "{bad}");
        }
        assert_eq!(local_file_name("aB3.png").as_deref(), Some("aB3.png.jpg"));
        for bad in ["", "../x", "a/b", ".hidden", "a\\b", "a b", "%2e%2e"] {
            assert!(local_file_name(bad).is_none(), "{bad}");
        }
    }
}
