// SPDX-License-Identifier: MIT
//! Request authentication extractors.
//!
//! * API keys (`x-api-key` or `Authorization: Bearer`) need no CSRF protection: a
//!   cross-site page cannot attach custom headers without a CORS preflight we never allow.
//! * Session cookies require, for every state-changing method, the `x-csrf-token`
//!   header matching the session **and** an `Origin` (if sent) equal to `BASE_URL`'s.
//! * A session whose user must change their password may only reach a short allow-list.

use actix_web::{FromRequest, HttpRequest, dev::Payload, http::Method, web};
use cookie::{Cookie, SameSite, time::Duration as CookieDuration};
use futures_util::future::LocalBoxFuture;

use crate::config::Config;
use crate::db::User;
use crate::error::AppError;
use crate::services::{State, auth};
use crate::util::{ct_eq, now, sha256_hex};

/// How the request authenticated.
#[derive(Debug, Clone)]
pub enum Via {
    Session { token: String, csrf: String },
    ApiKey,
}

/// An authenticated, enabled user.
#[derive(Debug, Clone)]
pub struct Auth {
    pub user: User,
    pub via: Via,
}

/// An authenticated admin.
pub struct AdminAuth(pub Auth);

/// The session user if any, without CSRF or forced-change checks (for GET pages and
/// the OIDC callback).
pub struct MaybeSession(pub Option<(User, String)>);

/// Session cookie name (`__Host-` needs `Path=/` and https).
pub fn session_cookie_name(cfg: &Config) -> &'static str {
    match (cfg.base_url.https, cfg.base_url.path.is_empty()) {
        (true, true) => "__Host-ogari",
        (true, false) => "__Secure-ogari",
        (false, _) => "ogari",
    }
}

/// OIDC state cookie name.
pub fn oidc_cookie_name(cfg: &Config) -> &'static str {
    if cfg.base_url.https {
        "__Secure-ogari-oidc"
    } else {
        "ogari-oidc"
    }
}

/// Cookie path: the mount path with trailing slash.
pub fn cookie_path(cfg: &Config) -> String {
    format!("{}/", cfg.base_url.path)
}

pub fn session_cookie(cfg: &Config, token: &str) -> Cookie<'static> {
    Cookie::build((session_cookie_name(cfg), token.to_string()))
        .path(cookie_path(cfg))
        .http_only(true)
        .secure(cfg.base_url.https)
        .same_site(SameSite::Lax)
        .max_age(CookieDuration::days(cfg.session_days))
        .build()
}

pub fn expired_cookie(cfg: &Config, name: &'static str, path: String) -> Cookie<'static> {
    Cookie::build((name, ""))
        .path(path)
        .http_only(true)
        .secure(cfg.base_url.https)
        .same_site(SameSite::Lax)
        .max_age(CookieDuration::ZERO)
        .build()
}

fn header(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn api_key_of(req: &HttpRequest) -> Option<String> {
    header(req, "x-api-key")
        .filter(|k| !k.trim().is_empty())
        .or_else(|| {
            header(req, "authorization").and_then(|a| {
                a.strip_prefix("Bearer ")
                    .or_else(|| a.strip_prefix("bearer "))
                    .map(str::to_string)
            })
        })
}

fn state_of(req: &HttpRequest) -> Result<State, AppError> {
    req.app_data::<web::Data<State>>()
        .map(|d| d.get_ref().clone())
        .ok_or_else(|| AppError::internal("state missing"))
}

/// Paths (relative to the mount) still allowed while a password change is pending.
fn allowed_during_forced_change(rel: &str, method: &Method) -> bool {
    matches!(
        (method.as_str(), rel),
        ("GET", "/api/me") | ("POST", "/api/me/password" | "/api/auth/logout")
    )
}

async fn authenticate(req: HttpRequest) -> Result<Auth, AppError> {
    let state = state_of(&req)?;
    if let Some(key) = api_key_of(&req) {
        return match auth::user_for_api_key(&state.db, &key).await? {
            Some(user) => Ok(Auth {
                user,
                via: Via::ApiKey,
            }),
            None => Err(AppError::unauthorized("invalid API key")),
        };
    }
    let token = req
        .cookie_0_18(session_cookie_name(&state.cfg))
        .map(|c| c.value().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| AppError::unauthorized("not logged in"))?;
    let session = state
        .db
        .session_get(sha256_hex(token.as_bytes()), now())
        .await?
        .ok_or_else(|| AppError::unauthorized("session expired"))?;
    if !session.user.enabled {
        return Err(AppError::forbidden(
            "account_disabled",
            "this account is disabled",
        ));
    }
    let method = req.method().clone();
    if !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        let sent = header(&req, "x-csrf-token").unwrap_or_default();
        if !ct_eq(sent.as_bytes(), session.csrf_token.as_bytes()) {
            return Err(AppError::forbidden("csrf", "missing or invalid CSRF token"));
        }
        if let Some(origin) = header(&req, "origin")
            && origin != state.cfg.base_url.origin
        {
            return Err(AppError::forbidden("csrf", "cross-origin request refused"));
        }
    }
    if session.user.must_change_password {
        let rel = req
            .path()
            .strip_prefix(state.cfg.base_url.path.as_str())
            .unwrap_or(req.path());
        if !allowed_during_forced_change(rel, &method) {
            return Err(AppError::forbidden(
                "password_change_required",
                "you must change your password first",
            ));
        }
    }
    Ok(Auth {
        user: session.user,
        via: Via::Session {
            token,
            csrf: session.csrf_token,
        },
    })
}

impl FromRequest for Auth {
    type Error = AppError;
    type Future = LocalBoxFuture<'static, Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        Box::pin(authenticate(req.clone()))
    }
}

impl FromRequest for AdminAuth {
    type Error = AppError;
    type Future = LocalBoxFuture<'static, Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move {
            let a = authenticate(req).await?;
            if a.user.is_admin {
                Ok(AdminAuth(a))
            } else {
                Err(AppError::forbidden("admin_only", "admins only"))
            }
        })
    }
}

impl FromRequest for MaybeSession {
    type Error = AppError;
    type Future = LocalBoxFuture<'static, Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move {
            let state = state_of(&req)?;
            let Some(token) = req
                .cookie_0_18(session_cookie_name(&state.cfg))
                .map(|c| c.value().to_string())
            else {
                return Ok(MaybeSession(None));
            };
            let s = state
                .db
                .session_get(sha256_hex(token.as_bytes()), now())
                .await?;
            Ok(MaybeSession(
                s.filter(|s| s.user.enabled).map(|s| (s.user, token)),
            ))
        })
    }
}
