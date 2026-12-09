// SPDX-License-Identifier: MIT
//! Spawns a real OGARI instance (both listeners) against the mocks, plus a small
//! cookie-aware HTTP client that behaves like a browser for Origin/CSRF purposes.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use ogari::services::State;

use super::mock_oidc::{self, OidcState};
use super::mock_s3::{self, S3State};

pub const ADMIN_PW: &str = "admin-password-123";

pub struct TestApp {
    pub panel: String,
    pub short: String,
    pub s3: Arc<S3State>,
    pub oidc: Option<Arc<OidcState>>,
    pub state: State,
    pub data_dir: std::path::PathBuf,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Options: `base_path`/`short_path` mount points, merged mode, OIDC, extra env.
#[derive(Default)]
pub struct Opts {
    pub base_path: &'static str,
    pub short_path: &'static str,
    pub merged: bool,
    pub oidc: bool,
    pub env: Vec<(&'static str, String)>,
}

pub fn spawn(opts: Opts) -> TestApp {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        actix_web::rt::System::new().block_on(async move {
            let s3 = Arc::new(S3State::default());
            s3.page_size
                .store(1000, std::sync::atomic::Ordering::SeqCst);
            let s3_url = mock_s3::start(s3.clone());
            let oidc = opts.oidc.then(|| Arc::new(OidcState::new()));
            let issuer = oidc.as_ref().map(|o| mock_oidc::start(o.clone()));

            let pp = free_port();
            let sp = if opts.merged { pp } else { free_port() };
            let data_dir = std::env::temp_dir()
                .join(format!("ogari-it-{}", ogari::util::random_alnum(10, false)));
            let mut env: HashMap<String, String> = [
                (
                    "OGARI_BASE_URL",
                    format!("http://127.0.0.1:{pp}{}", opts.base_path),
                ),
                (
                    "OGARI_SHORT_URL",
                    format!("http://127.0.0.1:{sp}{}", opts.short_path),
                ),
                ("OGARI_PUBLIC_URL", "https://cdn.example".to_string()),
                ("OGARI_LISTEN", format!("127.0.0.1:{pp}")),
                (
                    "OGARI_SHORT_LISTEN",
                    if opts.merged {
                        "off".into()
                    } else {
                        format!("127.0.0.1:{sp}")
                    },
                ),
                ("OGARI_DATA_DIR", data_dir.display().to_string()),
                ("OGARI_S3_ENDPOINT", s3_url),
                ("OGARI_S3_REGION", "us-east-1".into()),
                ("OGARI_S3_BUCKET", "bucket".into()),
                ("OGARI_S3_ACCESS_KEY", "AK".into()),
                ("OGARI_S3_SECRET_KEY", "SK".into()),
                ("OGARI_ADMIN_PASSWORD", ADMIN_PW.into()),
                ("OGARI_MULTIPART_THRESHOLD_MB", "5".into()),
                ("OGARI_PART_SIZE_MB", "5".into()),
                ("OGARI_WORKERS", "2".into()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            if let Some(iss) = &issuer {
                env.insert("OGARI_OIDC_PROVIDERS".into(), "mock,bad,gitea".into());
                for (id, issuer) in [
                    ("MOCK", iss.clone()),
                    ("BAD", format!("{iss}/bad")),
                    ("GITEA", format!("{iss}/gitea")),
                ] {
                    env.insert(format!("OGARI_OIDC_{id}_ISSUER"), issuer);
                    env.insert(format!("OGARI_OIDC_{id}_CLIENT_ID"), "ogari-client".into());
                    env.insert(format!("OGARI_OIDC_{id}_CLIENT_SECRET"), "s3cret".into());
                }
            }
            for (k, v) in opts.env {
                env.insert(k.to_string(), v);
            }
            let cfg = ogari::config::Config::from_map(&env).unwrap();
            let db = ogari::db::Db::open(&cfg.database_url).unwrap();
            db.migrate().await.unwrap();
            let state = ogari::cli::serve::start(cfg, db).await.unwrap();
            let bound = ogari::http::bind(&state).unwrap();
            tx.send(TestApp {
                panel: format!("http://127.0.0.1:{pp}{}", opts.base_path),
                short: format!("http://127.0.0.1:{sp}{}", opts.short_path),
                s3,
                oidc,
                state: state.clone(),
                data_dir,
            })
            .ok();
            let _ = ogari::http::run(bound).await;
        });
    });
    let app = rx.recv().expect("app failed to start");
    // wait until the panel answers
    for _ in 0..100 {
        if ureq::get(&format!("{}/api/health", app.panel))
            .call()
            .is_ok()
        {
            return app;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("panel did not come up");
}

/// Run a future on a fresh System (for direct service/DB calls from tests).
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    actix_web::rt::System::new().block_on(f)
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("not JSON ({}): {}", self.status, self.text()))
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
    pub fn set_cookies(&self) -> Vec<String> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.clone())
            .collect()
    }
}

