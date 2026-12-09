// SPDX-License-Identifier: MIT
//! Short links.

use rusqlite::{OptionalExtension, Row, params};

use super::{Ctx, SqliteDb};
use crate::db::model::{DbResult, Link, LinkQuery, NewLink, Page, like_pattern, page_bounds};

const LINK_COLS: &str =
    "l.id, l.slug, l.url, l.user_id, u.username, l.hits, l.created_at, l.updated_at, l.source";

fn link_at(r: &Row<'_>) -> rusqlite::Result<Link> {
    Ok(Link {
        id: r.get(0)?,
        slug: r.get(1)?,
        url: r.get(2)?,
        user_id: r.get(3)?,
        username: r.get(4)?,
        hits: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        source: r.get(8)?,
    })
}

impl SqliteDb {
    pub fn link_insert(&self, l: NewLink) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO links (slug, url, user_id, hits, created_at, updated_at, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
            params![l.slug, l.url, l.user_id, l.hits, l.created_at, l.source],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    pub fn link_by_slug(&self, slug: String) -> DbResult<Option<Link>> {
        self.conn()
            .query_row(
                &format!("SELECT {LINK_COLS} FROM links l JOIN users u ON u.id = l.user_id WHERE l.slug = ?1"),
                [slug],
                link_at,
            )
            .optional()
            .db()
    }

    pub fn link_list(&self, q: LinkQuery) -> DbResult<Page<Link>> {
        let (limit, offset) = page_bounds(q.page, q.per_page);
        let pattern =
            q.q.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(like_pattern);
        let filter = "(?1 IS NULL OR l.user_id = ?1)
             AND (?2 IS NULL OR lower(l.slug) LIKE ?2 ESCAPE '\\' OR lower(l.url) LIKE ?2 ESCAPE '\\')";
        let c = self.conn();
        let total: i64 = c
            .query_row(
                &format!("SELECT COUNT(*) FROM links l WHERE {filter}"),
                params![q.user_id, pattern],
                |r| r.get(0),
            )
            .db()?;
        let mut st = c
            .prepare(&format!(
                "SELECT {LINK_COLS} FROM links l JOIN users u ON u.id = l.user_id
                 WHERE {filter} ORDER BY l.id DESC LIMIT ?3 OFFSET ?4"
            ))
            .db()?;
        let items = st
            .query_map(params![q.user_id, pattern, limit, offset], link_at)
            .db()?
            .collect::<Result<_, _>>()
            .db()?;
        Ok(Page { items, total })
    }

    pub fn link_update_url(&self, slug: String, url: String, now: i64) -> DbResult<bool> {
        self.conn()
            .execute(
                "UPDATE links SET url = ?2, updated_at = ?3 WHERE slug = ?1",
                params![slug, url, now],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn link_delete(&self, slug: String) -> DbResult<bool> {
        self.conn()
            .execute("DELETE FROM links WHERE slug = ?1", [slug])
            .db()
            .map(|n| n > 0)
    }

    pub fn link_hit(&self, slug: String) -> DbResult<Option<String>> {
        let c = self.conn();
        if c.execute("UPDATE links SET hits = hits + 1 WHERE slug = ?1", [&slug])
            .db()?
            == 0
        {
            return Ok(None);
        }
        c.query_row("SELECT url FROM links WHERE slug = ?1", [&slug], |r| {
            r.get(0)
        })
        .optional()
        .db()
    }
}
