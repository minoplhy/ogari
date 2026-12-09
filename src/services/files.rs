// SPDX-License-Identifier: MIT
//! Listing, viewing and deleting files.

use actix_web::web;
use serde::Serialize;

use super::thumbs::{self, ThumbStore};
use super::{State, uploads};
use crate::db::{DbError, FileQuery, FileRec, Page, User};
use crate::error::{AppError, AppResult};
use crate::util::sha256_hex;

/// File as shown to API clients and the dashboard.
#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    pub name: String,
    pub url: String,
    #[serde(rename = "thumbnailUrl")]
    pub thumbnail_url: Option<String>,
    pub original: String,
    #[serde(rename = "type")]
    pub content_type: String,
    pub size: i64,
    pub created_at: i64,
    pub user_id: i64,
    pub username: String,
    pub quarantined: bool,
    pub status: String,
    pub source: String,
}

/// Public URL of a file's thumbnail, wherever it is stored.
pub fn thumb_url(state: &State, f: &FileRec) -> Option<String> {
    let key = f.thumb_key.as_deref()?;
    Some(thumbs::url(
        &state.cfg,
        key,
        f.thumb_store.unwrap_or(ThumbStore::S3),
    ))
}

pub fn view(state: &State, f: FileRec) -> FileView {
    FileView {
        url: state.cfg.file_url(&f.object_key),
        thumbnail_url: thumb_url(state, &f),
        name: f.name,
        original: f.original,
        content_type: f.content_type,
        size: f.size,
        created_at: f.created_at,
        user_id: f.user_id,
        username: f.username,
        quarantined: f.quarantined,
        status: f.status,
        source: f.source,
    }
}

/// List files: a user's own, or everyone's (admins only, `all = true`).
pub async fn list(
    state: &State,
    actor: &User,
    all: bool,
    q: Option<String>,
    page: i64,
    per_page: i64,
) -> AppResult<Page<FileView>> {
    if all && !actor.is_admin {
        return Err(AppError::forbidden(
            "admin_only",
            "only admins can list all files",
        ));
    }
    let p = state
        .db
        .file_list(FileQuery {
            user_id: if all { None } else { Some(actor.id) },
            q,
            include_quarantined: actor.is_admin,
            page,
            per_page,
        })
        .await?;
    Ok(Page {
        total: p.total,
        items: p.items.into_iter().map(|f| view(state, f)).collect(),
    })
}

/// Delete a file's object(s), then its row; purge the CDN. Errors leave the row.
pub async fn delete(state: &State, f: &FileRec) -> AppResult<()> {
    let thumb = f
        .thumb_key
        .clone()
        .map(|k| (k, f.thumb_store.unwrap_or(ThumbStore::S3)));
    let op = match state
        .db
        .pending_add(
            "delete".into(),
            f.object_key.clone(),
            thumb.as_ref().map(|(k, s)| uploads::thumb_ref(k, *s)),
        )
        .await
    {
        Ok(id) => id,
        Err(DbError::Conflict) => {
            return Err(AppError::conflict(
                "busy",
                "this file is being processed, retry shortly",
            ));
        }
        Err(e) => return Err(e.into()),
    };
    let (cfg, bucket) = (state.cfg.clone(), state.bucket.clone());
    let (key, th) = (f.object_key.clone(), thumb.clone());
    let res = web::block(move || {
        bucket.delete(&key)?;
        if let Some((t, store)) = th
            && let Err(e) = thumbs::remove(&cfg, &bucket, &t, store)
        {
            log::warn!("could not delete thumbnail {t}: {e}");
        }
        Ok::<_, crate::storage::s3::S3Error>(())
    })
    .await?;
    if let Err(e) = res {
        state.db.pending_remove(op).await?;
        return Err(e.into());
    }
    state.db.file_delete(f.name.clone()).await?;
    state.db.pending_remove(op).await?;
    let mut urls = vec![state.cfg.file_url(&f.object_key)];
    if let Some((t, ThumbStore::S3)) = &thumb {
        urls.push(state.cfg.file_url(t));
    }
    state.purge_later(urls);
    log::info!("deleted {}", f.name);
    Ok(())
}

/// Delete by name on behalf of `actor` (owner or admin).
pub async fn delete_by_name(state: &State, actor: &User, name: &str) -> AppResult<()> {
    let f = state
        .db
        .file_by_name(name.to_string())
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    if f.user_id != actor.id && !actor.is_admin {
        return Err(AppError::not_found("file not found"));
    }
    delete(state, &f).await
}

/// Look up the file a deletion token belongs to.
pub async fn by_delete_token(state: &State, token: &str) -> AppResult<Option<FileRec>> {
    if token.is_empty() || token.len() > 128 {
        return Ok(None);
    }
    Ok(state
        .db
        .file_by_delete_token(sha256_hex(token.as_bytes()))
        .await?)
}
