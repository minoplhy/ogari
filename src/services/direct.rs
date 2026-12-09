// SPDX-License-Identifier: MIT
//! Direct uploads: the dashboard sends file bytes straight to the bucket with
//! short-lived presigned URLs, so they never pass through OGARI
//! (`OGARI_UPLOAD_MODE=direct`, the default). API clients keep using the proxied path.
//!
//! The server still decides everything that matters:
//! - the name and the content type (both are signed into the URL, so dangerous types
//!   stay neutralised), and the exact size (`content-length` is signed too);
//! - the quota, reserved up front exactly like a proxied upload;
//! - the result: on completion the object is checked with HEAD (size and type) before
//!   its row is written, otherwise it is deleted.
//!
//! A `pending_ops` row of kind `direct` (with the multipart upload id) makes every
//! abandoned upload recoverable: the expiry sweeper and startup recovery abort the
//! multipart upload and delete any object that never got a row.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use actix_web::web;
use serde::Serialize;

use super::quota::Reservation;
use super::thumbs::ThumbSource;
use super::uploads::{self, Finish, Stored};
use super::{IMMUTABLE, State};
use crate::config::UploadMode;
use crate::db::User;
use crate::domain::quota::effective_limit;
use crate::domain::{content_type, naming};
use crate::error::{AppError, AppResult};
use crate::storage::s3::{ObjectMeta, effective_part_size};
use crate::util::{now, random_alnum};

/// Part URLs handed out per request.
pub const PART_BATCH: u32 = 50;
/// Extra time after URL expiry before an unfinished upload is cleaned up.
const GRACE_SECS: i64 = 300;

struct Session {
    user_id: i64,
    name: String,
    op: i64,
    size: u64,
    content_type: String,
    original: String,
    multipart: Option<(String, u64, u32)>, // (upload id, part size, part count)
    expires_at: i64,
    _reservation: Reservation,
}

impl Session {
    fn part_len(&self, n: u32) -> Option<u64> {
        let (_, part, count) = self.multipart.as_ref()?;
        (1..=*count).contains(&n).then(|| {
            let start = u64::from(n - 1) * part;
            (*part).min(self.size - start)
        })
    }
}

/// Browser uploads in progress. In memory: a restart drops them, and startup recovery
/// cleans up their objects through `pending_ops`.
#[derive(Default)]
pub struct DirectSessions {
    map: Mutex<HashMap<String, Session>>,
    cors: Mutex<CorsStatus>,
}

/// Result of the last CORS self-check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CorsStatus {
    #[default]
    Unchecked,
    Ok,
    /// The bucket would refuse browser uploads, and why.
    Problem(String),
}

impl CorsStatus {
    pub fn problem(&self) -> Option<&str> {
        match self {
            Self::Problem(p) => Some(p),
            _ => None,
        }
    }
}

impl DirectSessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remove and return a session owned by `user_id`.
    fn take(&self, id: &str, user_id: i64) -> Option<Session> {
        let mut m = self.lock();
        if m.get(id).is_some_and(|s| s.user_id == user_id) {
            m.remove(id)
        } else {
            None
        }
    }

    /// Number of uploads in progress.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Serialize)]
