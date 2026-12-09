// SPDX-License-Identifier: MIT
//! AWS Signature Version 4 (header-based), as used by S3 and Backblaze B2.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::util::hex;

/// SHA-256 of the empty string.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
/// Payload marker for streamed bodies (allowed by S3/B2 over TLS).
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

/// Signing identity and scope.
pub struct Credentials<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// One request to sign. `path` must already be the canonical (URI-encoded) path;
/// `query` holds raw pairs; `headers` holds every header to sign (names any case).
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a [(String, String)],
    pub headers: &'a [(String, String)],
    pub payload_hash: &'a str,
    pub amz_date: &'a str,
}

/// RFC 3986 encoding of everything except unreserved characters; `/` optionally kept.
pub fn uri_encode(s: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (b == b'/' && !encode_slash)
        {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Canonical query string: encoded pairs sorted by key, then value.
pub fn canonical_query(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    // HMAC accepts keys of any length; new_from_slice cannot fail.
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Returns `(canonical_request, signed_headers)`.
pub fn canonical_request(req: &Request<'_>) -> (String, String) {
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .map(|(k, v)| {
            (
                k.to_ascii_lowercase(),
                v.split_whitespace().collect::<Vec<_>>().join(" "),
            )
        })
        .collect();
    headers.sort();
    let canonical_headers: String = headers.iter().fold(String::new(), |mut acc, (k, v)| {
        acc.push_str(k);
        acc.push(':');
        acc.push_str(v);
        acc.push('\n');
        acc
    });
    let signed = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let creq = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        req.method,
        req.path,
        canonical_query(req.query),
        canonical_headers,
        signed,
        req.payload_hash
    );
    (creq, signed)
}

/// Credential scope `date/region/service/aws4_request`.
fn scope(creds: &Credentials<'_>, amz_date: &str) -> String {
    format!(
        "{}/{}/{}/aws4_request",
        &amz_date[..8],
        creds.region,
        creds.service
    )
}

/// Signature over a canonical request.
fn signature(creds: &Credentials<'_>, amz_date: &str, creq: &str) -> String {
    let date = &amz_date[..8];
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{}\n{}",
        scope(creds, amz_date),
        hex(&Sha256::digest(creq.as_bytes()))
    );
    let k_date = hmac(
        format!("AWS4{}", creds.secret_key).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac(&k_date, creds.region.as_bytes());
    let k_service = hmac(&k_region, creds.service.as_bytes());
    let k_signing = hmac(&k_service, b"aws4_request");
    hex(&hmac(&k_signing, string_to_sign.as_bytes()))
}

/// The `Authorization` header value.
pub fn authorization(creds: &Credentials<'_>, req: &Request<'_>) -> String {
    let (creq, signed) = canonical_request(req);
    let signature = signature(creds, req.amz_date, &creq);
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={signed}, Signature={signature}",
        creds.access_key,
        scope(creds, req.amz_date)
    )
}

/// Query-string authentication (a presigned URL). `req.query` holds the request's own
/// parameters (e.g. `partNumber`); `req.headers` must include `host` and every header
/// the client will be required to send unchanged. Returns the complete query, including
/// `X-Amz-Signature`. The payload is always `UNSIGNED-PAYLOAD`.
pub fn presign_query(
    creds: &Credentials<'_>,
    req: &Request<'_>,
    expires_secs: u64,
) -> Vec<(String, String)> {
    let mut names: Vec<String> = req
        .headers
        .iter()
        .map(|(k, _)| k.to_ascii_lowercase())
        .collect();
    names.sort();
    let mut query: Vec<(String, String)> = req.query.to_vec();
    query.extend([
        (
            "X-Amz-Algorithm".to_string(),
            "AWS4-HMAC-SHA256".to_string(),
        ),
        (
            "X-Amz-Credential".to_string(),
            format!("{}/{}", creds.access_key, scope(creds, req.amz_date)),
        ),
        ("X-Amz-Date".to_string(), req.amz_date.to_string()),
        ("X-Amz-Expires".to_string(), expires_secs.to_string()),
        ("X-Amz-SignedHeaders".to_string(), names.join(";")),
    ]);
    let (creq, _) = canonical_request(&Request {
        query: &query,
        payload_hash: UNSIGNED_PAYLOAD,
        ..*req
    });
    let sig = signature(creds, req.amz_date, &creq);
    query.push(("X-Amz-Signature".to_string(), sig));
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    fn sig(auth: &str) -> &str {
        auth.rsplit("Signature=").next().unwrap_or("")
    }

    /// AWS `SigV4` test suite: `get-vanilla`.
    #[test]
    fn aws_suite_get_vanilla() {
        let creds = Credentials {
            access_key: "AKIDEXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            region: "us-east-1",
            service: "service",
        };
        let headers = h(&[
            ("Host", "example.amazonaws.com"),
            ("X-Amz-Date", "20150830T123600Z"),
        ]);
        let req = Request {
            method: "GET",
            path: "/",
            query: &[],
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20150830T123600Z",
        };
        let auth = authorization(&creds, &req);
        assert!(auth.contains("Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request"));
        assert!(auth.contains("SignedHeaders=host;x-amz-date,"));
        assert_eq!(
            sig(&auth),
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    const S3_AK: &str = "AKIAIOSFODNN7EXAMPLE";
    const S3_SK: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

    fn s3_creds() -> Credentials<'static> {
        Credentials {
            access_key: S3_AK,
            secret_key: S3_SK,
            region: "us-east-1",
            service: "s3",
        }
    }

    /// S3 documentation example: GET Object with a Range header.
    #[test]
    fn s3_doc_get_object() {
        let headers = h(&[
            ("host", "examplebucket.s3.amazonaws.com"),
            ("range", "bytes=0-9"),
            ("x-amz-content-sha256", EMPTY_SHA256),
            ("x-amz-date", "20130524T000000Z"),
        ]);
        let req = Request {
            method: "GET",
            path: "/test.txt",
            query: &[],
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20130524T000000Z",
        };
        assert_eq!(
            sig(&authorization(&s3_creds(), &req)),
            "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    /// S3 documentation example: PUT Object (path needs encoding of `$`).
    #[test]
    fn s3_doc_put_object() {
        let payload = "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072";
        let headers = h(&[
            ("date", "Fri, 24 May 2013 00:00:00 GMT"),
            ("host", "examplebucket.s3.amazonaws.com"),
            ("x-amz-content-sha256", payload),
            ("x-amz-date", "20130524T000000Z"),
            ("x-amz-storage-class", "REDUCED_REDUNDANCY"),
        ]);
        let path = format!("/{}", uri_encode("test$file.text", false));
        assert_eq!(path, "/test%24file.text");
        let req = Request {
            method: "PUT",
            path: &path,
            query: &[],
            headers: &headers,
            payload_hash: payload,
            amz_date: "20130524T000000Z",
        };
        assert_eq!(
            sig(&authorization(&s3_creds(), &req)),
            "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
        );
    }

    /// S3 documentation example: GET Bucket (list objects) with query parameters.
    #[test]
    fn s3_doc_list_objects() {
        let headers = h(&[
            ("host", "examplebucket.s3.amazonaws.com"),
            ("x-amz-content-sha256", EMPTY_SHA256),
            ("x-amz-date", "20130524T000000Z"),
        ]);
        let query = h(&[("prefix", "J"), ("max-keys", "2")]);
        let req = Request {
            method: "GET",
            path: "/",
            query: &query,
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20130524T000000Z",
        };
        assert_eq!(canonical_query(&query), "max-keys=2&prefix=J");
        assert_eq!(
            sig(&authorization(&s3_creds(), &req)),
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
        );
    }

    /// S3 documentation example: presigned GET URL valid for 86400 seconds.
    #[test]
    fn s3_doc_presigned_url() {
        let headers = h(&[("host", "examplebucket.s3.amazonaws.com")]);
        let req = Request {
            method: "GET",
            path: "/test.txt",
            query: &[],
            headers: &headers,
            payload_hash: UNSIGNED_PAYLOAD,
            amz_date: "20130524T000000Z",
        };
        let q = presign_query(&s3_creds(), &req, 86400);
        let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("X-Amz-SignedHeaders"), Some("host"));
        assert_eq!(
            get("X-Amz-Credential"),
            Some("AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request")
        );
        assert_eq!(
            get("X-Amz-Signature"),
            Some("aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404")
        );
    }

    #[test]
    fn encoding() {
        assert_eq!(uri_encode("a b/c~d", false), "a%20b/c~d");
        assert_eq!(uri_encode("a b/c", true), "a%20b%2Fc");
        assert_eq!(uri_encode("ภ", true), "%E0%B8%A0");
    }
}
