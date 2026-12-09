// SPDX-License-Identifier: MIT
//! Listing, viewing and deleting files.

use actix_web::web;
use serde::Serialize;

use super::thumbs::{self, ThumbJob, ThumbSource, ThumbStore};
use super::{IMMUTABLE, State, uploads};
use crate::db::{DbError, FileQuery, FileRec, Page, User};
use crate::domain::{content_type, naming};
use crate::error::{AppError, AppResult};
use crate::storage::s3::ObjectMeta;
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

/// A file `actor` may edit: their own, or any file for admins. Others get "not found".
async fn editable(state: &State, actor: &User, name: &str) -> AppResult<FileRec> {
    let f = state
        .db
        .file_by_name(name.to_string())
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    if f.user_id != actor.id && !actor.is_admin {
        return Err(AppError::not_found("file not found"));
    }
    if f.quarantined && !actor.is_admin {
        return Err(AppError::not_found("file not found"));
    }
    Ok(f)
}

/// Object metadata for a stored file (type as recorded, immutable cache, download name).
fn meta_for(f: &FileRec, original: &str) -> ObjectMeta {
    ObjectMeta {
        content_type: f.content_type.clone(),
        cache_control: Some(IMMUTABLE.into()),
        content_disposition: Some(content_type::content_disposition(original)),
    }
}

/// Rename a file's display (download) name. The public link does not change; the
/// object's `Content-Disposition` is rewritten and the cached copy purged.
pub async fn rename(
    state: &State,
    actor: &User,
    name: &str,
    original: &str,
) -> AppResult<FileView> {
    let f = editable(state, actor, name).await?;
    let clean = naming::sanitize_original(original.trim());
    if clean.is_empty() || original.trim().is_empty() {
        return Err(AppError::bad_request(
            "bad_name",
            "the name must not be empty",
        ));
    }
    if clean != f.original {
        let (bucket, key, meta) = (
            state.bucket.clone(),
            f.object_key.clone(),
            meta_for(&f, &clean),
        );
        web::block(move || bucket.copy_replace_meta(&key, &meta)).await??;
        state
            .db
            .file_set_original(f.name.clone(), clean.clone())
            .await?;
        state.purge_later(vec![state.cfg.file_url(&f.object_key)]);
        log::info!("{} renamed {} to {clean:?}", actor.username, f.name);
    }
    let f = state
        .db
        .file_by_name(f.name.clone())
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    Ok(view(state, f))
}

/// `pending_ops.extra_key` for a move: `src\ndst`.
pub(crate) fn move_ref(src: &str, dst: &str) -> String {
    format!("{src}\n{dst}")
}

/// Quarantine (`true`) or release (`false`) a file: admins only. The object moves
/// between `<name>` and `quarantine/<name>`; copy, record, then delete the old copy,
/// guarded by a `move` intent so a crash never loses the file.
pub async fn set_quarantine(
    state: &State,
    actor: &User,
    name: &str,
    quarantine: bool,
) -> AppResult<FileView> {
    if !actor.is_admin {
        return Err(AppError::forbidden(
            "admin_only",
            "only admins can quarantine files",
        ));
    }
    let f = editable(state, actor, name).await?;
    if f.quarantined == quarantine {
        return Ok(view(state, f));
    }
    let src = f.object_key.clone();
    let dst = if quarantine {
        format!("quarantine/{}", f.name)
    } else {
        f.name.clone()
    };
    let op = match state
        .db
        .pending_add("move".into(), f.name.clone(), Some(move_ref(&src, &dst)))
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
    let (bucket, s2, d2, meta) = (
        state.bucket.clone(),
        src.clone(),
        dst.clone(),
        meta_for(&f, &f.original),
    );
    if let Err(e) = web::block(move || bucket.copy_object(&s2, &d2, &meta)).await? {
        state.db.pending_remove(op).await?;
        return Err(e.into());
    }
    state
        .db
        .file_set_quarantine(f.name.clone(), dst.clone(), quarantine)
        .await?;
    let (bucket, s2) = (state.bucket.clone(), src.clone());
    match web::block(move || bucket.delete(&s2)).await? {
        Ok(()) => state.db.pending_remove(op).await?,
        Err(e) => log::warn!(
            "moved {} but the old copy {src} stays until recovery: {e}",
            f.name
        ),
    }
    state.purge_later(vec![state.cfg.file_url(&src)]);

    // The thumbnail could reveal a quarantined file: drop it; make a new one on release.
    if quarantine {
        if let (Some(k), Some(store)) = (f.thumb_key.clone(), f.thumb_store) {
            state.db.file_set_thumb(f.name.clone(), None).await?;
            let (cfg, bucket, k2) = (state.cfg.clone(), state.bucket.clone(), k.clone());
            if let Err(e) = web::block(move || thumbs::remove(&cfg, &bucket, &k2, store)).await? {
                log::warn!("could not delete thumbnail {k}: {e}");
            }
            if store == ThumbStore::S3 {
                state.purge_later(vec![state.cfg.file_url(&k)]);
            }
        }
    } else if thumbs::wanted(&state.cfg, &f.content_type) {
        state.thumbs.try_enqueue(ThumbJob {
            name: f.name.clone(),
            key: thumbs::fresh_key(&f.name),
            source: ThumbSource::Bucket(dst.clone()),
            content_type: f.content_type.clone(),
        });
    }
    log::info!(
        "{} {} {}",
        actor.username,
        if quarantine {
            "quarantined"
        } else {
            "released"
        },
        f.name
    );
    let f = state
        .db
        .file_by_name(f.name.clone())
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    Ok(view(state, f))
}

/// Queue a fresh thumbnail for one file; the old one is removed once the new one exists.
/// Returns the URL the new thumbnail will have.
pub async fn regenerate_thumbnail(state: &State, actor: &User, name: &str) -> AppResult<String> {
    let f = editable(state, actor, name).await?;
    if f.quarantined {
        return Err(AppError::bad_request(
            "quarantined",
            "quarantined files have no thumbnail",
        ));
    }
    if !thumbs::wanted(&state.cfg, &f.content_type) {
        return Err(AppError::bad_request(
            "not_thumbnailable",
            format!(
                "no thumbnails for {} here{}",
                f.content_type,
                if content_type::ffmpeg_thumbnail(&f.content_type) {
                    " (needs the ffmpeg image variant or OGARI_FFMPEG_PATH)"
                } else {
                    ""
                }
            ),
        ));
    }
    let key = thumbs::fresh_key(&f.name);
    let url = thumbs::url(&state.cfg, &key, state.cfg.thumb_storage);
    let queued = state.thumbs.try_enqueue(ThumbJob {
        name: f.name.clone(),
        key,
        source: ThumbSource::Bucket(f.object_key.clone()),
        content_type: f.content_type.clone(),
    });
    if !queued {
        return Err(AppError::conflict(
            "busy",
            "the thumbnail queue is full or disabled, retry shortly",
        ));
    }
    Ok(url)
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
