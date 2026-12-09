// SPDX-License-Identifier: MIT
//! chibisafe v6 upload compatibility: `POST /api/upload` with `x-api-key` and a
//! multipart file, answering in v6's shape, so existing `ShareX` configs keep working.
//! v6's chunked uploads and its "network storage" JSON/process flow were only used by
//! the old v6 website and get a clear error.

use actix_multipart::Multipart;
use actix_web::{HttpRequest, HttpResponse, web};

use super::files::spool;
use crate::error::{AppError, AppResult};
use crate::http::extract::Auth;
use crate::services::{State, uploads};
use crate::util::sha256_hex;

fn unsupported() -> AppError {
    AppError::bad_request(
        "unsupported_v6_mode",
        "this chibisafe upload mode is not supported; use the OGARI dashboard or a ShareX config",
    )
}

/// A stable UUID-shaped id derived from the name (v6 clients expect a `uuid`).
pub fn uuid_for(name: &str) -> String {
    let h = sha256_hex(name.as_bytes());
    format!(
        "{}-{}-4{}-a{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

pub async fn upload(
    req: HttpRequest,
    a: Auth,
    s: web::Data<State>,
    payload: Multipart,
) -> AppResult<HttpResponse> {
    let h = req.headers();
    if h.contains_key("chibi-chunk-number")
        || h.contains_key("chibi-chunks-total")
        || h.contains_key("chibi-uuid")
    {
        return Err(unsupported());
    }
    let (sp, res) = spool(&s, &req, payload, &a.user).await?;
    let stored = uploads::store(&s, &a.user, sp, res).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "name": stored.name,
        "uuid": uuid_for(&stored.name),
        "url": stored.url,
        "identifier": stored.name,
        "publicUrl": stored.url,
        "thumb": stored.thumbnail_url,
        "deletionUrl": stored.deletion_url,
        "original": stored.original,
        "type": stored.content_type,
        "size": stored.size,
    })))
}

/// JSON (network-storage) requests to `/api/upload` never reach `upload` because the
/// multipart extractor rejects them; this handles `/api/upload/process`.
pub async fn process() -> AppResult<HttpResponse> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shape() {
        let u = uuid_for("aB3x.jpg");
        assert_eq!(u.len(), 36);
        assert_eq!(u.matches('-').count(), 4);
        assert_eq!(u, uuid_for("aB3x.jpg"));
    }
}
