// SPDX-License-Identifier: MIT
//! The upload pipeline and crash recovery.
//!
//! Order of operations keeps the bucket and the database consistent:
//! 1. reserve a unique name (`pending_ops` row, also an intent log entry),
//! 2. make sure no untracked object already sits at that key,
//! 3. PUT the object (single request or multipart),
//! 4. insert the file row — if that fails the object is deleted again,
//! 5. drop the intent entry.
//!
//! On startup [`recover_pending`] rolls back or finishes any half-done operation.

use std::path::{Path, PathBuf};

use actix_web::web;
use serde::Serialize;

use super::thumbs::{self, ThumbJob};
use super::{IMMUTABLE, State};
use crate::db::{DbError, NewFile, User};
use crate::domain::{content_type, naming};
use crate::error::{AppError, AppResult};
use crate::services::quota::Reservation;
use crate::storage::s3::ObjectMeta;
use crate::util::{now, random_token, sha256_hex};

/// A temporary file removed on drop unless kept.
pub struct TempFile(Option<PathBuf>);

impl TempFile {
    pub fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }
    pub fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }
    /// Take ownership of the path; the caller becomes responsible for removing it.
    pub fn keep(mut self) -> PathBuf {
        self.0.take().unwrap_or_default()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A file fully received and spooled to disk by the HTTP layer.
pub struct Spooled {
    pub temp: TempFile,
    pub size: u64,
    pub sha256: String,
    pub original: String,
    pub declared_type: Option<String>,
}

/// What a successful upload returns to clients.
#[derive(Debug, Clone, Serialize)]
pub struct Stored {
    pub name: String,
    pub url: String,
    #[serde(rename = "deletionUrl")]
    pub deletion_url: String,
    #[serde(rename = "thumbnailUrl")]
    pub thumbnail_url: Option<String>,
    pub size: u64,
    #[serde(rename = "type")]
    pub content_type: String,
    pub original: String,
}

/// Reserve a fresh name that is free in the database, not being uploaded and not
/// present as an untracked object in the bucket. Returns (name, pending op id).
async fn reserve_name(state: &State, original: &str) -> AppResult<(String, i64)> {
    for _ in 0..10 {
        let name =
            naming::generate_name(state.cfg.name_length, state.cfg.mixed_case_names, original);
        if state.db.file_by_name(name.clone()).await?.is_some() {
            continue;
        }
        let op = match state
            .db
            .pending_add("upload".into(), name.clone(), None)
            .await
        {
            Ok(id) => id,
            Err(DbError::Conflict) => continue,
            Err(e) => return Err(e.into()),
        };
        let bucket = state.bucket.clone();
        let key = name.clone();
        match web::block(move || bucket.head(&key)).await? {
            Ok(None) => return Ok((name, op)),
            Ok(Some(_)) => {
                log::warn!("untracked object already at {name}; picking another name");
                state.db.pending_remove(op).await?;
            }
            Err(e) => {
                state.db.pending_remove(op).await?;
                return Err(e.into());
            }
        }
    }
    Err(AppError::internal(
        "could not find a free file name after 10 attempts",
    ))
}

/// Store a spooled upload for `user`. The quota `reservation` is released once the
/// file row exists (from then on the bytes are counted from the database).
pub async fn store(
    state: &State,
    user: &User,
    sp: Spooled,
    reservation: Reservation,
) -> AppResult<Stored> {
    let original = naming::sanitize_original(&sp.original);
    let ext = naming::clean_extension(&original);
    let ctype = content_type::effective(sp.declared_type.as_deref(), ext.as_deref());
    let (name, op) = reserve_name(state, &original).await?;

    let meta = ObjectMeta {
        content_type: ctype.clone(),
        cache_control: Some(IMMUTABLE.into()),
        content_disposition: Some(content_type::content_disposition(&original)),
    };
    let bucket = state.bucket.clone();
    let (key, path, size) = (name.clone(), sp.temp.path().to_path_buf(), sp.size);
    let (threshold, part) = (state.cfg.multipart_threshold, state.cfg.part_size);
    let put = web::block(move || {
        if size >= threshold {
            bucket.put_file_multipart(&key, &path, size, part, &meta)
        } else {
            bucket.put_file(&key, &path, size, &meta)
        }
    })
    .await?;
    if let Err(e) = put {
        state.db.pending_remove(op).await?;
        return Err(e.into());
    }

    let delete_token = random_token();
    let insert = state
        .db
        .file_insert(NewFile {
            name: name.clone(),
            object_key: name.clone(),
            user_id: user.id,
            original: original.clone(),
            content_type: ctype.clone(),
            size: size as i64,
            sha256: Some(sp.sha256.clone()),
            delete_token_hash: Some(sha256_hex(delete_token.as_bytes())),
            thumb_key: None,
            quarantined: false,
            source: "upload".into(),
            created_at: now(),
        })
        .await;
    if let Err(e) = insert {
        let bucket = state.bucket.clone();
        let key = name.clone();
        if let Err(del) = web::block(move || bucket.delete(&key)).await? {
            log::error!("rollback of {name} failed ({del}); kept in pending_ops for recovery");
            return Err(e.into());
        }
        state.db.pending_remove(op).await?;
        return Err(e.into());
    }
    state.db.pending_remove(op).await?;
    drop(reservation);

    let thumbnail_url = if thumbs::wanted(&state.cfg, &ctype) {
        let job = ThumbJob {
            name: name.clone(),
            source: sp.temp.keep(),
            content_type: ctype.clone(),
        };
        state
            .thumbs
            .try_enqueue(job)
            .then(|| state.cfg.file_url(&thumbs::thumb_key(&name)))
    } else {
        None
    };

    log::info!("user {} uploaded {name} ({} bytes)", user.username, size);
    Ok(Stored {
        url: state.cfg.file_url(&name),
        deletion_url: state.cfg.base_url.join(&format!("delete/{delete_token}")),
        thumbnail_url,
        size,
        content_type: ctype,
        original,
        name,
    })
}

/// Finish or roll back operations interrupted by a crash or restart.
pub async fn recover_pending(state: &State) -> AppResult<()> {
    for op in state.db.pending_all().await? {
        let exists = state.db.file_by_name(op.object_key.clone()).await?;
        let bucket = state.bucket.clone();
        let (key, extra) = (op.object_key.clone(), op.extra_key.clone());
        let res = match (op.kind.as_str(), exists) {
            // Upload without a row: remove the possibly orphaned object.
            ("upload", None) => web::block(move || bucket.delete(&key)).await?,
            // Delete interrupted: finish it.
            ("delete", row) => {
                let r = web::block(move || {
                    bucket.delete(&key)?;
                    if let Some(t) = extra {
                        bucket.delete(&t)?;
                    }
                    Ok::<_, crate::storage::s3::S3Error>(())
                })
                .await?;
                if r.is_ok() && row.is_some() {
                    state.db.file_delete(op.object_key.clone()).await?;
                }
                r
            }
            // Upload finished (row exists) or unknown kind: nothing to undo.
            _ => Ok(()),
        };
        match res {
            Ok(()) => {
                log::info!("recovered pending {} of {}", op.kind, op.object_key);
                state.db.pending_remove(op.id).await?;
            }
            Err(e) => log::warn!(
                "could not recover pending {} of {}: {e}",
                op.kind,
                op.object_key
            ),
        }
    }
    Ok(())
}

/// Remove leftovers in the spool directory from a previous run.
pub fn sweep_tmp(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
