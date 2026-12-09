// SPDX-License-Identifier: MIT
//! HTTP transport: two separate apps on two ports by default.
//!
//! * **panel** (`OGARI_LISTEN`): dashboard, JSON API, v6-compatible upload, delete pages,
//!   legacy `/<name>` redirects and OIDC callbacks — mounted under `BASE_URL`'s path.
//! * **short** (`OGARI_SHORT_LISTEN`): only `/{slug}` redirects, a landing page and a 404
//!   page — mounted under `SHORT_URL`'s path. It has no session, auth or upload code.
//!
//! With `OGARI_SHORT_LISTEN=off` the short routes are mounted on the panel port instead
//! (guarded by Host when the hosts differ).

pub mod assets;
pub mod extract;
pub mod handlers;
pub mod middleware;

use std::net::SocketAddr;

use actix_web::dev::Server;
use actix_web::{App, HttpServer, guard, web};

use crate::error::AppError;
use crate::services::State;

/// Bound (not yet running) servers and their actual addresses.
pub struct Bound {
    pub panel: Server,
    pub panel_addr: SocketAddr,
    pub short: Option<Server>,
    pub short_addr: Option<SocketAddr>,
}

fn json_error(err: impl std::fmt::Display) -> actix_web::Error {
    AppError::bad_request("bad_request", format!("invalid request: {err}")).into()
}

/// Request-body and parameter parsing limits/errors shared by the panel.
fn configure_extractors(c: &mut web::ServiceConfig) {
    c.app_data(
        web::JsonConfig::default()
            .limit(64 * 1024)
            .error_handler(|e, _| json_error(e)),
    )
    .app_data(web::QueryConfig::default().error_handler(|e, _| json_error(e)))
    .app_data(web::PathConfig::default().error_handler(|e, _| json_error(e)));
}

/// Register the panel's routes under its mount path.
pub fn configure_panel(c: &mut web::ServiceConfig, state: &State) {
    let base = state.cfg.base_url.path.clone();
    if !base.is_empty() {
        let target = format!("{base}/");
        c.route(
            &base,
            web::get().to(move || {
                let t = target.clone();
                async move {
                    actix_web::HttpResponse::PermanentRedirect()
                        .insert_header(("Location", t))
                        .finish()
                }
            }),
        );
    }
    c.service(
        web::scope(&base)
            .configure(handlers::pages::configure)
            .service(web::scope("/api").configure(handlers::api_routes))
            .configure(handlers::auth::configure_browser)
            .configure(handlers::delete::configure)
            .configure(handlers::thumbs::configure)
            .default_service(web::to(handlers::legacy::fallback)),
    );
}

/// Register the shortener's routes under its mount path.
pub fn configure_short(c: &mut web::ServiceConfig, state: &State, host_guard: Option<String>) {
    let path = state.cfg.short_url.path.clone();
    let mut scope = web::scope(&path);
    if let Some(h) = host_guard {
        scope = scope.guard(guard::Host(h_only(&h)));
    }
    c.service(scope.configure(handlers::short::configure));
}

fn h_only(host: &str) -> String {
    host.split(':').next().unwrap_or(host).to_string()
}

/// Bind both listeners (or one, in merged mode) without starting them.
pub fn bind(state: &State) -> std::io::Result<Bound> {
    let cfg = state.cfg.clone();
    let merged = cfg.short_listen.is_none();
    let short_guard =
        (merged && cfg.short_url.host != cfg.base_url.host).then(|| cfg.short_url.host.clone());

    let bucket_origin = (cfg.upload_mode == crate::config::UploadMode::Direct)
        .then(|| state.bucket.browser_origin());
    let st = state.clone();
    let panel = HttpServer::new(move || {
        let st = st.clone();
        let guard = short_guard.clone();
        App::new()
            .app_data(web::Data::new(st.clone()))
            .wrap(middleware::security_headers::panel(
                &st.cfg,
                bucket_origin.as_deref(),
            ))
            .configure(configure_extractors)
            .configure(|c| {
                // Short routes first in merged mode, so `/cd/{slug}` wins over the panel.
                if st.cfg.short_listen.is_none() {
                    configure_short(c, &st, guard);
                }
                configure_panel(c, &st);
            })
    })
    .workers(cfg.workers)
    .bind(&cfg.listen)?;
    let panel_addr = panel
        .addrs()
        .first()
        .copied()
        .ok_or_else(|| std::io::Error::other("no panel address"))?;
    let panel = panel.run();

    let (short, short_addr) = match &cfg.short_listen {
        None => (None, None),
        Some(listen) => {
            let st = state.clone();
            let srv = HttpServer::new(move || {
                let st = st.clone();
                App::new()
                    .app_data(web::Data::new(st.clone()))
                    .wrap(middleware::security_headers::short(&st.cfg))
                    .configure(|c| configure_short(c, &st, None))
                    .default_service(web::to(handlers::short::not_found))
            })
            .workers(cfg.workers.min(2))
            .bind(listen)?;
            let addr = srv.addrs().first().copied();
            (Some(srv.run()), addr)
        }
    };
    Ok(Bound {
        panel,
        panel_addr,
        short,
        short_addr,
    })
}

/// Run until shutdown.
pub async fn run(bound: Bound) -> std::io::Result<()> {
    match bound.short {
        Some(short) => futures_util::future::try_join(bound.panel, short)
            .await
            .map(drop),
        None => bound.panel.await,
    }
}
