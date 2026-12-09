// SPDX-License-Identifier: MIT
//! The current user's account: profile, password, API keys, `ShareX` configs, identities.

use actix_web::{HttpResponse, web};
use serde::Deserialize;

use crate::config::UploadMode;
use crate::domain::quota::effective_limit;
use crate::error::{AppError, AppResult};
use crate::http::extract::{Auth, Via};
use crate::services::{State, auth, direct, oidc};

pub async fn me(a: Auth, s: web::Data<State>) -> AppResult<HttpResponse> {
    let used = s.db.user_used_bytes(a.user.id).await?;
    let csrf = match &a.via {
        Via::Session { csrf, .. } => Some(csrf.clone()),
        Via::ApiKey => None,
    };
    Ok(HttpResponse::Ok().insert_header(("Cache-Control", "no-store")).json(serde_json::json!({
        "user": a.user,
        "csrf": csrf,
        "hasPassword": a.user.password_hash.is_some(),
        "passwordLogin": !s.cfg.disable_password_login,
        "quota": { "limit": effective_limit(a.user.quota_bytes, s.cfg.default_quota), "used": used },
        "maxUpload": s.cfg.max_upload_bytes,
        "uploadMode": s.cfg.upload_mode.as_str(),
        "stripMetadata": s.cfg.strip_metadata,
        // Unknown (check pending) counts as ready: the browser falls back if it fails.
        "directReady": s.cfg.upload_mode == UploadMode::Direct
            && direct::cors_status(&s).problem().is_none(),
        "shortUrl": s.cfg.short_url.full,
        "publicUrl": s.cfg.public_url,
    })))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current: Option<String>,
    new: String,
}

pub async fn change_password(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<PasswordBody>,
) -> AppResult<HttpResponse> {
    if let Some(hash) = a.user.password_hash.clone() {
        let current = body.current.clone().unwrap_or_default();
        let ok = web::block(move || auth::verify_password(&hash, &current)).await?;
        if !ok {
            return Err(AppError::forbidden(
                "wrong_password",
                "current password is wrong",
            ));
        }
    }
    let keep = match &a.via {
        Via::Session { token, .. } => Some(token.clone()),
        Via::ApiKey => None,
    };
    auth::change_password(&s.db, a.user.id, &body.new, keep).await?;
    log::info!("user {} changed their password", a.user.username);
    Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
}

pub async fn list_keys(a: Auth, s: web::Data<State>) -> AppResult<HttpResponse> {
    Ok(HttpResponse::Ok().json(s.db.api_keys_for_user(a.user.id).await?))
}

#[derive(Deserialize)]
pub struct KeyBody {
    label: Option<String>,
}

pub async fn create_key(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<KeyBody>,
) -> AppResult<HttpResponse> {
    let key =
        auth::issue_api_key(&s.db, a.user.id, body.label.as_deref().unwrap_or("API key")).await?;
    Ok(HttpResponse::Created().json(serde_json::json!({ "key": key })))
}

pub async fn delete_key(
    a: Auth,
    s: web::Data<State>,
    id: web::Path<i64>,
) -> AppResult<HttpResponse> {
    if s.db.api_key_delete(a.user.id, *id).await? {
        Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
    } else {
        Err(AppError::not_found("key not found"))
    }
}

#[derive(Deserialize)]
pub struct SharexBody {
    kind: String,
}

/// Create a fresh API key and return a `ShareX` custom uploader config using it.
pub async fn sharex(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<SharexBody>,
) -> AppResult<HttpResponse> {
    let host = s.cfg.base_url.host.clone();
    let (filename, config) = match body.kind.as_str() {
        "files" => {
            let key = auth::issue_api_key(&s.db, a.user.id, "ShareX (files)").await?;
            let cfg = serde_json::json!({
                "Version": "15.0.0",
                "Name": format!("OGARI files ({host})"),
                "DestinationType": "ImageUploader, TextUploader, FileUploader",
                "RequestMethod": "POST",
                "RequestURL": s.cfg.base_url.join("api/files"),
                "Headers": { "x-api-key": key },
                "Body": "MultipartFormData",
                "FileFormName": "file",
                "URL": "{json:url}",
                "ThumbnailURL": "{json:thumbnailUrl}",
                "DeletionURL": "{json:deletionUrl}",
                "ErrorMessage": "{json:error.message}"
            });
            (format!("ogari-files-{host}.sxcu"), cfg)
        }
        "links" => {
            let key = auth::issue_api_key(&s.db, a.user.id, "ShareX (links)").await?;
            let cfg = serde_json::json!({
                "Version": "15.0.0",
                "Name": format!("OGARI links ({host})"),
                "DestinationType": "URLShortener",
                "RequestMethod": "POST",
                "RequestURL": s.cfg.base_url.join("api/links"),
                "Headers": { "x-api-key": key },
                "Body": "JSON",
                "Data": "{\"url\":\"{input}\"}",
                "URL": "{json:shortUrl}",
                "ErrorMessage": "{json:error.message}"
            });
            (format!("ogari-links-{host}.sxcu"), cfg)
        }
        _ => {
            return Err(AppError::bad_request(
                "invalid",
                "kind must be files or links",
            ));
        }
    };
    Ok(HttpResponse::Ok()
        .json(serde_json::json!({ "filename": filename.replace(':', "_"), "config": config })))
}

pub async fn identities(a: Auth, s: web::Data<State>) -> AppResult<HttpResponse> {
    let ids = s.db.identities_for_user(a.user.id).await?;
    let providers: Vec<_> = s
        .oidc
        .list()
        .into_iter()
        .map(|(id, name)| serde_json::json!({ "id": id, "name": name }))
        .collect();
    Ok(HttpResponse::Ok().json(serde_json::json!({ "identities": ids, "providers": providers })))
}

pub async fn unlink(a: Auth, s: web::Data<State>, id: web::Path<i64>) -> AppResult<HttpResponse> {
    if !oidc::can_unlink(&s, &a.user).await? {
        return Err(AppError::conflict(
            "last_login_method",
            "this is your only way to log in",
        ));
    }
    if s.db.identity_delete(a.user.id, *id).await? {
        Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
    } else {
        Err(AppError::not_found("identity not found"))
    }
}
