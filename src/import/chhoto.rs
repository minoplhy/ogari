// SPDX-License-Identifier: MIT
//! chhoto-url → OGARI. Slugs are kept exactly (old short links keep working once
//! `OGARI_SHORT_URL` equals the old `site_url`), destinations are re-validated and hit
//! counts carried over. The single chhoto API key is not imported (new API).

use std::path::Path;

use actix_web::web;

use super::{has_column, open_readonly, table_exists};
use crate::db::{DbError, NewLink};
use crate::domain::{slug, url_policy};
use crate::services::State;
use crate::util::now;

#[derive(Debug, Default)]
pub struct Report {
    pub imported: usize,
    pub duplicates: Vec<String>,
    /// (slug, reason)
    pub skipped: Vec<(String, String)>,
}

struct Row {
    slug: String,
    url: String,
    hits: i64,
}

fn read_source(path: &Path) -> Result<Vec<Row>, String> {
    let c = open_readonly(path)?;
    if !table_exists(&c, "urls")
        || !has_column(&c, "urls", "short_url")
        || !has_column(&c, "urls", "long_url")
    {
        return Err(format!(
            "{} does not look like a chhoto-url database (no urls table)",
            path.display()
        ));
    }
    let hits = if has_column(&c, "urls", "hits") {
        "hits"
    } else {
        "0"
    };
    let order = if has_column(&c, "urls", "id") {
        "ORDER BY id"
    } else {
        ""
    };
    let mut st = c
        .prepare(&format!(
            "SELECT short_url, long_url, {hits} FROM urls {order}"
        ))
        .map_err(|e| e.to_string())?;
    st.query_map([], |r| {
        Ok(Row {
            slug: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
            url: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            hits: r.get::<_, Option<i64>>(2)?.unwrap_or(0).max(0),
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

pub async fn import(
    state: &State,
    source: &Path,
    owner: &str,
    dry_run: bool,
) -> Result<Report, String> {
    let owner = state
        .db
        .user_by_name(owner.to_string())
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("--owner: no user named {owner}"))?;
    let p = source.to_path_buf();
    let rows = web::block(move || read_source(&p))
        .await
        .map_err(|e| e.to_string())??;
    let mut rep = Report::default();
    for r in rows {
        if !slug::is_servable(&r.slug) {
            rep.skipped
                .push((r.slug, "slug cannot be served as a path segment".into()));
            continue;
        }
        // Validate, but store the destination exactly as it was if it passes.
        if let Err(why) = url_policy::validate_target(&r.url) {
            rep.skipped
                .push((r.slug, format!("destination rejected: {why}")));
            continue;
        }
        if state
            .db
            .link_by_slug(r.slug.clone())
            .await
            .map_err(|e| e.to_string())?
            .is_some()
        {
            rep.duplicates.push(r.slug);
            continue;
        }
        if !dry_run {
            match state
                .db
                .link_insert(NewLink {
                    slug: r.slug.clone(),
                    url: r.url.trim().to_string(),
                    user_id: owner.id,
                    hits: r.hits,
                    created_at: now(),
                    source: "chhoto".into(),
                })
                .await
            {
                Ok(_) => {}
                Err(DbError::Conflict) => {
                    rep.duplicates.push(r.slug);
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        rep.imported += 1;
    }
    Ok(rep)
}

pub fn render(rep: &Report, dry_run: bool) -> String {
    let mut s = String::from(if dry_run {
        "chhoto-url import — DRY RUN (nothing written)\n"
    } else {
        "chhoto-url import — done\n"
    });
    s.push_str(&format!(
        "links imported: {}\nalready present: {}\nskipped: {}\n",
        rep.imported,
        rep.duplicates.len(),
        rep.skipped.len()
    ));
    for (slug, why) in &rep.skipped {
        s.push_str(&format!("  skipped {slug:?}: {why}\n"));
    }
    s
}
