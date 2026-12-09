// SPDX-License-Identifier: MIT
//! In-process S3 mock (path-style) with the operations OGARI uses, plus knobs to
//! simulate small listing pages and B2's repeated-continuation-token failure mode.
//!
//! Presigned (query-authenticated) requests are verified for real: the signature is
//! recomputed with OGARI's `SigV4` code and the mock's secret key, the expiry is
//! enforced, and every signed header (including `content-length`) must match. CORS
//! preflight is answered unless `deny_cors` is set.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};

#[derive(Clone, Debug)]
pub struct Obj {
    pub data: Vec<u8>,
    pub content_type: String,
    pub cache_control: Option<String>,
    pub content_disposition: Option<String>,
}

/// In-progress multipart upload: (key, metadata, parts).
type Upload = (String, Obj, BTreeMap<u32, Vec<u8>>);

#[derive(Default)]
pub struct S3State {
    pub objects: Mutex<BTreeMap<String, Obj>>,
    uploads: Mutex<HashMap<String, Upload>>,
    pub page_size: AtomicUsize,
    pub repeat_token: AtomicBool,
    /// Answer CORS preflights without the allow headers (bucket has no CORS rule).
    pub deny_cors: AtomicBool,
    /// Presigned requests accepted / refused (for assertions).
    pub presigned_ok: AtomicUsize,
    pub presigned_refused: AtomicUsize,
    next_id: AtomicUsize,
}

impl S3State {
    pub fn put(&self, key: &str, data: &[u8], ct: &str) {
        self.objects.lock().unwrap().insert(
            key.to_string(),
            Obj {
                data: data.to_vec(),
                content_type: ct.to_string(),
                cache_control: None,
                content_disposition: None,
            },
        );
    }
    pub fn get(&self, key: &str) -> Option<Obj> {
        self.objects.lock().unwrap().get(key).cloned()
    }
    pub fn remove(&self, key: &str) {
        self.objects.lock().unwrap().remove(key);
    }
    /// Multipart uploads started but neither completed nor aborted.
    pub fn open_uploads(&self) -> usize {
        self.uploads.lock().unwrap().len()
    }
}

fn etag_of(data: &[u8]) -> String {
    format!("\"{}\"", &ogari::util::sha256_hex(data)[..20])
}

/// Verify a presigned request: `Err(reason)` if the signature, expiry or a signed
/// header does not match.
fn verify_presigned(req: &HttpRequest) -> Result<(), String> {
    use ogari::storage::s3::sigv4;
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(req.query_string().as_bytes())
        .into_owned()
        .collect();
    let get = |k: &str| {
        pairs
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .ok_or(format!("missing {k}"))
    };
    let date = get("X-Amz-Date")?;
    let expires: i64 = get("X-Amz-Expires")?.parse().map_err(|_| "bad expires")?;
    let signed_at = ogari::util::parse_datetime(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        &date[0..4],
        &date[4..6],
        &date[6..8],
        &date[9..11],
        &date[11..13],
        &date[13..15]
    ))
    .ok_or("bad date")?;
    if ogari::util::now() > signed_at + expires {
        return Err("expired".into());
    }
    let headers: Vec<(String, String)> = get("X-Amz-SignedHeaders")?
        .split(';')
        .map(|h| {
            let v = req
                .headers()
                .get(h)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            (h.to_string(), v)
        })
        .collect();
    let own: Vec<(String, String)> = pairs
        .iter()
        .filter(|(k, _)| !k.starts_with("X-Amz-"))
        .cloned()
        .collect();
    let want = sigv4::presign_query(
        &sigv4::Credentials {
            access_key: "AK",
            secret_key: "SK",
            region: "us-east-1",
            service: "s3",
        },
        &sigv4::Request {
            method: req.method().as_str(),
            path: req.uri().path(),
            query: &own,
            headers: &headers,
            payload_hash: sigv4::UNSIGNED_PAYLOAD,
            amz_date: &date,
        },
        u64::try_from(expires).unwrap_or(0),
    );
    let want_sig = want
        .iter()
        .find(|(k, _)| k == "X-Amz-Signature")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    if get("X-Amz-Signature")? == want_sig {
        Ok(())
    } else {
        Err("signature mismatch".into())
    }
}

