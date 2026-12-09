// SPDX-License-Identifier: MIT
//! Native file API and the shared streaming multipart spooler.

use std::io::Write;

use actix_multipart::Multipart;
use actix_web::{HttpRequest, HttpResponse, web};
use futures_util::TryStreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{ListQuery, PageOut};
use crate::db::User;
use crate::domain::quota::effective_limit;
use crate::error::{AppError, AppResult};
use crate::http::extract::{Auth, Via};
use crate::services::quota::Reservation;
use crate::services::uploads::{self, Spooled, TempFile};
use crate::services::{State, direct, files};
use crate::util::{hex, random_alnum};

fn quota_error() -> AppError {
    AppError::forbidden(
        "quota_exceeded",
        "this upload would exceed your storage quota",
    )
}

/// Stream the `file` field (or the first file field) to disk, hashing as it goes and
/// enforcing the size limit and the user's quota while bytes arrive.
pub async fn spool(
    s: &State,
    req: &HttpRequest,
    mut payload: Multipart,
    user: &User,
) -> AppResult<(Spooled, Reservation)> {
    let max = s.cfg.max_upload_bytes;
    let content_length = req
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if content_length.is_some_and(|cl| cl > max + 1024 * 1024) {
        return Err(AppError::too_large(format!(
            "file exceeds the {} upload limit",
            crate::util::fmt_bytes(max)
        )));
    }
    let limit = effective_limit(user.quota_bytes, s.cfg.default_quota);
    let stored_bytes = s.db.user_used_bytes(user.id).await? as u64;
    let mut reservation = s
        .quota
        .try_reserve(
            user.id,
            limit,
            stored_bytes,
            content_length.unwrap_or(0).min(max),
        )
        .ok_or_else(quota_error)?;

    let tmp_dir = s.cfg.tmp_dir();
    std::fs::create_dir_all(&tmp_dir)?;
    let bad = |e: actix_multipart::MultipartError| {
        AppError::bad_request("bad_multipart", format!("malformed upload: {e}"))
    };
    let mut found: Option<Spooled> = None;
    while let Some(mut field) = payload.try_next().await.map_err(bad)? {
        let (is_file, filename) = {
            let cd = field.content_disposition();
            let filename = cd.and_then(|d| {
                d.get_filename().map(str::to_string).or_else(|| {
                    d.get_filename_ext()
                        .map(|e| String::from_utf8_lossy(&e.value).into_owned())
                })
            });
            let name = cd.and_then(|d| d.get_name()).unwrap_or("");
            (
                found.is_none() && (name == "file" || name == "files[]" || filename.is_some()),
                filename,
            )
        };
        if !is_file {
            // Drain small non-file fields; refuse large ones.
            let mut n = 0usize;
            while let Some(chunk) = field.try_next().await.map_err(bad)? {
                n += chunk.len();
                if n > 64 * 1024 {
                    return Err(AppError::bad_request(
                        "bad_multipart",
                        "unexpected large form field",
                    ));
                }
            }
            continue;
        }
        let declared = field.content_type().map(|m| m.essence_str().to_string());
        let temp = TempFile::new(tmp_dir.join(format!("up-{}", random_alnum(16, false))));
        let mut out = std::fs::File::create(temp.path())?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        while let Some(chunk) = field.try_next().await.map_err(bad)? {
            size += chunk.len() as u64;
            if size > max {
                return Err(AppError::too_large(format!(
                    "file exceeds the {} upload limit",
                    crate::util::fmt_bytes(max)
                )));
            }
            if !reservation.ensure(size) {
                return Err(quota_error());
            }
            hasher.update(&chunk);
            out.write_all(&chunk)?;
        }
        out.sync_all()?;
        found = Some(Spooled {
            temp,
            size,
            sha256: hex(&hasher.finalize()),
            original: filename.unwrap_or_else(|| "file".into()),
            declared_type: declared,
        });
    }
    let sp = found.ok_or_else(|| {
        AppError::bad_request("missing_file", "no file in the upload (use field `file`)")
    })?;
    Ok((sp, reservation))
}

pub async fn upload(
    req: HttpRequest,
    a: Auth,
    s: web::Data<State>,
    payload: Multipart,
) -> AppResult<HttpResponse> {
    let (sp, res) = spool(&s, &req, payload, &a.user).await?;
    let stored = uploads::store(&s, &a.user, sp, res).await?;
    Ok(HttpResponse::Ok().json(stored))
}

pub async fn list(
    a: Auth,
    s: web::Data<State>,
    q: web::Query<ListQuery>,
) -> AppResult<HttpResponse> {
    let p = files::list(
        &s,
        &a.user,
        q.all(),
        q.q.clone(),
        q.page.unwrap_or(1),
        q.per_page.unwrap_or(50),
    )
    .await?;
    Ok(HttpResponse::Ok().json(PageOut::new(p, &q)))
}

