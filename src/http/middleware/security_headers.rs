// SPDX-License-Identifier: MIT
//! Security headers for each listener.
//!
//! `Content-Security-Policy` is opt-in (`OGARI_CSP`): proxies and CDNs often add their
//! own, and browsers enforce every CSP header at once. The remaining headers never
//! block a feature and are always sent.

use actix_web::middleware::DefaultHeaders;

use crate::config::{Config, CspMode};

/// The built-in panel policy: no inline script/style, images and media from the public
/// URL, and `connect-src` for direct uploads to `bucket_origin` (plus configured extras).
pub fn builtin_panel_csp(cfg: &Config, bucket_origin: Option<&str>) -> String {
    let cdn = format!("{}/", cfg.public_url);
    let mut connect = vec!["'self'".to_string()];
    connect.extend(bucket_origin.map(str::to_string));
    connect.extend(cfg.csp_connect_extra.iter().cloned());
    format!(
        "default-src 'self'; img-src 'self' data: blob: {cdn}; media-src 'self' blob: {cdn}; \
         script-src 'self'; style-src 'self'; connect-src {}; object-src 'none'; \
         base-uri 'self'; frame-ancestors 'none'; form-action 'self'",
        connect.join(" ")
    )
}

/// Panel headers. `bucket_origin` is the origin browsers upload to in direct mode.
pub fn panel(cfg: &Config, bucket_origin: Option<&str>) -> DefaultHeaders {
    let mut h = DefaultHeaders::new()
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("X-Frame-Options", "DENY"))
        .add(("Referrer-Policy", "same-origin"))
        .add(("Cross-Origin-Opener-Policy", "same-origin"))
        .add((
            "Permissions-Policy",
            "camera=(), microphone=(), geolocation=(), interest-cohort=()",
        ));
    match &cfg.csp {
        CspMode::Off => {}
        CspMode::Builtin => {
            h = h.add((
                "Content-Security-Policy",
                builtin_panel_csp(cfg, bucket_origin),
            ));
        }
        CspMode::Custom(policy) => h = h.add(("Content-Security-Policy", policy.clone())),
    }
    h
}

/// Shortener: minimal and privacy-preserving (no referrer leaks to destinations).
pub fn short(cfg: &Config) -> DefaultHeaders {
    let h = DefaultHeaders::new()
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("Referrer-Policy", "no-referrer"));
    if cfg.csp == CspMode::Off {
        h
    } else {
        h.add((
            "Content-Security-Policy",
            "default-src 'none'; style-src 'self'; frame-ancestors 'none'",
        ))
    }
}
