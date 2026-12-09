// SPDX-License-Identifier: MIT
//! Locally stored thumbnails (`OGARI_THUMB_STORAGE=local`): `<base>/thumbs/<file>.jpg`.
//! Public like file links. Only the exact key recorded for a file is served, and the
//! name is checked before it ever touches the filesystem.

use actix_web::{HttpResponse, web};

use crate::domain::thumb::{ThumbStore, thumb_file_candidates};
use crate::error::{AppError, AppResult};
use crate::services::{IMMUTABLE, State, thumbs};

pub fn configure(c: &mut web::ServiceConfig) {
    c.route("/thumbs/{file}", web::get().to(serve));
}

async fn serve(s: web::Data<State>, file: web::Path<String>) -> AppResult<HttpResponse> {
    let not_found = || AppError::not_found("thumbnail not found");
    let key = format!("thumbs/{file}");
    let mut found = None;
    for name in thumb_file_candidates(&file) {
        if let Some(f) = s.db.file_by_name(name).await?
            && !f.quarantined
            && f.thumb_store == Some(ThumbStore::Local)
            && f.thumb_key.as_deref() == Some(key.as_str())
        {
            found = Some(f);
            break;
        }
    }
    found.ok_or_else(not_found)?;
    let path = thumbs::local_path(&s.cfg, &key).ok_or_else(not_found)?;
    let bytes = match web::block(move || std::fs::read(path)).await? {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found()),
        Err(e) => return Err(e.into()),
    };
    Ok(HttpResponse::Ok()
        .content_type("image/jpeg")
        .insert_header(("Cache-Control", IMMUTABLE))
        .insert_header(("X-Content-Type-Options", "nosniff"))
        .body(bytes))
}
