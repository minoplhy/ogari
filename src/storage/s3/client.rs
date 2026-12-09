// SPDX-License-Identifier: MIT
//! The bucket client: request building/signing, single-request object operations and
//! listing with pagination guards.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use super::sigv4::{self, Credentials, EMPTY_SHA256, UNSIGNED_PAYLOAD};
use super::{S3Error, xml};
use crate::config::S3Config;
use crate::util::{amz_dates, now, sha256_hex};

/// Object metadata set on upload/copy.
#[derive(Debug, Clone, Default)]
pub struct ObjectMeta {
    pub content_type: String,
    pub cache_control: Option<String>,
    pub content_disposition: Option<String>,
}

impl ObjectMeta {
    pub(super) fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![("content-type".to_string(), self.content_type.clone())];
        if let Some(c) = &self.cache_control {
            h.push(("cache-control".into(), c.clone()));
        }
        if let Some(d) = &self.content_disposition {
            h.push(("content-disposition".into(), d.clone()));
        }
        h
    }
}

#[derive(Debug, Clone)]
pub struct HeadInfo {
    pub size: u64,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ListedObject {
    /// Key relative to the prefix.
    pub key: String,
    pub size: u64,
    pub last_modified: String,
}

/// Result of sampling object versions (B2 keeps old versions unless lifecycle says no).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct VersionSample {
    pub sampled: usize,
    pub noncurrent_versions: usize,
    pub delete_markers: usize,
}

/// Client for one bucket.
pub struct Bucket {
    cfg: S3Config,
    agent: ureq::Agent,
    /// `host[:port]` of the endpoint.
    endpoint_host: String,
    scheme: String,
}

