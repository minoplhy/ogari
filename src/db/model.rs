// SPDX-License-Identifier: MIT
//! Backend-neutral rows and errors. Services only ever see these types.

use std::fmt;

use serde::Serialize;

pub use crate::domain::thumb::ThumbStore;

/// Database error, identical across backends.
#[derive(Debug)]
pub enum DbError {
    NotFound,
    /// A unique constraint was violated (name/slug/username taken).
    Conflict,
    Other(String),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::Conflict => f.write_str("conflict"),
            Self::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DbError {}

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    #[serde(skip)]
    pub password_hash: Option<String>,
    pub must_change_password: bool,
    pub is_admin: bool,
    pub enabled: bool,
    pub quota_bytes: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewUser {
    pub username: String,
    pub password_hash: Option<String>,
    pub must_change_password: bool,
    pub is_admin: bool,
    pub enabled: bool,
    pub quota_bytes: Option<i64>,
    pub v6_uuid: Option<String>,
}

/// A user plus usage counters, for the admin user list.
#[derive(Debug, Clone, Serialize)]
pub struct UserStats {
    #[serde(flatten)]
    pub user: User,
    pub has_password: bool,
    pub used_bytes: i64,
    pub file_count: i64,
    pub link_count: i64,
    pub identity_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiKey {
    pub id: i64,
    pub user_id: i64,
    pub label: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub user: User,
    pub csrf_token: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Identity {
    pub id: i64,
    pub user_id: i64,
    pub provider: String,
    pub issuer: String,
    pub subject: String,
    pub display_name: String,
    pub created_at: i64,
    pub last_login_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NewIdentity {
    pub user_id: i64,
    pub provider: String,
    pub issuer: String,
    pub subject: String,
    pub display_name: String,
}

#[derive(Debug, Clone)]
pub struct OidcState {
    pub provider: String,
    /// `login` or `link`.
    pub mode: String,
    pub user_id: Option<i64>,
    pub pkce_verifier: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRec {
    pub id: i64,
    pub name: String,
    pub object_key: String,
    pub user_id: i64,
    pub username: String,
    pub original: String,
    pub content_type: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub thumb_key: Option<String>,
    /// Set whenever `thumb_key` is.
    pub thumb_store: Option<ThumbStore>,
    pub quarantined: bool,
    pub source: String,
    pub status: String,
    pub created_at: i64,
    pub last_verified_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NewFile {
    pub name: String,
    pub object_key: String,
    pub user_id: i64,
    pub original: String,
    pub content_type: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub delete_token_hash: Option<String>,
    pub thumb_key: Option<String>,
    pub quarantined: bool,
    pub source: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct FileQuery {
    /// `None` = all users (admin view).
    pub user_id: Option<i64>,
    pub q: Option<String>,
    pub include_quarantined: bool,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub id: i64,
    pub slug: String,
    pub url: String,
    pub user_id: i64,
    pub username: String,
    pub hits: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct NewLink {
    pub slug: String,
    pub url: String,
    pub user_id: i64,
    pub hits: i64,
    pub created_at: i64,
    pub source: String,
}

#[derive(Debug, Clone, Default)]
pub struct LinkQuery {
    pub user_id: Option<i64>,
    pub q: Option<String>,
    pub page: i64,
    pub per_page: i64,
}

/// One page of results plus the total match count.
#[derive(Debug, Clone, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
}

#[derive(Debug, Clone)]
pub struct PendingOp {
    pub id: i64,
    /// `upload`, `direct` (browser upload; `extra_key` = multipart upload id) or `delete`.
    pub kind: String,
    pub object_key: String,
    pub extra_key: Option<String>,
    pub created_at: i64,
}

/// Minimal per-file view used by bucket reconciliation.
#[derive(Debug, Clone)]
pub struct ObjectRow {
    pub name: String,
    pub object_key: String,
    pub size: i64,
    pub thumb_key: Option<String>,
    pub thumb_store: Option<ThumbStore>,
    pub quarantined: bool,
    pub status: String,
}

/// Escape a search term for `LIKE … ESCAPE '\'` (portable across backends).
pub fn like_pattern(q: &str) -> String {
    let mut out = String::from("%");
    for c in q.to_lowercase().chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Clamp pagination input: page ≥ 1, 1 ≤ `per_page` ≤ 200.
pub fn page_bounds(page: i64, per_page: i64) -> (i64, i64) {
    let per = if per_page <= 0 { 50 } else { per_page.min(200) };
    let page = page.max(1);
    (per, (page - 1).saturating_mul(per))
}
