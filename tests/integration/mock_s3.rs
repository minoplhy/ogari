// SPDX-License-Identifier: MIT
//! In-process S3 mock (path-style) with the operations OGARI uses, plus knobs to
//! simulate small listing pages and B2's repeated-continuation-token failure mode.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};

#[derive(Clone, Debug)]
pub struct Obj {
    pub data: Vec<u8>,
    pub content_type: String,
    pub cache_control: Option<String>,
}

/// In-progress multipart upload: (key, metadata, parts).
type Upload = (String, Obj, BTreeMap<u32, Vec<u8>>);

#[derive(Default)]
pub struct S3State {
    pub objects: Mutex<BTreeMap<String, Obj>>,
    uploads: Mutex<HashMap<String, Upload>>,
    pub page_size: AtomicUsize,
    pub repeat_token: AtomicBool,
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
            },
        );
    }
    pub fn get(&self, key: &str) -> Option<Obj> {
        self.objects.lock().unwrap().get(key).cloned()
    }
    pub fn remove(&self, key: &str) {
        self.objects.lock().unwrap().remove(key);
    }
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

async fn handle(req: HttpRequest, body: web::Bytes, st: web::Data<Arc<S3State>>) -> HttpResponse {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !auth.starts_with("AWS4-HMAC-SHA256 Credential=") {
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
            let listed = String::from_utf8_lossy(&body).matches("<Part>").count();
            if listed != parts.len() {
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
                    parts.insert(n, body.to_vec());
                    HttpResponse::Ok()
                        .insert_header(("etag", format!("\"etag-{n}\"")))
                        .finish()
                }
                None => HttpResponse::NotFound().finish(),
            }
        }
        ("PUT", false) if h("x-amz-copy-source").is_some() => {
            let mut objs = st.objects.lock().unwrap();
            match objs.get_mut(&key) {
                Some(o) => {
                    o.content_type = h("content-type").unwrap_or_default();
                    o.cache_control = h("cache-control");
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
