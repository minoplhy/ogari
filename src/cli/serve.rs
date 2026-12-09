// SPDX-License-Identifier: MIT
//! `ogari serve`: start both listeners plus background tasks.

use std::time::Duration;

use super::{load_config, lock_data_dir, open_db};
use crate::services::{State, auth, direct, reconcile, thumbs, uploads};

pub async fn run() -> Result<(), String> {
    let cfg = load_config()?;
    let _lock = lock_data_dir(&cfg)?;
    std::fs::create_dir_all(cfg.tmp_dir()).map_err(|e| format!("create tmp dir: {e}"))?;
    uploads::sweep_tmp(&cfg.tmp_dir());
    let db = open_db(&cfg).await?;
    let state = start(cfg, db).await?;
    let bound = crate::http::bind(&state).map_err(|e| format!("bind: {e}"))?;
    log::info!(
        "OGARI {} panel on {} → {}",
        crate::VERSION,
        bound.panel_addr,
        state.cfg.base_url.full
    );
    match bound.short_addr {
        Some(a) => log::info!("shortener on {a} → {}", state.cfg.short_url.full),
        None => log::info!(
            "shortener mounted on the panel port → {}",
            state.cfg.short_url.full
        ),
    }
    crate::http::run(bound).await.map_err(|e| e.to_string())
}

/// Build state, start workers and timers, create the first admin, recover pending
/// storage operations. Shared with integration tests.
pub async fn start(cfg: crate::config::Config, db: crate::db::Db) -> Result<State, String> {
    let (queue, rx) = if cfg.thumbnails {
        let (q, rx) = thumbs::ThumbQueue::channel(64);
        (q, Some(rx))
    } else {
        (thumbs::ThumbQueue::disabled(), None)
    };
    let state = State::new(cfg, db, queue)?;
    if let Some(rx) = rx {
        thumbs::spawn_worker(state.clone(), rx);
    }
    if let Some(pw) = auth::ensure_initial_admin(&state.db, &state.cfg)
        .await
        .map_err(|e| e.to_string())?
    {
        log::warn!(
            "created first user `admin` with temporary password: {pw}  (you must change it at first login)"
        );
    }
    uploads::recover_pending(&state)
        .await
        .map_err(|e| e.to_string())?;
    direct::spawn_sweeper(state.clone());
    if state.cfg.upload_mode == crate::config::UploadMode::Direct {
        let st = state.clone();
        actix_web::rt::spawn(async move {
            if let Some(problem) = direct::check_cors(&st).await {
                log::warn!(
                    "direct uploads: {problem}. Dashboard uploads will fall back to the server \
                     until the bucket's CORS rule is fixed (see docs/deploy.md), or set \
                     OGARI_UPLOAD_MODE=proxy."
                );
            }
        });
    }

    let st = state.clone();
    actix_web::rt::spawn(async move { st.oidc.warm().await });

    let st = state.clone();
    actix_web::rt::spawn(async move {
        let mut iv = actix_web::rt::time::interval(Duration::from_secs(3600));
        loop {
            iv.tick().await;
            if let Err(e) = st.db.sessions_purge(crate::util::now()).await {
                log::warn!("session purge failed: {e}");
            }
        }
    });

    if state.cfg.reconcile_interval_hours > 0 {
        let st = state.clone();
        let period = Duration::from_secs(st.cfg.reconcile_interval_hours * 3600);
        actix_web::rt::spawn(async move {
            let mut iv = actix_web::rt::time::interval(period);
            iv.tick().await; // first tick is immediate; wait one period
            loop {
                iv.tick().await;
                match reconcile::run(
                    &st.db,
                    st.bucket.clone(),
                    &st.cfg.thumb_dir(),
                    &reconcile::Options::for_config(&st.cfg),
                )
                .await
                {
                    Ok(r) if r.is_clean() => {
                        log::info!("storage check: clean ({} objects)", r.bucket_objects);
                    }
                    Ok(r) => log::warn!(
                        "storage check: {} missing, {} orphans, {} size mismatches — see the admin Storage page",
                        r.missing.len(),
                        r.orphans.len(),
                        r.size_mismatches.len()
                    ),
                    Err(e) => log::warn!("storage check failed: {e}"),
                }
            }
        });
    }
    Ok(state)
}
