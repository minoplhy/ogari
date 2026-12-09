// SPDX-License-Identifier: MIT
//! Liveness probe (does not touch storage).

use actix_web::{HttpResponse, web};

use crate::error::AppResult;
use crate::services::State;

pub async fn health(s: web::Data<State>) -> AppResult<HttpResponse> {
    s.db.user_count().await?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(
            serde_json::json!({ "status": "ok", "version": crate::VERSION, "db": s.db.backend() }),
        ))
}
