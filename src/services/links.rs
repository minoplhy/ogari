// SPDX-License-Identifier: MIT
//! Short links: create, edit, delete, list and resolve.

use serde::Serialize;

use super::State;
use crate::db::{DbError, Link, LinkQuery, NewLink, Page, User};
use crate::domain::{slug, url_policy};
use crate::error::{AppError, AppResult};
use crate::storage::s3::sigv4::uri_encode;
use crate::util::now;

#[derive(Debug, Clone, Serialize)]
pub struct LinkView {
    pub slug: String,
    pub url: String,
    #[serde(rename = "shortUrl")]
    pub short_url: String,
    pub hits: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub user_id: i64,
    pub username: String,
    pub source: String,
}

/// Public short URL for a slug (slug percent-encoded as one path segment).
pub fn short_url(state: &State, slug: &str) -> String {
    state.cfg.short_url.join(&uri_encode(slug, true))
}

pub fn view(state: &State, l: Link) -> LinkView {
    LinkView {
        short_url: short_url(state, &l.slug),
        slug: l.slug,
        url: l.url,
        hits: l.hits,
        created_at: l.created_at,
        updated_at: l.updated_at,
        user_id: l.user_id,
        username: l.username,
        source: l.source,
    }
}

fn bad(msg: &'static str) -> AppError {
    AppError::bad_request("invalid", msg)
}

/// Create a link; generates a slug when none is given.
pub async fn create(
    state: &State,
    user: &User,
    url: &str,
    custom: Option<&str>,
) -> AppResult<LinkView> {
    let url = url_policy::validate_target(url).map_err(bad)?;
    let custom = custom.map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = custom {
        slug::validate_custom(s).map_err(bad)?;
        let res = state
            .db
            .link_insert(NewLink {
                slug: s.into(),
                url,
                user_id: user.id,
                hits: 0,
                created_at: now(),
                source: "new".into(),
            })
            .await;
        return match res {
            Ok(_) => get(state, s).await,
            Err(DbError::Conflict) => Err(AppError::conflict(
                "slug_taken",
                "this slug is already in use",
            )),
            Err(e) => Err(e.into()),
        };
    }
    for attempt in 0..12 {
        let s = slug::generate(state.cfg.slug_style, state.cfg.slug_length, attempt);
        let res = state
            .db
            .link_insert(NewLink {
                slug: s.clone(),
                url: url.clone(),
                user_id: user.id,
                hits: 0,
                created_at: now(),
                source: "new".into(),
            })
            .await;
        match res {
            Ok(_) => return get(state, &s).await,
            Err(DbError::Conflict) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(AppError::internal("could not generate a free slug"))
}

async fn get(state: &State, slug: &str) -> AppResult<LinkView> {
    let l = state
        .db
        .link_by_slug(slug.to_string())
        .await?
        .ok_or_else(|| AppError::not_found("link not found"))?;
    Ok(view(state, l))
}

async fn owned(state: &State, actor: &User, slug: &str) -> AppResult<Link> {
    match state.db.link_by_slug(slug.to_string()).await? {
        Some(l) if l.user_id == actor.id || actor.is_admin => Ok(l),
        _ => Err(AppError::not_found("link not found")),
    }
}

pub async fn update(state: &State, actor: &User, slug: &str, url: &str) -> AppResult<LinkView> {
    let url = url_policy::validate_target(url).map_err(bad)?;
    let l = owned(state, actor, slug).await?;
    state.db.link_update_url(l.slug.clone(), url, now()).await?;
    get(state, &l.slug).await
}

pub async fn delete(state: &State, actor: &User, slug: &str) -> AppResult<()> {
    let l = owned(state, actor, slug).await?;
    state.db.link_delete(l.slug).await?;
    Ok(())
}

pub async fn list(
    state: &State,
    actor: &User,
    all: bool,
    q: Option<String>,
    page: i64,
    per_page: i64,
) -> AppResult<Page<LinkView>> {
    if all && !actor.is_admin {
        return Err(AppError::forbidden(
            "admin_only",
            "only admins can list all links",
        ));
    }
    let p = state
        .db
        .link_list(LinkQuery {
            user_id: if all { None } else { Some(actor.id) },
            q,
            page,
            per_page,
        })
        .await?;
    Ok(Page {
        total: p.total,
        items: p.items.into_iter().map(|l| view(state, l)).collect(),
    })
}
