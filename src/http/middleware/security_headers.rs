// SPDX-License-Identifier: MIT
//! Security headers for each listener.

use actix_web::middleware::DefaultHeaders;

use crate::config::Config;

/// Panel: strict CSP (no inline script/style), images/media from the public URL only.
/// `bucket_origin` is added to `connect-src` when the browser uploads to the bucket
/// directly.
pub fn panel(cfg: &Config, bucket_origin: Option<&str>) -> DefaultHeaders {
    let cdn = format!("{}/", cfg.public_url);
    let connect = bucket_origin.map_or_else(|| "'self'".to_string(), |o| format!("'self' {o}"));
    let csp = format!(
        "default-src 'self'; img-src 'self' data: blob: {cdn}; media-src 'self' blob: {cdn}; \
         script-src 'self'; style-src 'self'; connect-src {connect}; object-src 'none'; \
         base-uri 'self'; frame-ancestors 'none'; form-action 'self'"
    );
    DefaultHeaders::new()
        .add(("Content-Security-Policy", csp))
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("X-Frame-Options", "DENY"))
        .add(("Referrer-Policy", "same-origin"))
        .add(("Cross-Origin-Opener-Policy", "same-origin"))
        .add((
            "Permissions-Policy",
            "camera=(), microphone=(), geolocation=(), interest-cohort=()",
        ))
}

/// Shortener: minimal, privacy-preserving (no referrer leaks to destinations).
pub fn short() -> DefaultHeaders {
    DefaultHeaders::new()
        .add((
            "Content-Security-Policy",
            "default-src 'none'; style-src 'self'; frame-ancestors 'none'",
        ))
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("Referrer-Policy", "no-referrer"))
}
