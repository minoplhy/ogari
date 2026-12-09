// SPDX-License-Identifier: MIT
//! Just enough XML for S3 responses: S3 replies are flat, attribute-free (below the
//! root) and machine-generated, so locating `<Tag>…</Tag>` pairs is reliable.

/// Inner text of every non-nested `<tag>…</tag>` block, raw (not unescaped).
pub fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        out.push(&after[..end]);
        rest = &after[end + close.len()..];
    }
    out
}

/// Unescaped text of the first `<tag>…</tag>`.
pub fn text(xml: &str, tag: &str) -> Option<String> {
    blocks(xml, tag).first().map(|s| unescape(s))
}

/// Decode the five predefined entities and numeric character references.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let ent = &tail[1..semi];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(c) = decoded {
            out.push(c);
            rest = &tail[semi + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Escape text for an XML element body.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_list_result() {
        let xml = r#"<?xml version="1.0"?><ListBucketResult xmlns="x"><IsTruncated>true</IsTruncated>
            <Contents><Key>a&amp;b.jpg</Key><Size>10</Size></Contents>
            <Contents><Key>c.png</Key><Size>20</Size></Contents>
            <NextContinuationToken>tok==</NextContinuationToken></ListBucketResult>"#;
        let c = blocks(xml, "Contents");
        assert_eq!(c.len(), 2);
        assert_eq!(text(c[0], "Key").as_deref(), Some("a&b.jpg"));
        assert_eq!(text(xml, "IsTruncated").as_deref(), Some("true"));
        assert_eq!(text(xml, "NextContinuationToken").as_deref(), Some("tok=="));
        assert_eq!(text(xml, "Missing"), None);
    }

    #[test]
    fn entities() {
        assert_eq!(
            unescape("&lt;a&gt; &#65;&#x42; &bogus; &"),
            "<a> AB &bogus; &"
        );
        assert_eq!(escape("a<&>"), "a&lt;&amp;&gt;");
    }
}
