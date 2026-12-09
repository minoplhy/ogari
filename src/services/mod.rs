// SPDX-License-Identifier: MIT
//! Use cases. Services orchestrate the database and storage and hold all policy that
//! is not pure (`domain`) or transport-specific (`http`).

pub mod auth;
pub mod files;
pub mod limiter;
pub mod links;
pub mod oidc;
pub mod quota;
pub mod reconcile;
pub mod thumbs;
pub mod uploads;

use std::sync::Arc;

use crate::config::Config;
use crate::db::Db;
use crate::storage::cdn::Cdn;
use crate::storage::s3::Bucket;

/// Everything a request handler or background task needs. Cheap to clone.
#[derive(Clone)]
pub struct State {
    pub cfg: Arc<Config>,
    pub db: Db,
    pub bucket: Arc<Bucket>,
    pub cdn: Option<Arc<Cdn>>,
    pub quota: Arc<quota::QuotaTracker>,
    pub limiter: Arc<limiter::RateLimiter>,
    pub thumbs: thumbs::ThumbQueue,
    pub oidc: Arc<oidc::OidcRegistry>,
}

impl State {
    /// Build the state; the thumbnail worker is started separately with
    /// [`thumbs::spawn_worker`] once an async runtime is running.
    pub fn new(cfg: Config, db: Db, thumbs: thumbs::ThumbQueue) -> Result<Self, String> {
        let bucket = Arc::new(Bucket::new(cfg.require_s3()?.clone())?);
        let cdn = cfg
            .cloudflare
            .clone()
            .map(|(zone, token)| Arc::new(Cdn::new(zone, token)));
        let oidc = Arc::new(oidc::OidcRegistry::new(cfg.oidc.clone()));
        Ok(Self {
            cfg: Arc::new(cfg),
            db,
            bucket,
            cdn,
            quota: Arc::new(quota::QuotaTracker::default()),
            limiter: Arc::new(limiter::RateLimiter::new(10, 15 * 60)),
            thumbs,
            oidc,
        })
    }

    /// Purge URLs from the CDN in the background (no-op without Cloudflare config).
    pub fn purge_later(&self, urls: Vec<String>) {
        if let Some(cdn) = self.cdn.clone() {
            std::thread::spawn(move || cdn.purge(&urls));
        }
    }
}

/// `Cache-Control` for uploaded objects: names are never reused, so cache forever.
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
