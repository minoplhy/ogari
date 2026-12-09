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

/// Thumbnail key (same shape for both locations): `thumbs/<name>.jpg`.
pub fn thumb_key(name: &str) -> String {
    format!("thumbs/{name}.jpg")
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
        assert_eq!(thumb_key("aB3.png"), "thumbs/aB3.png.jpg");
        assert_eq!(local_file_name("aB3.png").as_deref(), Some("aB3.png.jpg"));
        for bad in ["", "../x", "a/b", ".hidden", "a\\b", "a b", "%2e%2e"] {
            assert!(local_file_name(bad).is_none(), "{bad}");
        }
    }
}
