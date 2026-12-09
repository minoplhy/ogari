// SPDX-License-Identifier: MIT
//! Locally stored thumbnails (`OGARI_THUMB_STORAGE=local`): `<base>/thumbs/<name>.jpg`.
//! Public like file links. Only thumbnails recorded in the database are served, and
//! the name is checked before it ever touches the filesystem.

use actix_web::{HttpResponse, web};

use crate::domain::thumb::{ThumbStore, local_file_name, thumb_key};
use crate::error::{AppError, AppResult};
use crate::services::{IMMUTABLE, State, thumbs};

pub fn configure(c: &mut web::ServiceConfig) {
    c.route("/thumbs/{file}", web::get().to(serve));
}

async fn serve(s: web::Data<State>, file: web::Path<String>) -> AppResult<HttpResponse> {
    let not_found = || AppError::not_found("thumbnail not found");
    let name = file.strip_suffix(".jpg").ok_or_else(not_found)?;
    local_file_name(name).ok_or_else(not_found)?;
    let f =
        s.db.file_by_name(name.to_string())
            .await?
            .ok_or_else(not_found)?;
    let key = thumb_key(name);
    if f.quarantined
        || f.thumb_store != Some(ThumbStore::Local)
        || f.thumb_key.as_deref() != Some(key.as_str())
    {
        return Err(not_found());
    }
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