pub async fn delete(
    a: Auth,
    s: web::Data<State>,
    name: web::Path<String>,
) -> AppResult<HttpResponse> {
    files::delete_by_name(&s, &a.user, &name).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
}

/// Direct uploads are a dashboard feature: they need a browser session (and so CSRF),
/// not an API key.
fn browser_only(a: &Auth) -> AppResult<()> {
    match a.via {
        Via::Session { .. } => Ok(()),
        Via::ApiKey => Err(AppError::forbidden(
            "session_required",
            "direct uploads are only available to the dashboard; API clients upload to api/files",
        )),
    }
}

#[derive(Deserialize)]
pub struct DirectInit {
    name: String,
    size: u64,
    #[serde(rename = "type")]
    content_type: Option<String>,
}

pub async fn direct_init(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<DirectInit>,
) -> AppResult<HttpResponse> {
    browser_only(&a)?;
    let out = direct::init(
        &s,
        &a.user,
        &body.name,
        body.size,
        body.content_type.as_deref(),
    )
    .await?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(out))
}

#[derive(Deserialize)]
pub struct DirectParts {
    parts: Vec<u32>,
}

pub async fn direct_parts(
    a: Auth,
    s: web::Data<State>,
    id: web::Path<String>,
    body: web::Json<DirectParts>,
) -> AppResult<HttpResponse> {
    browser_only(&a)?;
    let urls = direct::parts(&s, &a.user, &id, &body.parts)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(serde_json::json!({ "urls": urls })))
}

#[derive(Deserialize)]
pub struct DirectPart {
    n: u32,
    etag: String,
}

#[derive(Deserialize)]
pub struct DirectComplete {
    parts: Option<Vec<DirectPart>>,
}

pub async fn direct_complete(
    a: Auth,
    s: web::Data<State>,
    id: web::Path<String>,
    body: web::Json<DirectComplete>,
) -> AppResult<HttpResponse> {
    browser_only(&a)?;
    let etags = body
        .into_inner()
        .parts
        .map(|ps| ps.into_iter().map(|p| (p.n, p.etag)).collect());
    let stored = direct::complete(&s, &a.user, &id, etags).await?;
    Ok(HttpResponse::Ok().json(stored))
}

pub async fn direct_abort(
    a: Auth,
    s: web::Data<State>,
    id: web::Path<String>,
) -> AppResult<HttpResponse> {
    browser_only(&a)?;
    direct::abort(&s, &a.user, &id).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct EditBody {
    original: Option<String>,
}

/// `PATCH api/files/{name}`: rename the display (download) name.
pub async fn edit(
    a: Auth,
    s: web::Data<State>,
    name: web::Path<String>,
    body: web::Json<EditBody>,
) -> AppResult<HttpResponse> {
    let Some(original) = body.original.as_deref() else {
        return Err(AppError::bad_request(
            "nothing_to_change",
            "send {\"original\": \"…\"}",
        ));
    };
    let f = files::rename(&s, &a.user, &name, original).await?;
    Ok(HttpResponse::Ok().json(f))
}

pub async fn quarantine(
    a: Auth,
    s: web::Data<State>,
    name: web::Path<String>,
) -> AppResult<HttpResponse> {
    let f = files::set_quarantine(&s, &a.user, &name, true).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "file": f,
        "warning": "objects under quarantine/ are still publicly readable in a public bucket",
    })))
}

pub async fn unquarantine(
    a: Auth,
    s: web::Data<State>,
    name: web::Path<String>,
) -> AppResult<HttpResponse> {
    let f = files::set_quarantine(&s, &a.user, &name, false).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "file": f })))
}

pub async fn regenerate_thumbnail(
    a: Auth,
    s: web::Data<State>,
    name: web::Path<String>,
) -> AppResult<HttpResponse> {
    let url = files::regenerate_thumbnail(&s, &a.user, &name).await?;
    Ok(HttpResponse::Accepted().json(serde_json::json!({ "queued": true, "thumbnailUrl": url })))
}

#[derive(Deserialize)]
pub struct BulkBody {
    names: Vec<String>,
}

pub async fn bulk_delete(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<BulkBody>,
) -> AppResult<HttpResponse> {
    if body.names.len() > 500 {
        return Err(AppError::bad_request(
            "too_many",
            "at most 500 files per request",
        ));
    }
    let mut deleted = Vec::new();
    let mut failed = Vec::new();
    for name in &body.names {
        match files::delete_by_name(&s, &a.user, name).await {
            Ok(()) => deleted.push(name.clone()),
            Err(e) => failed.push(serde_json::json!({ "name": name, "error": e.code })),
        }
    }
    Ok(HttpResponse::Ok().json(serde_json::json!({ "deleted": deleted, "failed": failed })))
}
