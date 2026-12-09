// SPDX-License-Identifier: MIT
//! Minimal OpenID provider: discovery, authorize (auto-approves as `next_sub`), token
//! (checks client auth, redirect_uri and PKCE S256), userinfo. `/bad` serves a
//! discovery document with a mismatching issuer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
use sha2::{Digest, Sha256};

pub struct OidcState {
    pub base: Mutex<String>,
    pub next_sub: Mutex<String>,
    codes: Mutex<HashMap<String, (String, String, String)>>, // code -> (challenge, redirect_uri, sub)
    tokens: Mutex<HashMap<String, String>>,                  // token -> sub
}

impl OidcState {
    pub fn new() -> Self {
        Self {
            base: Mutex::new(String::new()),
            next_sub: Mutex::new("alice-sub".into()),
            codes: Mutex::new(HashMap::new()),
            tokens: Mutex::new(HashMap::new()),
        }
    }
}

type S = web::Data<Arc<OidcState>>;

async fn discovery(st: S) -> HttpResponse {
    let b = st.base.lock().unwrap().clone();
    HttpResponse::Ok().json(serde_json::json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": format!("{b}/token"),
        "userinfo_endpoint": format!("{b}/userinfo"),
        "token_endpoint_auth_methods_supported": ["client_secret_basic"],
    }))
}

async fn bad_discovery(st: S) -> HttpResponse {
    let b = st.base.lock().unwrap().clone();
    HttpResponse::Ok().json(serde_json::json!({
        "issuer": "https://evil.example",
        "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": format!("{b}/token"),
        "userinfo_endpoint": format!("{b}/userinfo"),
    }))
}

/// Like some Gitea versions behind a sub-path: root-relative issuer and endpoints.
async fn relative_discovery() -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({
        "issuer": "/gitea/",
        "authorization_endpoint": "/authorize",
        "token_endpoint": "/token",
        "userinfo_endpoint": "/userinfo",
    }))
}

async fn authorize(st: S, q: web::Query<HashMap<String, String>>) -> HttpResponse {
    assert_eq!(
        q.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(q.get("response_type").map(String::as_str), Some("code"));
    let code = format!("code-{}", ogari::util::random_alnum(10, false));
    let sub = st.next_sub.lock().unwrap().clone();
    st.codes.lock().unwrap().insert(
        code.clone(),
        (q["code_challenge"].clone(), q["redirect_uri"].clone(), sub),
    );
    let mut u = url::Url::parse(&q["redirect_uri"]).unwrap();
    u.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q["state"]);
    HttpResponse::Found()
        .insert_header(("Location", u.to_string()))
        .finish()
}

async fn token(req: HttpRequest, st: S, form: web::Form<HashMap<String, String>>) -> HttpResponse {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if auth != format!("Basic {}", ogari::util::b64_std(b"ogari-client:s3cret")) {
        return HttpResponse::Unauthorized().json(serde_json::json!({ "error": "invalid_client" }));
    }
    let Some((challenge, redirect, sub)) = st.codes.lock().unwrap().remove(&form["code"]) else {
        return HttpResponse::BadRequest().json(serde_json::json!({ "error": "invalid_grant" }));
    };
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    if ogari::util::b64url(&Sha256::digest(verifier.as_bytes())) != challenge
        || form["redirect_uri"] != redirect
    {
        return HttpResponse::BadRequest().json(serde_json::json!({ "error": "invalid_grant" }));
    }
    let t = format!("tok-{}", ogari::util::random_alnum(12, false));
    st.tokens.lock().unwrap().insert(t.clone(), sub);
    HttpResponse::Ok().json(serde_json::json!({ "access_token": t, "token_type": "Bearer" }))
}

async fn userinfo(req: HttpRequest, st: S) -> HttpResponse {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let tok = auth.strip_prefix("Bearer ").unwrap_or("");
    match st.tokens.lock().unwrap().get(tok) {
        Some(sub) => HttpResponse::Ok()
            .json(serde_json::json!({ "sub": sub, "preferred_username": format!("{sub}-name") })),
        None => HttpResponse::Unauthorized().finish(),
    }
}

/// Start on the current System; returns the issuer URL.
pub fn start(state: Arc<OidcState>) -> String {
    let st = state.clone();
    let srv = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(st.clone()))
            .route(
                "/.well-known/openid-configuration",
                web::get().to(discovery),
            )
            .route(
                "/bad/.well-known/openid-configuration",
                web::get().to(bad_discovery),
            )
            .route(
                "/gitea/.well-known/openid-configuration",
                web::get().to(relative_discovery),
            )
            .route("/authorize", web::get().to(authorize))
            .route("/token", web::post().to(token))
            .route("/userinfo", web::get().to(userinfo))
    })
    .workers(1)
    .bind("127.0.0.1:0")
    .unwrap();
    let base = format!("http://{}", srv.addrs()[0]);
    *state.base.lock().unwrap() = base.clone();
    actix_web::rt::spawn(srv.run());
    base
}
