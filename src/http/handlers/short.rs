// SPDX-License-Identifier: MIT
//! The shortener app: `/{slug}` → destination. Records only a hit count; no cookies,
//! no IPs, no user agents.

use actix_web::http::StatusCode;
use actix_web::{HttpResponse, web};

use crate::config::RedirectMethod;
use crate::http::assets;
use crate::services::State;

pub fn configure(c: &mut web::ServiceConfig) {
    c.route("", web::get().to(index))
        .route("/", web::get().to(index))
        .route("/{slug}", web::get().to(redirect));
}

async fn index(s: web::Data<State>) -> HttpResponse {
    match &s.cfg.short_home {
        Some(home) => HttpResponse::Found()
            .insert_header(("Location", home.clone()))
            .finish(),
        None => assets::html(StatusCode::OK, assets::SHORT_INDEX.to_string()),
    }
}

async fn redirect(s: web::Data<State>, slug: web::Path<String>) -> HttpResponse {
    match s.db.link_hit(slug.into_inner()).await {
        Ok(Some(url)) => {
            let mut r = match s.cfg.redirect_method {
                RedirectMethod::Permanent => HttpResponse::PermanentRedirect(),
                RedirectMethod::Temporary => HttpResponse::TemporaryRedirect(),
            };
            r.insert_header(("Location", url))
                .insert_header(("Cache-Control", s.cfg.short_cache_control.clone()))
                .finish()
        }
        Ok(None) => not_found().await,
        Err(e) => {
            log::error!("short link lookup failed: {e}");
            HttpResponse::ServiceUnavailable().finish()
        }
    }
}

pub async fn not_found() -> HttpResponse {
    assets::html(StatusCode::NOT_FOUND, assets::SHORT_404.to_string())
}