pub(super) enum Body<'a> {
    Empty,
    Bytes(&'a [u8]),
    Reader(Box<dyn Read + Send + 'a>, u64),
}

impl Bucket {
    pub fn new(cfg: S3Config) -> Result<Self, String> {
        let u = url::Url::parse(&cfg.endpoint).map_err(|e| format!("S3 endpoint: {e}"))?;
        let host = u.host_str().ok_or("S3 endpoint has no host")?.to_string();
        let endpoint_host = match u.port() {
            Some(p) => format!("{host}:{p}"),
            None => host,
        };
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(300))
            .timeout_write(Duration::from_secs(300))
            .user_agent(concat!("ogari/", env!("CARGO_PKG_VERSION")))
            .build();
        Ok(Self {
            scheme: u.scheme().to_string(),
            cfg,
            agent,
            endpoint_host,
        })
    }

    /// Full bucket key for a prefix-relative key.
    pub fn full_key(&self, rel: &str) -> String {
        format!("{}{rel}", self.cfg.prefix)
    }

    pub fn prefix(&self) -> &str {
        &self.cfg.prefix
    }

    /// (url without query, canonical path, host) for a full key (may be empty).
    fn target(&self, full_key: &str) -> (String, String, String) {
        let enc = sigv4::uri_encode(full_key, false);
        let (host, path) = if self.cfg.path_style {
            (
                self.endpoint_host.clone(),
                format!("/{}/{enc}", sigv4::uri_encode(&self.cfg.bucket, true)),
            )
        } else {
            (
                format!("{}.{}", self.cfg.bucket, self.endpoint_host),
                format!("/{enc}"),
            )
        };
        (format!("{}://{host}{path}", self.scheme), path, host)
    }

    /// Sign and send one request.
    pub(super) fn send(
        &self,
        method: &str,
        full_key: &str,
        query: &[(String, String)],
        extra_headers: Vec<(String, String)>,
        body: Body<'_>,
    ) -> Result<ureq::Response, S3Error> {
        let (base, path, host) = self.target(full_key);
        let payload_hash = match &body {
            Body::Empty => EMPTY_SHA256.to_string(),
            Body::Bytes(b) => sha256_hex(b),
            Body::Reader(..) => UNSIGNED_PAYLOAD.to_string(),
        };
        let (amz_date, _) = amz_dates(now());
        let mut headers = extra_headers;
        headers.push(("host".into(), host));
        headers.push(("x-amz-date".into(), amz_date.clone()));
        headers.push(("x-amz-content-sha256".into(), payload_hash.clone()));
        let auth = sigv4::authorization(
            &Credentials {
                access_key: &self.cfg.access_key,
                secret_key: &self.cfg.secret_key,
                region: &self.cfg.region,
                service: "s3",
            },
            &sigv4::Request {
                method,
                path: &path,
                query,
                headers: &headers,
                payload_hash: &payload_hash,
                amz_date: &amz_date,
            },
        );
        let qs = sigv4::canonical_query(query);
        let url = if qs.is_empty() {
            base
        } else {
            format!("{base}?{qs}")
        };
        let mut req = self.agent.request(method, &url).set("authorization", &auth);
        for (k, v) in &headers {
            if k != "host" {
                req = req.set(k, v);
            }
        }
        let res = match body {
            Body::Empty => req.call(),
            Body::Bytes(b) => req.send_bytes(b),
            Body::Reader(r, len) => req.set("content-length", &len.to_string()).send(r),
        };
        match res {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(status, r)) => {
                let text = r.into_string().unwrap_or_default();
                Err(S3Error::new(
                    status,
                    xml::text(&text, "Code").unwrap_or_else(|| format!("HTTP{status}")),
                    xml::text(&text, "Message").unwrap_or_default(),
                ))
            }
            Err(ureq::Error::Transport(t)) => Err(S3Error::new(0, "transport", t.to_string())),
        }
    }

    /// Origin (`scheme://host[:port]`) browsers talk to for presigned requests, taken
    /// from a real presigned URL so it can never differ from what the browser contacts.
    pub fn browser_origin(&self) -> String {
        let probe = self.presign_put("ogari-origin-probe", &ObjectMeta::default(), 0, 60);
        url::Url::parse(&probe)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default()
    }

    /// Build a presigned URL. `headers` are the headers the client must send unchanged
    /// (`host` is added). Valid for `ttl_secs`.
    pub(super) fn presign(
        &self,
        method: &str,
        full_key: &str,
        query: &[(String, String)],
        mut headers: Vec<(String, String)>,
        ttl_secs: u64,
    ) -> String {
        let (base, path, host) = self.target(full_key);
        headers.push(("host".into(), host));
        let (amz_date, _) = amz_dates(now());
        let q = sigv4::presign_query(
            &Credentials {
                access_key: &self.cfg.access_key,
                secret_key: &self.cfg.secret_key,
                region: &self.cfg.region,
                service: "s3",
            },
            &sigv4::Request {
                method,
                path: &path,
                query,
                headers: &headers,
                payload_hash: UNSIGNED_PAYLOAD,
                amz_date: &amz_date,
            },
            ttl_secs.clamp(1, 7 * 24 * 3600),
        );
        format!("{base}?{}", sigv4::canonical_query(&q))
    }

    /// Presigned single PUT. The browser must send exactly `meta`'s headers and a body of
    /// exactly `len` bytes (`content-length` is signed).
    pub fn presign_put(&self, rel: &str, meta: &ObjectMeta, len: u64, ttl_secs: u64) -> String {
        let mut h = meta.headers();
        h.push(("content-length".into(), len.to_string()));
        self.presign("PUT", &self.full_key(rel), &[], h, ttl_secs)
    }

    /// Ask the bucket whether a browser at `origin` may PUT with `headers` (CORS
    /// preflight). Returns a human-readable problem, or `None` when it looks fine.
    pub fn cors_problem(&self, origin: &str, headers: &[&str]) -> Option<String> {
        let (url, _, _) = self.target(&self.full_key("ogari-cors-check"));
        let res = self
            .agent
            .request("OPTIONS", &url)
            .set("origin", origin)
            .set("access-control-request-method", "PUT")
            .set("access-control-request-headers", &headers.join(","))
            .call();
        let r = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Some(format!("CORS check failed: {e}")),
        };
        let allow_origin = r.header("access-control-allow-origin").unwrap_or("");
        if allow_origin != "*" && !allow_origin.eq_ignore_ascii_case(origin) {
            return Some(format!(
                "the bucket does not allow browser uploads from {origin} (no CORS rule)"
            ));
        }
        let methods = r
            .header("access-control-allow-methods")
            .unwrap_or("")
            .to_ascii_uppercase();
        if !methods.split(',').any(|m| m.trim() == "PUT") {
            return Some("the bucket's CORS rule does not allow PUT".into());
        }
        let allowed = r
            .header("access-control-allow-headers")
            .unwrap_or("")
            .to_ascii_lowercase();
        let all = allowed.split(',').map(str::trim).collect::<Vec<_>>();
        if !all.contains(&"*") {
            for h in headers {
                if !all.contains(&h.to_ascii_lowercase().as_str()) {
                    return Some(format!(
                        "the bucket's CORS rule does not allow the {h} header"
                    ));
                }
            }
        }
        None
    }

    /// Upload a local file with a single PUT (streamed).
    pub fn put_file(
        &self,
        rel: &str,
        path: &Path,
        len: u64,
        meta: &ObjectMeta,
    ) -> Result<(), S3Error> {
        let f = std::fs::File::open(path).map_err(|e| S3Error::new(0, "io", e.to_string()))?;
        self.send(
            "PUT",
            &self.full_key(rel),
            &[],
            meta.headers(),
            Body::Reader(Box::new(f.take(len)), len),
        )
        .map(drop)
    }

    /// Upload an in-memory object (thumbnails).
    pub fn put_bytes(&self, rel: &str, bytes: &[u8], meta: &ObjectMeta) -> Result<(), S3Error> {
        self.send(
            "PUT",
            &self.full_key(rel),
            &[],
            meta.headers(),
            Body::Bytes(bytes),
        )
        .map(drop)
    }

    /// Download an object into `dest`, refusing anything above `max_bytes`.
    pub fn get_to_file(&self, rel: &str, dest: &Path, max_bytes: u64) -> Result<u64, S3Error> {
        let r = self.send("GET", &self.full_key(rel), &[], Vec::new(), Body::Empty)?;
        let io = |e: std::io::Error| S3Error::new(0, "io", e.to_string());
        let mut f = std::fs::File::create(dest).map_err(io)?;
        let n = std::io::copy(&mut r.into_reader().take(max_bytes + 1), &mut f).map_err(io)?;
        if n > max_bytes {
            let _ = std::fs::remove_file(dest);
            return Err(S3Error::new(
                0,
                "too_large",
                "object exceeds download limit",
            ));
        }
        Ok(n)
    }

    /// `None` when the object does not exist.
    pub fn head(&self, rel: &str) -> Result<Option<HeadInfo>, S3Error> {
        match self.send("HEAD", &self.full_key(rel), &[], Vec::new(), Body::Empty) {
            Ok(r) => Ok(Some(HeadInfo {
                size: r
                    .header("content-length")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                content_type: r.header("content-type").map(str::to_string),
            })),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Delete an object; deleting a missing object succeeds.
    pub fn delete(&self, rel: &str) -> Result<(), S3Error> {
        match self.send("DELETE", &self.full_key(rel), &[], Vec::new(), Body::Empty) {
            Ok(_) => Ok(()),
            Err(e) if e.status == 404 => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Rewrite an object's metadata in place (server-side copy onto itself).
    pub fn copy_replace_meta(&self, rel: &str, meta: &ObjectMeta) -> Result<(), S3Error> {
        self.copy_object(rel, rel, meta)
    }

    /// Server-side copy `src` → `dst` with fresh metadata (the source is kept).
    pub fn copy_object(&self, src: &str, dst: &str, meta: &ObjectMeta) -> Result<(), S3Error> {
        let source = format!(
            "/{}/{}",
            self.cfg.bucket,
            sigv4::uri_encode(&self.full_key(src), false)
        );
        let full = self.full_key(dst);
        let mut h = meta.headers();
        h.push(("x-amz-copy-source".into(), source));
        h.push(("x-amz-metadata-directive".into(), "REPLACE".into()));
        let r = self.send("PUT", &full, &[], h, Body::Empty)?;
        let text = r.into_string().unwrap_or_default();
        if text.contains("<Error>") {
            return Err(S3Error::new(
                200,
                xml::text(&text, "Code").unwrap_or_default(),
                "copy failed",
            ));
        }
        Ok(())
    }

    /// One `ListObjectsV2` page: (objects, next continuation token if truncated).
    pub fn list_page(
        &self,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<ListedObject>, Option<String>), S3Error> {
        let mut q = vec![
            ("list-type".to_string(), "2".to_string()),
            ("max-keys".to_string(), max_keys.to_string()),
        ];
        if !self.cfg.prefix.is_empty() {
            q.push(("prefix".into(), self.cfg.prefix.clone()));
        }
        if let Some(t) = token {
            q.push(("continuation-token".into(), t.to_string()));
        }
        let text = self
            .send("GET", "", &q, Vec::new(), Body::Empty)?
            .into_string()
            .unwrap_or_default();
        let mut out = Vec::new();
        for c in xml::blocks(&text, "Contents") {
            let Some(key) = xml::text(c, "Key") else {
                continue;
            };
            let Some(rel) = key.strip_prefix(self.cfg.prefix.as_str()) else {
                continue;
            };
            out.push(ListedObject {
                key: rel.to_string(),
                size: xml::text(c, "Size")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                last_modified: xml::text(c, "LastModified").unwrap_or_default(),
            });
        }
        let truncated = xml::text(&text, "IsTruncated").is_some_and(|v| v == "true");
        let next = if truncated {
            xml::text(&text, "NextContinuationToken")
        } else {
            None
        };
        if truncated && next.is_none() {
            return Err(S3Error::new(
                200,
                "BadListing",
                "truncated listing without a continuation token",
            ));
        }
        Ok((out, next))
    }

    /// List every object under the prefix. Stops on `IsTruncated=false` and aborts if
    /// the server ever repeats a continuation token (the class of bug that made
    /// chibisafe v7 loop forever on B2).
    pub fn list_all(&self) -> Result<Vec<ListedObject>, S3Error> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        let mut token: Option<String> = None;
        loop {
            let (objs, next) = self.list_page(token.as_deref(), 1000)?;
            all.extend(objs);
            match next {
                None => return Ok(all),
                Some(t) if !seen.insert(t.clone()) => {
                    return Err(S3Error::new(
                        200,
                        "RepeatedToken",
                        "listing returned a repeated continuation token",
                    ));
                }
                Some(t) => token = Some(t),
            }
        }
    }

    /// Sample up to 1000 versions under the prefix and count non-current versions and
    /// delete markers (signs that deletes only hide data).
    pub fn sample_versions(&self) -> Result<VersionSample, S3Error> {
        let mut q = vec![
            ("versions".to_string(), String::new()),
            ("max-keys".to_string(), "1000".to_string()),
        ];
        if !self.cfg.prefix.is_empty() {
            q.push(("prefix".into(), self.cfg.prefix.clone()));
        }
        let text = self
            .send("GET", "", &q, Vec::new(), Body::Empty)?
            .into_string()
            .unwrap_or_default();
        let versions = xml::blocks(&text, "Version");
        let markers = xml::blocks(&text, "DeleteMarker");
        Ok(VersionSample {
            sampled: versions.len() + markers.len(),
            noncurrent_versions: versions
                .iter()
                .filter(|v| xml::text(v, "IsLatest").is_some_and(|l| l == "false"))
                .count(),
            delete_markers: markers.len(),
        })
    }
}
