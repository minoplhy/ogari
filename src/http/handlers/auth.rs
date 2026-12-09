// SPDX-License-Identifier: MIT
//! Login/logout (password and OIDC).

use actix_web::{HttpRequest, HttpResponse, web};
use cookie::{Cookie, SameSite, time::Duration as CookieDuration};
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::http::extract::{
    Auth, MaybeSession, Via, cookie_path, expired_cookie, oidc_cookie_name, session_cookie,
    session_cookie_name,
};
use crate::http::middleware::client_ip::client_ip;
use crate::services::oidc::{self, Outcome};
use crate::services::{State, auth};

/// Browser-facing (non-API) auth routes.
pub fn configure_browser(c: &mut web::ServiceConfig) {
    c.route("/auth/{provider}/login", web::get().to(oidc_login))
        .route("/auth/{provider}/callback", web::get().to(oidc_callback));
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

/// Login has no CSRF token yet, so require same-origin when the browser says where
/// the request comes from (JSON content type already forces a CORS preflight).
fn check_origin(req: &HttpRequest, s: &State) -> AppResult<()> {
    match req.headers().get("origin").and_then(|v| v.to_str().ok()) {
        Some(o) if o != s.cfg.base_url.origin => {
            Err(AppError::forbidden("csrf", "cross-origin request refused"))
        }
        _ => Ok(()),
    }
}

pub async fn login(
    req: HttpRequest,
    s: web::Data<State>,
    body: web::Json<LoginBody>,
) -> AppResult<HttpResponse> {
    check_origin(&req, &s)?;
    let ip = client_ip(&req, s.cfg.trust_proxy);
    let user = auth::login_password(&s, body.username.trim(), &body.password, &ip).await?;
    let (token, csrf) = auth::create_session(&s, user.id).await?;
    log::info!("user {} logged in", user.username);
    Ok(HttpResponse::Ok()
        .cookie_0_18(session_cookie(&s.cfg, &token))
        .json(serde_json::json!({
            "user": user,
            "csrf": csrf,
            "mustChangePassword": user.must_change_password,
        })))
}

pub async fn logout(a: Auth, s: web::Data<State>) -> AppResult<HttpResponse> {
    if let Via::Session { token, .. } = &a.via {
        s.db.session_delete(crate::util::sha256_hex(token.as_bytes()))
            .await?;
    }
    Ok(HttpResponse::Ok()
        .cookie_0_18(expired_cookie(
            &s.cfg,
            session_cookie_name(&s.cfg),
            cookie_path(&s.cfg),
        ))
        .json(serde_json::json!({ "ok": true })))
}

pub async fn providers(s: web::Data<State>) -> HttpResponse {
    let list: Vec<_> = s
        .oidc
        .list()
        .into_iter()
        .map(|(id, name)| serde_json::json!({ "id": id, "name": name }))
        .collect();
    HttpResponse::Ok().json(
        serde_json::json!({ "passwordLogin": !s.cfg.disable_password_login, "providers": list }),
    )
}

fn oidc_cookie(s: &State, value: &str) -> Cookie<'static> {
    Cookie::build((oidc_cookie_name(&s.cfg), value.to_string()))
        .path(format!("{}auth/", cookie_path(&s.cfg)))
        .http_only(true)
        .secure(s.cfg.base_url.https)
        .same_site(SameSite::Lax)
        .max_age(CookieDuration::minutes(10))
        .build()
}

fn redirect(to: String) -> HttpResponse {
    HttpResponse::Found()
        .insert_header(("Location", to))
        .insert_header(("Cache-Control", "no-store"))
        .finish()
}

fn begin_allowed(req: &HttpRequest, s: &State) -> AppResult<()> {
    let key = format!("oidc-begin:{}", client_ip(req, s.cfg.trust_proxy));
    if !s.limiter.allowed(&[&key]) {
        return Err(AppError::rate_limited());
    }
    s.limiter.fail(&[&key]); // counts starts, not just failures
    Ok(())
}