/// Cookie-aware client. Relative URLs are resolved against `base`.
pub struct Client {
    agent: ureq::Agent,
    pub base: String,
    origin: String,
    cookies: Mutex<BTreeMap<String, String>>,
    pub csrf: Mutex<Option<String>>,
    pub api_key: Option<String>,
}

impl Client {
    pub fn new(base: &str) -> Self {
        let u = url::Url::parse(base).unwrap();
        Self {
            agent: ureq::AgentBuilder::new().redirects(0).build(),
            base: base.trim_end_matches('/').to_string(),
            origin: format!("{}://{}", u.scheme(), u.host_str().unwrap())
                + &u.port().map(|p| format!(":{p}")).unwrap_or_default(),
            cookies: Mutex::new(BTreeMap::new()),
            csrf: Mutex::new(None),
            api_key: None,
        }
    }

    pub fn with_key(base: &str, key: &str) -> Self {
        let mut c = Self::new(base);
        c.api_key = Some(key.to_string());
        c
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{}/{}", self.base, path.trim_start_matches('/'))
        }
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Resp {
        let mut req = self.agent.request(method, &self.url(path));
        let jar = self
            .cookies
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !jar.is_empty() {
            req = req.set("cookie", &jar);
        }
        if method != "GET" && method != "HEAD" {
            req = req.set("origin", &self.origin);
            if let Some(c) = self.csrf.lock().unwrap().as_ref() {
                req = req.set("x-csrf-token", c);
            }
        }
        if let Some(k) = &self.api_key {
            req = req.set("x-api-key", k);
        }
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let res = match body {
            Some((ct, b)) => req.set("content-type", ct).send_bytes(&b),
            None => req.call(),
        };
        let r = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("transport error: {e}"),
        };
        let status = r.status();
        let mut headers = Vec::new();
        for n in r.headers_names() {
            for v in r.all(&n) {
                headers.push((n.clone(), v.to_string()));
            }
        }
        let mut body = Vec::new();
        r.into_reader().read_to_end(&mut body).unwrap();
        let resp = Resp {
            status,
            headers,
            body,
        };
        let mut jar = self.cookies.lock().unwrap();
        for c in resp.set_cookies() {
            let first = c.split(';').next().unwrap_or("");
            if let Some((k, v)) = first.split_once('=') {
                if v.is_empty() || c.contains("Max-Age=0") {
                    jar.remove(k.trim());
                } else {
                    jar.insert(k.trim().to_string(), v.to_string());
                }
            }
        }
        resp
    }

    pub fn get(&self, path: &str) -> Resp {
        self.request("GET", path, &[], None)
    }
    pub fn delete(&self, path: &str) -> Resp {
        self.request("DELETE", path, &[], None)
    }
    pub fn json(&self, method: &str, path: &str, body: serde_json::Value) -> Resp {
        self.request(
            method,
            path,
            &[],
            Some(("application/json", body.to_string().into_bytes())),
        )
    }
    pub fn post(&self, path: &str, body: serde_json::Value) -> Resp {
        self.json("POST", path, body)
    }

    /// Multipart upload of one file under `field`.
    pub fn upload(
        &self,
        path: &str,
        field: &str,
        filename: &str,
        ct: &str,
        data: &[u8],
        extra: &[(&str, String)],
    ) -> Resp {
        let boundary = "----ogari-test-boundary";
        let mut b = Vec::new();
        b.extend(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhello\r\n"
            )
            .as_bytes(),
        );
        b.extend(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: {ct}\r\n\r\n")
                .as_bytes(),
        );
        b.extend(data);
        b.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.request(
            "POST",
            path,
            extra,
            Some((&format!("multipart/form-data; boundary={boundary}"), b)),
        )
    }

    pub fn login(&self, user: &str, pw: &str) -> Resp {
        let r = self.post(
            "api/auth/login",
            serde_json::json!({ "username": user, "password": pw }),
        );
        if r.status == 200 {
            *self.csrf.lock().unwrap() = r.json()["csrf"].as_str().map(str::to_string);
        }
        r
    }

    pub fn has_cookie(&self, prefix: &str) -> bool {
        self.cookies
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.starts_with(prefix))
    }

    /// Refresh the CSRF token from /api/me (after OIDC login).
    pub fn refresh_csrf(&self) {
        let me = self.get("api/me");
        *self.csrf.lock().unwrap() = me.json()["csrf"].as_str().map(str::to_string);
    }
}

/// A small valid PNG.
pub fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// The thumbnail key recorded for a file, once the worker has made it (waits ~5 s).
pub fn thumb_key_of(app: &TestApp, name: &str) -> Option<String> {
    let mut key = None;
    eventually(|| {
        key = block_on(app.state.db.file_by_name(name.to_string()))
            .ok()
            .flatten()
            .and_then(|f| f.thumb_key);
        key.is_some()
    });
    key
}

/// Poll until `f` returns true (max ~5 s).
pub fn eventually(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}
