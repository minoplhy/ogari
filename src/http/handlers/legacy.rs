// SPDX-License-Identifier: MIT
//! Fallback for the panel: old chibisafe links of the form `<base>/<name>` (v6 served
//! files from its own domain via `serveUploadsFrom`) redirect permanently to the CDN.
//! Everything else gets a 404 page.

use actix_web::http::{Method, StatusCode};
use actix_web::{HttpRequest, HttpResponse, web};

use crate::domain::naming::is_plausible_name;
use crate::http::assets;
use crate::services::State;

pub async fn fallback(req: HttpRequest, s: web::Data<State>) -> HttpResponse {
    let rel = req
        .path()
        .strip_prefix(s.cfg.base_url.path.as_str())
        .unwrap_or(req.path());
    if matches!(*req.method(), Method::GET | Method::HEAD)
        && let Some(name) = rel.strip_prefix('/')
        && is_plausible_name(name)
        && let Ok(Some(f)) = s.db.file_by_name(name.to_string()).await
        && !f.quarantined
    {
        return HttpResponse::MovedPermanently()
            .insert_header(("Location", s.cfg.file_url(&f.object_key)))
            .insert_header(("Cache-Control", "public, max-age=86400"))
            .finish();
    }
    assets::html(
        StatusCode::NOT_FOUND,
        assets::render(assets::not_found_page(), &s.cfg.base_url.path),
    )
}