pub async fn oidc_login(
    req: HttpRequest,
    s: web::Data<State>,
    provider: web::Path<String>,
) -> HttpResponse {
    let res = async {
        begin_allowed(&req, &s)?;
        oidc::begin(&s, &provider, None).await
    }
    .await;
    match res {
        Ok((url, st)) => redirect(url).tap_cookie(oidc_cookie(&s, &st)),
        Err(e) => redirect(s.cfg.base_url.join(&format!("login?error={}", e.code))),
    }
}

pub async fn oidc_link(
    req: HttpRequest,
    a: Auth,
    s: web::Data<State>,
    provider: web::Path<String>,
) -> AppResult<HttpResponse> {
    if !matches!(a.via, Via::Session { .. }) {
        return Err(AppError::bad_request(
            "session_required",
            "linking needs a browser session",
        ));
    }
    begin_allowed(&req, &s)?;
    let (url, st) = oidc::begin(&s, &provider, Some(a.user.id)).await?;
    Ok(HttpResponse::Ok()
        .cookie_0_18(oidc_cookie(&s, &st))
        .json(serde_json::json!({ "redirect": url })))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

pub async fn oidc_callback(
    req: HttpRequest,
    s: web::Data<State>,
    provider: web::Path<String>,
    q: web::Query<CallbackQuery>,
    session: MaybeSession,
) -> HttpResponse {
    let back = if session.0.is_some() {
        "account"
    } else {
        "login"
    };
    let fail_key = format!("oidc-cb:{}", client_ip(&req, s.cfg.trust_proxy));
    let clear = expired_cookie(
        &s.cfg,
        oidc_cookie_name(&s.cfg),
        format!("{}auth/", cookie_path(&s.cfg)),
    );
    if q.error.is_some() {
        return redirect(
            s.cfg
                .base_url
                .join(&format!("{back}?error=provider_denied")),
        )
        .tap_cookie(clear);
    }
    if !s.limiter.allowed(&[&fail_key]) {
        return redirect(s.cfg.base_url.join(&format!("{back}?error=rate_limited")))
            .tap_cookie(clear);
    }
    let cookie_state = req
        .cookie_0_18(oidc_cookie_name(&s.cfg))
        .map(|c| c.value().to_string());
    let session_user = session.0.as_ref().map(|(u, _)| u);
    let res = oidc::finish(
        &s,
        &provider,
        q.code.as_deref().unwrap_or(""),
        q.state.as_deref().unwrap_or(""),
        cookie_state.as_deref(),
        session_user,
    )
    .await;
    match res {
        Ok(Outcome::Login(user)) => match auth::create_session(&s, user.id).await {
            Ok((token, _)) => {
                log::info!("user {} logged in via {}", user.username, provider.as_str());
                redirect(s.cfg.base_url.join("files"))
                    .tap_cookie(clear)
                    .tap_cookie(session_cookie(&s.cfg, &token))
            }
            Err(e) => {
                redirect(s.cfg.base_url.join(&format!("login?error={}", e.code))).tap_cookie(clear)
            }
        },
        Ok(Outcome::Linked(_)) => redirect(
            s.cfg
                .base_url
                .join(&format!("account?linked={}", provider.as_str())),
        )
        .tap_cookie(clear),
        Err(e) => {
            s.limiter.fail(&[&fail_key]);
            redirect(s.cfg.base_url.join(&format!("{back}?error={}", e.code))).tap_cookie(clear)
        }
    }
}

/// Small helper to add cookies to an already-built response.
trait TapCookie {
    fn tap_cookie(self, c: Cookie<'static>) -> Self;
}

impl TapCookie for HttpResponse {
    fn tap_cookie(mut self, c: Cookie<'static>) -> Self {
        if let Err(e) = self.add_cookie_0_18(&c) {
            log::error!("could not set cookie: {e}");
        }
        self
    }
}
