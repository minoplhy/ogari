// SPDX-License-Identifier: MIT
//! The single application error type. It maps to an HTTP status and a JSON body of the
//! form `{"error":{"code":"…","message":"…"}}`. Internal details are logged, never sent.

use std::fmt;

use actix_web::{HttpResponse, ResponseError, http::StatusCode};

use crate::db::DbError;
use crate::storage::s3::S3Error;

/// Result alias used across services and handlers.
pub type AppResult<T> = Result<T, AppError>;

/// An error with an HTTP status, a stable `snake_case` code and a user-safe message.
#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl AppError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }
    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }
    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }
    pub fn too_large(message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message)
    }
    pub fn rate_limited() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many attempts, try later",
        )
    }
    /// Log the real cause and return a generic 500.
    pub fn internal(context: impl fmt::Display) -> Self {
        log::error!("{context}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal server error",
        )
    }
    /// Storage backend failure: logged, reported as 502 so clients can retry.
    pub fn storage(context: impl fmt::Display) -> Self {
        log::error!("storage: {context}");
        Self::new(
            StatusCode::BAD_GATEWAY,
            "storage_error",
            "storage backend error, try again",
        )
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

impl ResponseError for AppError {
    fn status_code(&self) -> StatusCode {
        self.status
    }
    fn error_response(&self) -> HttpResponse {
        HttpResponse::build(self.status)
            .insert_header(("Cache-Control", "no-store"))
            .json(serde_json::json!({ "error": { "code": self.code, "message": self.message } }))
    }
}

impl From<DbError> for AppError {
    fn from(e: DbError) -> Self {
        match e {
            DbError::NotFound => Self::not_found("not found"),
            DbError::Conflict => Self::conflict("conflict", "already exists"),
            DbError::Other(msg) => Self::internal(format!("database: {msg}")),
        }
    }
}

impl From<S3Error> for AppError {
    fn from(e: S3Error) -> Self {
        Self::storage(e)
    }
}

impl From<actix_web::error::BlockingError> for AppError {
    fn from(e: actix_web::error::BlockingError) -> Self {
        Self::internal(format!("blocking task: {e}"))
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::internal(format!("io: {e}"))
    }
}
