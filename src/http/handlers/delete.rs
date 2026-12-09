// SPDX-License-Identifier: MIT
//! Deletion links (`deletionUrl`): `GET` shows a confirmation page, `POST` deletes.
//! The token is a capability; lookups of unknown tokens are rate limited per IP.

use actix_web::http::StatusCode;
use actix_web::{HttpRequest, HttpResponse, web};

use crate::error::{AppError, AppResult};
use crate::http::assets;
use crate::http::middleware::client_ip::client_ip;
use crate::services::{State, files};

pub fn configure(c: &mut web::ServiceConfig) {
    c.route("/delete/{token}", web::get().to(page))
        .route("/delete/{token}", web::post().to(confirm))
        .route("/delete/{token}/info", web::get().to(info));
}

async fn page(s: web::Data<State>) -> HttpResponse {
    assets::html(
        StatusCode::OK,
        assets::render(assets::DELETE_PAGE, &s.cfg.base_url.path),
    )
}

async fn lookup(req: &HttpRequest, s: &State, token: &str) -> AppResult<crate::db::FileRec> {
    let key = format!("delete:{}", client_ip(req, s.cfg.trust_proxy));
    if !s.limiter.allowed(&[&key]) {
        return Err(AppError::rate_limited());
    }
    if let Some(f) = files::by_delete_token(s, token).await? {
        Ok(f)
    } else {
        s.limiter.fail(&[&key]);
        Err(AppError::not_found(
            "this deletion link is invalid or the file is already gone",
        ))
    }
}

async fn info(
    req: HttpRequest,
    s: web::Data<State>,
    token: web::Path<String>,
) -> AppResult<HttpResponse> {
    let f = lookup(&req, &s, &token).await?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(serde_json::json!({
            "name": f.name,
            "original": f.original,
            "size": f.size,
            "type": f.content_type,
            "thumbnailUrl": f.thumb_key.as_deref().map(|k| s.cfg.file_url(k)),
        })))
}

async fn confirm(
    req: HttpRequest,
    s: web::Data<State>,
    token: web::Path<String>,
) -> AppResult<HttpResponse> {
    if let Some(o) = req.headers().get("origin").and_then(|v| v.to_str().ok())
        && o != s.cfg.base_url.origin
    {
        return Err(AppError::forbidden("csrf", "cross-origin request refused"));
    }
    let f = lookup(&req, &s, &token).await?;
    files::delete(&s, &f).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "deleted": f.name })))
}
