// SPDX-License-Identifier: MIT
//! Admin: users and storage health.

use actix_web::{HttpResponse, web};
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::http::extract::AdminAuth;
use crate::services::{State, auth, direct, oidc, reconcile};

pub async fn users(_a: AdminAuth, s: web::Data<State>) -> AppResult<HttpResponse> {
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "users": s.db.user_list().await?,
        "defaultQuota": s.cfg.default_quota,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    username: String,
    #[serde(default)]
    is_admin: bool,
    quota: Option<i64>,
}

pub async fn create_user(
    a: AdminAuth,
    s: web::Data<State>,
    body: web::Json<CreateBody>,
) -> AppResult<HttpResponse> {
    let (id, temp) =
        auth::create_user(&s.db, body.username.trim(), body.is_admin, body.quota).await?;
    log::info!(
        "admin {} created user {}",
        a.0.user.username,
        body.username.trim()
    );
    Ok(HttpResponse::Created().json(
        serde_json::json!({ "id": id, "username": body.username.trim(), "tempPassword": temp }),
    ))
}

/// `quota`: absent = unchanged, `null` = instance default, `0` = unlimited, n = bytes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::option_option)] // absent vs null are different requests here
pub struct UpdateBody {
    is_admin: Option<bool>,
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    quota: Option<Option<i64>>,
}

#[allow(clippy::option_option)]
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

pub async fn update_user(
    a: AdminAuth,
    s: web::Data<State>,
    id: web::Path<i64>,
    body: web::Json<UpdateBody>,
) -> AppResult<HttpResponse> {
    let id = *id;
    if s.db.user_by_id(id).await?.is_none() {
        return Err(AppError::not_found("user not found"));
    }
    if id == a.0.user.id && (body.is_admin == Some(false) || body.enabled == Some(false)) {
        return Err(AppError::conflict(
            "self_lockout",
            "you cannot remove your own admin rights or disable yourself",
        ));
    }
    s.db.user_update_flags(id, body.is_admin, body.enabled)
        .await?;
    if let Some(q) = body.quota {
        if q.is_some_and(|v| v < 0) {
            return Err(AppError::bad_request("invalid", "quota must be ≥ 0"));
        }
        s.db.user_update_quota(id, q).await?;
    }
    if body.enabled == Some(false) {
        s.db.sessions_delete_for_user(id, None).await?;
    }
    Ok(HttpResponse::Ok().json(s.db.user_by_id(id).await?))
}

pub async fn reset_password(
    a: AdminAuth,
    s: web::Data<State>,
    id: web::Path<i64>,
) -> AppResult<HttpResponse> {
    let user =
        s.db.user_by_id(*id)
            .await?
            .ok_or_else(|| AppError::not_found("user not found"))?;
    let temp = auth::reset_password(&s.db, user.id).await?;
    log::info!(
        "admin {} reset the password of {}",
        a.0.user.username,
        user.username
    );
    Ok(HttpResponse::Ok().json(serde_json::json!({ "tempPassword": temp })))
}

pub async fn identities(
    _a: AdminAuth,
    s: web::Data<State>,
    id: web::Path<i64>,
) -> AppResult<HttpResponse> {
    Ok(HttpResponse::Ok().json(s.db.identities_for_user(*id).await?))
}

pub async fn unlink(
    _a: AdminAuth,
    s: web::Data<State>,
    path: web::Path<(i64, i64)>,
) -> AppResult<HttpResponse> {
    let (uid, iid) = *path;
    let user =
        s.db.user_by_id(uid)
            .await?
            .ok_or_else(|| AppError::not_found("user not found"))?;
    if !oidc::can_unlink(&s, &user).await? {
        return Err(AppError::conflict(
            "last_login_method",
            "this is the user's only way to log in; reset their password first",
        ));
    }
    if s.db.identity_delete(uid, iid).await? {
        Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
    } else {
        Err(AppError::not_found("identity not found"))
    }
}

pub async fn storage(_a: AdminAuth, s: web::Data<State>) -> AppResult<HttpResponse> {
    let report =
        s.db.meta_get(reconcile::REPORT_KEY.into())
            .await?
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok());
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "report": report,
        "uploads": uploads_status(&s),
    })))
}

/// Upload mode and the last CORS self-check, for the Storage page.
fn uploads_status(s: &State) -> serde_json::Value {
    let cors = direct::cors_status(s);
    serde_json::json!({
        "mode": s.cfg.upload_mode.as_str(),
        "corsChecked": cors != direct::CorsStatus::Unchecked,
        "corsProblem": cors.problem(),
        "inProgress": s.direct.len(),
        "thumbStorage": s.cfg.thumb_storage.as_str(),
    })
}

pub async fn storage_check(_a: AdminAuth, s: web::Data<State>) -> AppResult<HttpResponse> {
    let rep = reconcile::run(
        &s.db,
        s.bucket.clone(),
        &s.cfg.thumb_dir(),
        &reconcile::Options::for_config(&s.cfg),
    )
    .await?;
    if s.cfg.upload_mode == crate::config::UploadMode::Direct {
        direct::check_cors(&s).await;
    }
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "report": rep,
        "uploads": uploads_status(&s),
    })))
}
