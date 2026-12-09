// SPDX-License-Identifier: MIT
//! Route handlers, one module per area.

pub mod account;
pub mod admin;
pub mod auth;
pub mod compat_v6;
pub mod delete;
pub mod files;
pub mod health;
pub mod legacy;
pub mod links;
pub mod pages;
pub mod short;
pub mod thumbs;

use actix_web::web;
use serde::{Deserialize, Serialize};

/// All JSON API routes (mounted at `<base>/api`).
pub fn api_routes(c: &mut web::ServiceConfig) {
    c.route("/health", web::get().to(health::health))
        // auth
        .route("/auth/login", web::post().to(auth::login))
        .route("/auth/logout", web::post().to(auth::logout))
        .route("/auth/providers", web::get().to(auth::providers))
        .route(
            "/auth/oidc/{provider}/link",
            web::post().to(auth::oidc_link),
        )
        // account
        .route("/me", web::get().to(account::me))
        .route("/me/password", web::post().to(account::change_password))
        .route("/me/keys", web::get().to(account::list_keys))
        .route("/me/keys", web::post().to(account::create_key))
        .route("/me/keys/{id}", web::delete().to(account::delete_key))
        .route("/me/sharex", web::post().to(account::sharex))
        .route("/me/identities", web::get().to(account::identities))
        .route("/me/identities/{id}", web::delete().to(account::unlink))
        // files
        .route("/files", web::post().to(files::upload))
        .route("/files", web::get().to(files::list))
        .route("/files/delete", web::post().to(files::bulk_delete))
        // direct (browser → bucket) uploads; before the catch-all delete route
        .route("/files/direct", web::post().to(files::direct_init))
        .route(
            "/files/direct/{id}/parts",
            web::post().to(files::direct_parts),
        )
        .route(
            "/files/direct/{id}/complete",
            web::post().to(files::direct_complete),
        )
        .route("/files/direct/{id}", web::delete().to(files::direct_abort))
        .route(
            "/files/{name}/quarantine",
            web::post().to(files::quarantine),
        )
        .route(
            "/files/{name}/unquarantine",
            web::post().to(files::unquarantine),
        )
        .route(
            "/files/{name}/thumbnail",
            web::post().to(files::regenerate_thumbnail),
        )
        .route("/files/{name:.*}", web::patch().to(files::edit))
        .route("/files/{name:.*}", web::delete().to(files::delete))
        // chibisafe v6 compatibility
        .route("/upload", web::post().to(compat_v6::upload))
        .route("/upload/process", web::post().to(compat_v6::process))
        // links
        .route("/links", web::post().to(links::create))
        .route("/links", web::get().to(links::list))
        .route("/links/{slug}", web::patch().to(links::update))
        .route("/links/{slug}", web::delete().to(links::delete))
        // admin
        .route("/admin/users", web::get().to(admin::users))
        .route("/admin/users", web::post().to(admin::create_user))
        .route("/admin/users/{id}", web::patch().to(admin::update_user))
        .route(
            "/admin/users/{id}/reset",
            web::post().to(admin::reset_password),
        )
        .route(
            "/admin/users/{id}/identities",
            web::get().to(admin::identities),
        )
        .route(
            "/admin/users/{id}/identities/{iid}",
            web::delete().to(admin::unlink),
        )
        .route("/admin/storage", web::get().to(admin::storage))
        .route("/admin/storage/check", web::post().to(admin::storage_check))
        .default_service(web::to(not_found_json));
}

async fn not_found_json() -> crate::error::AppResult<actix_web::HttpResponse> {
    Err(crate::error::AppError::not_found("no such API endpoint"))
}

/// Common list query: `?page=&per_page=&q=&all=`.
#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub q: Option<String>,
    pub all: Option<String>,
}

impl ListQuery {
    pub fn all(&self) -> bool {
        matches!(self.all.as_deref(), Some("1" | "true" | "yes"))
    }
}

/// List response: `{items, page, per_page, total}`.
#[derive(Debug, Serialize)]
pub struct PageOut<T: Serialize> {
    pub items: Vec<T>,
    pub page: i64,
    pub per_page: i64,
    pub total: i64,
}

impl<T: Serialize> PageOut<T> {
    pub fn new(p: crate::db::Page<T>, q: &ListQuery) -> Self {
        let (per_page, _) = crate::db::page_bounds(q.page.unwrap_or(1), q.per_page.unwrap_or(50));
        Self {
            items: p.items,
            page: q.page.unwrap_or(1).max(1),
            per_page,
            total: p.total,
        }
    }
}
