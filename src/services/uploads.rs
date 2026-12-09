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

use super::metadata;
use super::thumbs::{self, ThumbJob, ThumbSource, ThumbStore};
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
pub(crate) async fn reserve_name(
    state: &State,
    original: &str,
    kind: &str,
) -> AppResult<(String, i64)> {
    for _ in 0..10 {
        let name =
            naming::generate_name(state.cfg.name_length, state.cfg.mixed_case_names, original);
        if state.db.file_by_name(name.clone()).await?.is_some() {
            continue;
        }
        let op = match state.db.pending_add(kind.into(), name.clone(), None).await {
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
    let sp = if state.cfg.strip_metadata {
        strip_metadata(state, sp).await?
    } else {
        sp
    };
    let original = naming::sanitize_original(&sp.original);
    let ext = naming::clean_extension(&original);
    let ctype = content_type::effective(sp.declared_type.as_deref(), ext.as_deref());
    let (name, op) = reserve_name(state, &original, "upload").await?;

    let meta = ObjectMeta {
        content_type: ctype.clone(),
        cache_control: Some(IMMUTABLE.into()),
        // The public name only: the original file name never reaches the bucket.
        content_disposition: Some(content_type::content_disposition(&name)),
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

    let stored = finish(
        state,
        user,
        Finish {
            name,
            op,
            size,
            content_type: ctype,
            original,
            sha256: Some(sp.sha256.clone()),
            source: "upload",
            thumb_source: ThumbSource::Local(sp.temp.keep()),
        },
    )
    .await;
    drop(reservation);
    stored
}

/// An object that is already in the bucket, waiting for its row.
pub(crate) struct Finish {
    pub name: String,
    /// The `pending_ops` entry guarding this upload.
    pub op: i64,
    pub size: u64,
    pub content_type: String,
    pub original: String,
    pub sha256: Option<String>,
    pub source: &'static str,
    pub thumb_source: ThumbSource,
}

/// Insert the row for an uploaded object (deleting the object again if that fails),
/// clear the intent entry and queue the thumbnail.
pub(crate) async fn finish(state: &State, user: &User, f: Finish) -> AppResult<Stored> {
    let Finish {
        name,
        op,
        size,
        content_type: ctype,
        original,
        sha256,
        source,
        thumb_source,
    } = f;
    let discard = |src: &ThumbSource| {
        if let ThumbSource::Local(p) = src {
            let _ = std::fs::remove_file(p);
        }
    };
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
            sha256,
            delete_token_hash: Some(sha256_hex(delete_token.as_bytes())),
            thumb_key: None,
            quarantined: false,
            source: source.into(),
            created_at: now(),
        })
        .await;
    if let Err(e) = insert {
        discard(&thumb_source);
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

    let thumbnail_url = if thumbs::wanted(&state.cfg, &ctype) {
        let key = thumbs::fresh_key(&name);
        let url = thumbs::url(&state.cfg, &key, state.cfg.thumb_storage);
        let job = ThumbJob {
            name: name.clone(),
            key,
            source: thumb_source,
            content_type: ctype.clone(),
        };
        state.thumbs.try_enqueue(job).then_some(url)
    } else {
        discard(&thumb_source);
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

/// `pending_ops.extra_key` for a thumbnail: `local:<key>` or `s3:<key>`.
pub(crate) fn thumb_ref(key: &str, store: ThumbStore) -> String {
    format!("{}:{key}", store.as_str())
}

/// Inverse of [`thumb_ref`]; entries from before locations existed are S3 keys.
pub(crate) fn parse_thumb_ref(r: &str) -> (String, ThumbStore) {
    match r.split_once(':') {
        Some((loc, key)) if ThumbStore::parse(loc).is_some() => (
            key.to_string(),
            ThumbStore::parse(loc).unwrap_or(ThumbStore::S3),
        ),
        _ => (r.to_string(), ThumbStore::S3),
    }
}

/// Remove image metadata from a spooled upload (JPEG/PNG/WebP; other files unchanged).
/// Size and SHA-256 are recomputed for the cleaned bytes.
async fn strip_metadata(state: &State, sp: Spooled) -> AppResult<Spooled> {
    let src = sp.temp.path().to_path_buf();
    let dst = TempFile::new(
        state
            .cfg
            .tmp_dir()
            .join(format!("strip-{}", crate::util::random_alnum(16, false))),
    );
    let dst_path = dst.path().to_path_buf();
    let res = web::block(move || {
        let kind = metadata::strip_file(&src, &dst_path)?;
        if kind.is_none() {
            return Ok(None);
        }
        let (size, sha) = hash_file(&dst_path).map_err(metadata::BadImage::from)?;
        Ok::<_, metadata::BadImage>(Some((size, sha)))
    })
    .await?;
    match res {
        Ok(None) => Ok(sp),
        Ok(Some((size, sha256))) => Ok(Spooled {
            temp: dst,
            size,
            sha256,
            ..sp
        }),
        Err(e) => Err(AppError::bad_request(
            "bad_image",
            format!("the image could not be processed: {e}"),
        )),
    }
}

fn hash_file(path: &Path) -> std::io::Result<(u64, String)> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let n = std::io::copy(&mut f, &mut h)?;
    Ok((n, crate::util::hex(&h.finalize())))
}

/// Finish or roll back operations interrupted by a crash or restart.
pub async fn recover_pending(state: &State) -> AppResult<()> {
    for op in state.db.pending_all().await? {
        let exists = state.db.file_by_name(op.object_key.clone()).await?;
        let (cfg, bucket) = (state.cfg.clone(), state.bucket.clone());
        let (key, extra) = (op.object_key.clone(), op.extra_key.clone());
        let res = match (op.kind.as_str(), exists) {
            // Upload without a row: remove the possibly orphaned object.
            ("upload", None) => web::block(move || bucket.delete(&key)).await?,
            // Browser upload without a row: abort its multipart upload (id in extra_key)
            // so no hidden parts keep billing, then remove any completed object.
            ("direct", None) => {
                web::block(move || {
                    if let Some(id) = extra {
                        bucket.abort_multipart(&key, &id)?;
                    }
                    bucket.delete(&key)
                })
                .await?
            }
            // Quarantine move interrupted: keep the copy the row points to, drop the other.
            ("move", row) => {
                let (src, dst) = extra
                    .as_deref()
                    .and_then(|e| e.split_once('\n'))
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .unwrap_or_default();
                let keep = row.map(|r| r.object_key);
                web::block(move || {
                    for k in [src, dst] {
                        if !k.is_empty() && keep.as_deref() != Some(k.as_str()) {
                            bucket.delete(&k)?;
                        }
                    }
                    Ok::<_, crate::storage::s3::S3Error>(())
                })
                .await?
            }
            // Delete interrupted: finish it.
            ("delete", row) => {
                let r = web::block(move || {
                    bucket.delete(&key)?;
                    if let Some(t) = extra {
                        let (tk, store) = parse_thumb_ref(&t);
                        thumbs::remove(&cfg, &bucket, &tk, store)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_refs_round_trip() {
        let r = thumb_ref("thumbs/a.png.jpg", ThumbStore::Local);
        assert_eq!(r, "local:thumbs/a.png.jpg");
        assert_eq!(
            parse_thumb_ref(&r),
            ("thumbs/a.png.jpg".to_string(), ThumbStore::Local)
        );
        assert_eq!(
            parse_thumb_ref("thumbs/old.jpg"),
            ("thumbs/old.jpg".to_string(), ThumbStore::S3)
        );
    }
}
