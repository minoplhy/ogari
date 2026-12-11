// SPDX-License-Identifier: MIT
//! Dashboard pages and static assets.

use actix_web::http::StatusCode;
use actix_web::{HttpResponse, web};

use crate::http::assets;
use crate::services::State;

pub fn configure(c: &mut web::ServiceConfig) {
    c.route("/", web::get().to(index))
        .route("/static/{path:.*}", web::get().to(static_file));
    for (name, tpl) in assets::pages() {
        c.route(
            &format!("/{name}"),
            web::get().to(move |s: web::Data<State>| async move {
                assets::html(StatusCode::OK, assets::render(tpl, &s.cfg.base_url.path))
            }),
        );
    }
}

async fn index(s: web::Data<State>) -> HttpResponse {
    HttpResponse::Found()
        .insert_header(("Location", s.cfg.base_url.join("files")))
        .finish()
}

async fn static_file(path: web::Path<String>, s: web::Data<State>) -> HttpResponse {
    assets::static_response(&path).unwrap_or_else(|| {
        assets::html(
            StatusCode::NOT_FOUND,
            assets::render(assets::not_found_page(), &s.cfg.base_url.path),
        )
    })
}