fn cors_preflight(req: &HttpRequest, st: &S3State) -> HttpResponse {
    let origin = req
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if st.deny_cors.load(Ordering::SeqCst) || origin.is_empty() {
        return HttpResponse::Forbidden().finish();
    }
    HttpResponse::Ok()
        .insert_header(("access-control-allow-origin", origin))
        .insert_header(("access-control-allow-methods", "GET, PUT"))
        .insert_header((
            "access-control-allow-headers",
            "content-type, cache-control, content-disposition",
        ))
        .insert_header(("access-control-expose-headers", "ETag"))
        .insert_header(("access-control-max-age", "3600"))
        .finish()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn not_found() -> HttpResponse {
    HttpResponse::NotFound()
        .content_type("application/xml")
        .body("<Error><Code>NoSuchKey</Code><Message>missing</Message></Error>")
}

fn decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("k={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// Like S3 with a CORS rule: actual responses to browsers carry the CORS headers too
/// (without them a browser can't read the status or the `ETag`).
async fn handle(req: HttpRequest, body: web::Bytes, st: web::Data<Arc<S3State>>) -> HttpResponse {
    if req.method().as_str() == "OPTIONS" {
        return cors_preflight(&req, &st);
    }
    let origin = req
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut res = serve(req, body, st.clone()).await;
    if let Some(o) = origin.filter(|_| !st.deny_cors.load(Ordering::SeqCst)) {
        let h = res.headers_mut();
        h.insert(
            actix_web::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
            o.parse().unwrap(),
        );
        h.insert(
            actix_web::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "ETag".parse().unwrap(),
        );
    }
    res
}

async fn serve(req: HttpRequest, body: web::Bytes, st: web::Data<Arc<S3State>>) -> HttpResponse {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if req.query_string().contains("X-Amz-Signature=") {
        if let Err(why) = verify_presigned(&req) {
            st.presigned_refused.fetch_add(1, Ordering::SeqCst);
            return HttpResponse::Forbidden().body(format!(
                "<Error><Code>SignatureDoesNotMatch</Code><Message>{why}</Message></Error>"
            ));
        }
        st.presigned_ok.fetch_add(1, Ordering::SeqCst);
    } else if !auth.starts_with("AWS4-HMAC-SHA256 Credential=") {
        return HttpResponse::Forbidden().body("<Error><Code>AccessDenied</Code></Error>");
    }
    let path = req.path().trim_start_matches('/').to_string();
    let (_bucket, key) = path
        .split_once('/')
        .map_or((path.as_str(), String::new()), |(b, k)| (b, decode(k)));
    let q: HashMap<String, String> = url::form_urlencoded::parse(req.query_string().as_bytes())
        .into_owned()
        .collect();
    let h = |n: &str| {
        req.headers()
            .get(n)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let method = req.method().as_str().to_string();

    match (method.as_str(), key.is_empty()) {
        ("GET", true) if q.contains_key("versions") => {
            let objs = st.objects.lock().unwrap();
            let mut x = String::from("<ListVersionsResult>");
            for k in objs.keys() {
                x.push_str(&format!(
                    "<Version><Key>{}</Key><IsLatest>true</IsLatest></Version>",
                    xml_escape(k)
                ));
            }
            x.push_str("</ListVersionsResult>");
            HttpResponse::Ok().content_type("application/xml").body(x)
        }
        ("GET", true) => {
            if st.repeat_token.load(Ordering::SeqCst) {
                return HttpResponse::Ok().content_type("application/xml").body(
                    "<ListBucketResult><IsTruncated>true</IsTruncated>\
                     <Contents><Key>loop.bin</Key><Size>1</Size></Contents>\
                     <NextContinuationToken>same</NextContinuationToken></ListBucketResult>",
                );
            }
            let page = st.page_size.load(Ordering::SeqCst).max(1);
            let prefix = q.get("prefix").cloned().unwrap_or_default();
            let after = q.get("continuation-token").cloned();
            let objs = st.objects.lock().unwrap();
            let all: Vec<(&String, &Obj)> = objs
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .filter(|(k, _)| after.as_ref().is_none_or(|a| k.as_str() > a.as_str()))
                .collect();
            let truncated = all.len() > page;
            let mut x = format!("<ListBucketResult><IsTruncated>{truncated}</IsTruncated>");
            for (k, o) in all.iter().take(page) {
                x.push_str(&format!(
                    "<Contents><Key>{}</Key><Size>{}</Size><LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents>",
                    xml_escape(k),
                    o.data.len()
                ));
            }
            if truncated {
                x.push_str(&format!(
                    "<NextContinuationToken>{}</NextContinuationToken>",
                    xml_escape(all[page - 1].0)
                ));
            }
            x.push_str("</ListBucketResult>");
            HttpResponse::Ok().content_type("application/xml").body(x)
        }
        ("HEAD", false) => match st.get(&key) {
            Some(o) => HttpResponse::Ok()
                .insert_header(("content-type", o.content_type))
                .insert_header(("x-mock-size", o.data.len().to_string()))
                .body(o.data),
            None => HttpResponse::NotFound().finish(),
        },
        ("GET", false) => match st.get(&key) {
            Some(o) => HttpResponse::Ok().content_type(o.content_type).body(o.data),
            None => not_found(),
        },
        ("DELETE", false) if q.contains_key("uploadId") => {
            st.uploads.lock().unwrap().remove(&q["uploadId"]);
            HttpResponse::NoContent().finish()
        }
        ("DELETE", false) => {
            st.remove(&key);
            HttpResponse::NoContent().finish()
        }
        ("POST", false) if q.contains_key("uploads") => {
            let id = format!("up{}", st.next_id.fetch_add(1, Ordering::SeqCst));
            let obj = Obj {
                data: Vec::new(),
                content_type: h("content-type").unwrap_or_default(),
                cache_control: h("cache-control"),
                content_disposition: h("content-disposition"),
            };
            st.uploads
                .lock()
                .unwrap()
                .insert(id.clone(), (key.clone(), obj, BTreeMap::new()));
            HttpResponse::Ok().body(format!("<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"))
        }
        ("POST", false) if q.contains_key("uploadId") => {
            let Some((k, mut obj, parts)) = st.uploads.lock().unwrap().remove(&q["uploadId"])
            else {
                return HttpResponse::NotFound().body("<Error><Code>NoSuchUpload</Code></Error>");
            };
            let text = String::from_utf8_lossy(&body).to_string();
            let listed: Vec<(u32, String)> = text
                .split("<Part>")
                .skip(1)
                .map(|p| {
                    let between = |a: &str, b: &str| {
                        p.split(a)
                            .nth(1)
                            .and_then(|r| r.split(b).next())
                            .unwrap_or("")
                            .to_string()
                    };
                    (
                        between("<PartNumber>", "</PartNumber>")
                            .parse()
                            .unwrap_or(0),
                        between("<ETag>", "</ETag>").replace("&quot;", "\""),
                    )
                })
                .collect();
            let matches = listed.len() == parts.len()
                && listed
                    .iter()
                    .all(|(n, e)| parts.get(n).is_some_and(|d| &etag_of(d) == e));
            if !matches {
                // Like S3: a failed completion leaves the upload open.
                st.uploads
                    .lock()
                    .unwrap()
                    .insert(q["uploadId"].clone(), (k, obj, parts));
                return HttpResponse::BadRequest().body("<Error><Code>InvalidPart</Code></Error>");
            }
            for (_, p) in parts {
                obj.data.extend(p);
            }
            st.objects.lock().unwrap().insert(k, obj);
            HttpResponse::Ok().body("<CompleteMultipartUploadResult/>")
        }
        ("PUT", false) if q.contains_key("partNumber") => {
            let n: u32 = q["partNumber"].parse().unwrap_or(0);
            let mut ups = st.uploads.lock().unwrap();
            match ups.get_mut(&q["uploadId"]) {
                Some((_, _, parts)) => {
                    let tag = etag_of(&body);
                    parts.insert(n, body.to_vec());
                    HttpResponse::Ok().insert_header(("etag", tag)).finish()
                }
                None => HttpResponse::NotFound().finish(),
            }
        }
        ("PUT", false) if h("x-amz-copy-source").is_some() => {
            // `/<bucket>/<uri-encoded key>`
            let src = h("x-amz-copy-source").unwrap_or_default();
            let src_key = src
                .trim_start_matches('/')
                .split_once('/')
                .map(|(_, k)| decode(k))
                .unwrap_or_default();
            let mut objs = st.objects.lock().unwrap();
            match objs.get(&src_key).cloned() {
                Some(mut o) => {
                    o.content_type = h("content-type").unwrap_or_default();
                    o.cache_control = h("cache-control");
                    o.content_disposition = h("content-disposition");
                    objs.insert(key, o);
                    HttpResponse::Ok().body("<CopyObjectResult/>")
                }
                None => not_found(),
            }
        }
        ("PUT", false) => {
            if h("content-length").is_none() {
                return HttpResponse::LengthRequired().finish();
            }
            st.objects.lock().unwrap().insert(
                key,
                Obj {
                    data: body.to_vec(),
                    content_type: h("content-type").unwrap_or_default(),
                    cache_control: h("cache-control"),
                    content_disposition: h("content-disposition"),
                },
            );
            HttpResponse::Ok().insert_header(("etag", "\"x\"")).finish()
        }
        _ => HttpResponse::BadRequest().body("<Error><Code>Unsupported</Code></Error>"),
    }
}

/// Start the mock on the current actix System; returns its base URL.
pub fn start(state: Arc<S3State>) -> String {
    let st = state.clone();
    let srv = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(st.clone()))
            .app_data(web::PayloadConfig::new(64 * 1024 * 1024))
            .default_service(web::to(handle))
    })
    .workers(2)
    .bind("127.0.0.1:0")
    .unwrap();
    let addr = srv.addrs()[0];
    actix_web::rt::spawn(srv.run());
    format!("http://{addr}")
}
