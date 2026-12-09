// SPDX-License-Identifier: MIT
//! Content-type policy. Anything a browser could execute when opened from the CDN
//! (HTML, SVG, XML, JavaScript …) is stored as `text/plain` so it renders inert.

/// Best guess from a (lowercase) extension.
pub fn guess_from_ext(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        "json" => "application/json",
        "txt" | "log" | "md" | "csv" | "ini" | "toml" | "yaml" | "yml" | "rs" | "go" | "py" => {
            "text/plain"
        }
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "xml" => "application/xml",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        _ => return None,
    })
}

/// True for types a browser may execute or render as an active document.
pub fn is_dangerous(ct: &str) -> bool {
    let essence = essence(ct);
    matches!(
        essence.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "text/xml"
            | "application/xml"
            | "text/xsl"
            | "application/xslt+xml"
            | "application/x-shockwave-flash"
            | "multipart/x-mixed-replace"
            | "text/css"
    ) || essence.ends_with("+xml")
        || essence.contains("javascript")
        || essence.contains("ecmascript")
}

/// Lowercase `type/subtype` without parameters.
pub fn essence(ct: &str) -> String {
    ct.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_valid_mime(ct: &str) -> bool {
    let e = essence(ct);
    let Some((t, s)) = e.split_once('/') else {
        return false;
    };
    let tok = |x: &str| {
        !x.is_empty()
            && x.len() <= 100
            && x.chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    tok(t) && tok(s)
}

/// The type to store: extension guess first, then the client's declared type, then
/// `application/octet-stream`; dangerous results are neutralized to `text/plain`.
pub fn effective(declared: Option<&str>, ext: Option<&str>) -> String {
    let chosen = ext
        .and_then(guess_from_ext)
        .map(str::to_string)
        .or_else(|| declared.filter(|d| is_valid_mime(d)).map(essence))
        .unwrap_or_else(|| "application/octet-stream".to_string());
    neutralize(&chosen)
}

/// Dangerous types become `text/plain; charset=utf-8`; text types get a charset.
pub fn neutralize(ct: &str) -> String {
    if is_dangerous(ct) || essence(ct) == "text/plain" {
        "text/plain; charset=utf-8".to_string()
    } else {
        ct.to_string()
    }
}

/// Types the built-in decoder can thumbnail.
pub fn native_thumbnail(ct: &str) -> bool {
    matches!(
        essence(ct).as_str(),
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/bmp"
    )
}

/// Types only ffmpeg can thumbnail.
pub fn ffmpeg_thumbnail(ct: &str) -> bool {
    let e = essence(ct);
    e.starts_with("video/")
        || matches!(
            e.as_str(),
            "image/avif" | "image/heic" | "image/heif" | "image/tiff"
        )
}

/// `Content-Disposition: inline` with the original name (RFC 6266 + RFC 5987).
///
/// Always called with the **public (generated) name**, never the uploader's original
/// file name: the original stays private in the dashboard.
pub fn content_disposition(original: &str) -> String {
    let ascii: String = original
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in original.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    if ascii == original {
        // Plain ASCII (always the case for generated names): no encoded variant needed.
        format!("inline; filename=\"{ascii}\"")
    } else {
        format!("inline; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_types_neutralized() {
        for ct in [
            "text/html",
            "image/svg+xml",
            "application/javascript",
            "TEXT/HTML; charset=x",
            "application/xhtml+xml",
            "application/rss+xml",
            "text/xml",
        ] {
            assert!(is_dangerous(ct), "{ct}");
        }
        assert_eq!(
            effective(Some("text/html"), Some("html")),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            effective(Some("image/png"), Some("svg")),
            "text/plain; charset=utf-8"
        );
        // declared type cannot smuggle HTML past an unknown extension
        assert_eq!(
            effective(Some("text/html"), Some("bin")),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            effective(Some("text/html"), None),
            "text/plain; charset=utf-8"
        );
    }

    #[test]
    fn safe_types_kept() {
        assert_eq!(
            effective(Some("application/octet-stream"), Some("png")),
            "image/png"
        );
        assert_eq!(effective(Some("video/mp4"), None), "video/mp4");
        assert_eq!(effective(Some("garbage"), None), "application/octet-stream");
        assert_eq!(effective(None, Some("pdf")), "application/pdf");
    }

    #[test]
    fn thumbnail_kinds() {
        assert!(native_thumbnail("image/jpeg"));
        assert!(!native_thumbnail("image/avif"));
        assert!(ffmpeg_thumbnail("video/mp4"));
    }

    #[test]
    fn disposition() {
        assert_eq!(
            content_disposition("a \"b\".txt"),
            "inline; filename=\"a _b_.txt\"; filename*=UTF-8''a%20%22b%22.txt"
        );
        assert!(content_disposition("ภาพ.jpg").contains("filename*=UTF-8''%E0%B8%A0"));
        assert_eq!(
            content_disposition("aB3xQ9.png"),
            "inline; filename=\"aB3xQ9.png\""
        );
    }
}
