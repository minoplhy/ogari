// SPDX-License-Identifier: MIT
//! Short-link management API (the redirects themselves live in `short`).

use actix_web::{HttpResponse, web};
use serde::Deserialize;

use super::{ListQuery, PageOut};
use crate::error::AppResult;
use crate::http::extract::Auth;
use crate::services::{State, links};

#[derive(Deserialize)]
pub struct CreateBody {
    url: String,
    slug: Option<String>,
}

pub async fn create(
    a: Auth,
    s: web::Data<State>,
    body: web::Json<CreateBody>,
) -> AppResult<HttpResponse> {
    let l = links::create(&s, &a.user, &body.url, body.slug.as_deref()).await?;
    Ok(HttpResponse::Created().json(l))
}

pub async fn list(
    a: Auth,
    s: web::Data<State>,
    q: web::Query<ListQuery>,
) -> AppResult<HttpResponse> {
    let p = links::list(
        &s,
        &a.user,
        q.all(),
        q.q.clone(),
        q.page.unwrap_or(1),
        q.per_page.unwrap_or(50),
    )
    .await?;
    Ok(HttpResponse::Ok().json(PageOut::new(p, &q)))
}

#[derive(Deserialize)]
pub struct UpdateBody {
    url: String,
}

pub async fn update(
    a: Auth,
    s: web::Data<State>,
    slug: web::Path<String>,
    body: web::Json<UpdateBody>,
) -> AppResult<HttpResponse> {
    Ok(HttpResponse::Ok().json(links::update(&s, &a.user, &slug, &body.url).await?))
}

pub async fn delete(
    a: Auth,
    s: web::Data<State>,
    slug: web::Path<String>,
) -> AppResult<HttpResponse> {
    links::delete(&s, &a.user, &slug).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "ok": true })))
}