pub struct PartUrl {
    pub n: u32,
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct Multipart {
    #[serde(rename = "partSize")]
    pub part_size: u64,
    pub parts: u32,
    /// The first batch of part URLs; ask `…/parts` for more.
    pub urls: Vec<PartUrl>,
}

#[derive(Debug, Serialize)]
pub struct InitOut {
    pub id: String,
    pub name: String,
    /// Single PUT target (small files).
    pub url: Option<String>,
    /// Headers the browser must send unchanged with the single PUT.
    pub headers: BTreeMap<String, String>,
    pub multipart: Option<Multipart>,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

fn quota_error() -> AppError {
    AppError::forbidden(
        "quota_exceeded",
        "this upload would exceed your storage quota",
    )
}

fn not_found() -> AppError {
    AppError::not_found("upload session not found or expired")
}

/// Start a browser upload.
pub async fn init(
    state: &State,
    user: &User,
    original: &str,
    size: u64,
    declared_type: Option<&str>,
) -> AppResult<InitOut> {
    if state.cfg.upload_mode != UploadMode::Direct {
        return Err(AppError::conflict(
            "direct_disabled",
            "direct uploads are disabled; upload through the server",
        ));
    }
    let max = state.cfg.max_upload_bytes;
    if size > max {
        return Err(AppError::too_large(format!(
            "file exceeds the {} upload limit",
            crate::util::fmt_bytes(max)
        )));
    }
    let limit = effective_limit(user.quota_bytes, state.cfg.default_quota);
    let stored_bytes = state.db.user_used_bytes(user.id).await? as u64;
    let reservation = state
        .quota
        .try_reserve(user.id, limit, stored_bytes, size)
        .ok_or_else(quota_error)?;

    let original = naming::sanitize_original(original);
    let ext = naming::clean_extension(&original);
    let ctype = content_type::effective(declared_type, ext.as_deref());
    let (name, op) = uploads::reserve_name(state, &original, "direct").await?;
    let meta = ObjectMeta {
        content_type: ctype.clone(),
        cache_control: Some(IMMUTABLE.into()),
        // The public name only: the original file name never reaches the bucket.
        content_disposition: Some(content_type::content_disposition(&name)),
    };
    let ttl = state.cfg.direct_url_ttl;
    let expires_at = now() + ttl as i64;
    let id = random_alnum(32, true);

    let mut out = InitOut {
        id: id.clone(),
        name: name.clone(),
        url: None,
        headers: BTreeMap::new(),
        multipart: None,
        expires_at,
    };
    let multipart = if size >= state.cfg.multipart_threshold {
        let (bucket, key, m) = (state.bucket.clone(), name.clone(), meta.clone());
        let upload_id = match web::block(move || bucket.create_multipart(&key, &m)).await? {
            Ok(u) => u,
            Err(e) => {
                state.db.pending_remove(op).await?;
                return Err(e.into());
            }
        };
        state
            .db
            .pending_set_extra(op, Some(upload_id.clone()))
            .await?;
        let part = effective_part_size(size, state.cfg.part_size);
        let count = u32::try_from(size.div_ceil(part).max(1)).unwrap_or(u32::MAX);
        Some((upload_id, part, count))
    } else {
        out.url = Some(state.bucket.presign_put(&name, &meta, size, ttl));
        for (k, v) in [
            ("content-type", Some(meta.content_type.clone())),
            ("cache-control", meta.cache_control.clone()),
            ("content-disposition", meta.content_disposition.clone()),
        ] {
            if let Some(v) = v {
                out.headers.insert(k.into(), v);
            }
        }
        None
    };
    let session = Session {
        user_id: user.id,
        name: name.clone(),
        op,
        size,
        content_type: ctype,
        original,
        multipart,
        expires_at: expires_at + GRACE_SECS,
        _reservation: reservation,
    };
    if let Some((_, part, count)) = &session.multipart {
        out.multipart = Some(Multipart {
            part_size: *part,
            parts: *count,
            urls: part_urls(
                state,
                &session,
                &(1..=(*count).min(PART_BATCH)).collect::<Vec<_>>(),
            ),
        });
    }
    state.direct.lock().insert(id, session);
    log::info!(
        "user {} started a direct upload of {name} ({size} bytes)",
        user.username
    );
    Ok(out)
}

fn part_urls(state: &State, s: &Session, numbers: &[u32]) -> Vec<PartUrl> {
    let Some((upload_id, _, _)) = &s.multipart else {
        return Vec::new();
    };
    let ttl = u64::try_from(s.expires_at - GRACE_SECS - now())
        .unwrap_or(0)
        .max(60);
    numbers
        .iter()
        .filter_map(|&n| {
            s.part_len(n).map(|len| PartUrl {
                n,
                url: state.bucket.presign_part(&s.name, upload_id, n, len, ttl),
            })
        })
        .collect()
}

/// More part URLs for a multipart browser upload.
pub fn parts(state: &State, user: &User, id: &str, numbers: &[u32]) -> AppResult<Vec<PartUrl>> {
    if numbers.len() > PART_BATCH as usize {
        return Err(AppError::bad_request(
            "too_many",
            format!("at most {PART_BATCH} parts per request"),
        ));
    }
    let map = state.direct.lock();
    let s = map
        .get(id)
        .filter(|s| s.user_id == user.id && s.expires_at > now())
        .ok_or_else(not_found)?;
    if s.multipart.is_none() || numbers.iter().any(|&n| s.part_len(n).is_none()) {
        return Err(AppError::bad_request("bad_part", "no such part"));
    }
    Ok(part_urls(state, s, numbers))
}

/// Abort the multipart upload / delete the object, then drop the intent entry. If the
/// bucket is unreachable the entry stays, and startup recovery retries.
async fn discard(state: &State, s: Session) {
    let (bucket, key) = (state.bucket.clone(), s.name.clone());
    let upload = s.multipart.as_ref().map(|(u, _, _)| u.clone());
    let res = web::block(move || {
        if let Some(u) = upload {
            bucket.abort_multipart(&key, &u)?;
        }
        bucket.delete(&key)
    })
    .await;
    match res {
        Ok(Ok(())) => {
            if let Err(e) = state.db.pending_remove(s.op).await {
                log::warn!("could not clear pending entry for {}: {e}", s.name);
            }
        }
        Ok(Err(e)) => log::warn!("could not clean up direct upload {}: {e}", s.name),
        Err(e) => log::warn!("could not clean up direct upload {}: {e}", s.name),
    }
}

/// Finish a browser upload. `etags` are required (and only allowed) for multipart.
pub async fn complete(
    state: &State,
    user: &User,
    id: &str,
    etags: Option<Vec<(u32, String)>>,
) -> AppResult<Stored> {
    let s = state.direct.take(id, user.id).ok_or_else(not_found)?;
    if s.expires_at <= now() {
        discard(state, s).await;
        return Err(not_found());
    }
    if let Some((upload_id, _, count)) = s.multipart.clone() {
        let mut etags = etags.unwrap_or_default();
        etags.sort_by_key(|(n, _)| *n);
        let complete_set = etags.len() == count as usize
            && etags
                .iter()
                .zip(1..=count)
                .all(|((n, e), want)| *n == want && !e.trim().is_empty() && e.len() <= 200);
        if !complete_set {
            // Keep the session: the browser may still send the missing parts.
            state.direct.lock().insert(id.to_string(), s);
            return Err(AppError::bad_request(
                "upload_incomplete",
                "every part must be uploaded and listed with its ETag",
            ));
        }
        let (bucket, key) = (state.bucket.clone(), s.name.clone());
        let done = web::block(move || bucket.complete_multipart(&key, &upload_id, &etags)).await?;
        if let Err(e) = done {
            log::warn!("completing direct upload {} failed: {e}", s.name);
            discard(state, s).await;
            return Err(AppError::bad_request(
                "upload_incomplete",
                "the storage rejected the uploaded parts; please retry",
            ));
        }
    }

    let (bucket, key) = (state.bucket.clone(), s.name.clone());
    let head = web::block(move || bucket.head(&key)).await??;
    let ok = head.as_ref().is_some_and(|h| {
        h.size == s.size
            && h.content_type
                .as_deref()
                .is_some_and(|t| content_type::essence(t) == content_type::essence(&s.content_type))
    });
    if !ok {
        log::warn!(
            "direct upload {} did not match what was signed ({:?}); discarding",
            s.name,
            head.map(|h| (h.size, h.content_type))
        );
        discard(state, s).await;
        return Err(AppError::bad_request(
            "upload_mismatch",
            "the uploaded file is missing or does not match the announced size/type",
        ));
    }

    let stored = uploads::finish(
        state,
        user,
        Finish {
            name: s.name.clone(),
            op: s.op,
            size: s.size,
            content_type: s.content_type.clone(),
            original: s.original.clone(),
            sha256: None,
            source: "upload",
            thumb_source: ThumbSource::Bucket(s.name.clone()),
        },
    )
    .await;
    drop(s); // releases the quota reservation: the row now counts the bytes
    stored
}

/// Cancel a browser upload.
pub async fn abort(state: &State, user: &User, id: &str) -> AppResult<()> {
    let s = state.direct.take(id, user.id).ok_or_else(not_found)?;
    discard(state, s).await;
    Ok(())
}

/// Headers the browser sends with a single presigned PUT (beyond the automatic ones).
pub const BROWSER_HEADERS: &[&str] = &["content-type", "cache-control", "content-disposition"];

/// Ask the bucket (CORS preflight) whether the dashboard's origin may upload, and
/// remember the answer for `/api/me` and the Storage page.
pub async fn check_cors(state: &State) -> Option<String> {
    let bucket = state.bucket.clone();
    let origin = state.cfg.base_url.origin.clone();
    let problem = web::block(move || bucket.cors_problem(&origin, BROWSER_HEADERS))
        .await
        .unwrap_or_else(|e| Some(format!("CORS check failed: {e}")));
    *state
        .direct
        .cors
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        problem.clone().map_or(CorsStatus::Ok, CorsStatus::Problem);
    problem
}

/// Last CORS self-check result.
pub fn cors_status(state: &State) -> CorsStatus {
    state
        .direct
        .cors
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Clean up uploads whose URLs expired without completion.
pub async fn sweep(state: &State) -> usize {
    let t = now();
    let expired: Vec<Session> = {
        let mut m = state.direct.lock();
        let ids: Vec<String> = m
            .iter()
            .filter(|(_, s)| s.expires_at <= t)
            .map(|(k, _)| k.clone())
            .collect();
        ids.into_iter().filter_map(|k| m.remove(&k)).collect()
    };
    let n = expired.len();
    for s in expired {
        log::info!("direct upload of {} expired; cleaning up", s.name);
        discard(state, s).await;
    }
    n
}

/// Run [`sweep`] every few minutes.
pub fn spawn_sweeper(state: State) {
    actix_web::rt::spawn(async move {
        let mut iv = actix_web::rt::time::interval(Duration::from_secs(300));
        loop {
            iv.tick().await;
            sweep(&state).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::services::quota::QuotaTracker;

    #[test]
    fn part_lengths_cover_the_file() {
        let q = Arc::new(QuotaTracker::default());
        let s = Session {
            user_id: 1,
            name: "a".into(),
            op: 1,
            size: 12,
            content_type: "x/y".into(),
            original: "a".into(),
            multipart: Some(("u".into(), 5, 3)),
            expires_at: 0,
            _reservation: q.try_reserve(1, 0, 0, 12).unwrap(),
        };
        assert_eq!(
            (1..=3).map(|n| s.part_len(n).unwrap()).collect::<Vec<_>>(),
            vec![5, 5, 2]
        );
        assert!(s.part_len(0).is_none() && s.part_len(4).is_none());
    }
}
