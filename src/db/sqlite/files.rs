// SPDX-License-Identifier: MIT
//! File records.

use rusqlite::{OptionalExtension, Row, params};

use super::{Ctx, SqliteDb};
use crate::db::model::{
    DbResult, FileQuery, FileRec, NewFile, ObjectRow, Page, ThumbStore, like_pattern, page_bounds,
};

const FILE_COLS: &str = "f.id, f.name, f.object_key, f.user_id, u.username, f.original, \
     f.content_type, f.size, f.sha256, f.thumb_key, f.quarantined, f.source, f.status, \
     f.created_at, f.last_verified_at, f.thumb_location";

/// Rows written before `thumb_location` existed always had S3 thumbnails.
fn store_of(key: Option<&String>, loc: Option<String>) -> Option<ThumbStore> {
    key.map(|_| {
        loc.as_deref()
            .and_then(ThumbStore::parse)
            .unwrap_or(ThumbStore::S3)
    })
}

fn file_at(r: &Row<'_>) -> rusqlite::Result<FileRec> {
    let thumb_key: Option<String> = r.get(9)?;
    Ok(FileRec {
        thumb_store: store_of(thumb_key.as_ref(), r.get(15)?),
        thumb_key,
        id: r.get(0)?,
        name: r.get(1)?,
        object_key: r.get(2)?,
        user_id: r.get(3)?,
        username: r.get(4)?,
        original: r.get(5)?,
        content_type: r.get(6)?,
        size: r.get(7)?,
        sha256: r.get(8)?,
        quarantined: r.get::<_, i64>(10)? != 0,
        source: r.get(11)?,
        status: r.get(12)?,
        created_at: r.get(13)?,
        last_verified_at: r.get(14)?,
    })
}

impl SqliteDb {
    pub fn file_insert(&self, f: NewFile) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO files (name, object_key, user_id, original, content_type, size, sha256,
                                delete_token_hash, thumb_key, quarantined, source, created_at,
                                thumb_location)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                     CASE WHEN ?9 IS NULL THEN NULL ELSE 's3' END)",
            params![
                f.name,
                f.object_key,
                f.user_id,
                f.original,
                f.content_type,
                f.size,
                f.sha256,
                f.delete_token_hash,
                f.thumb_key,
                i64::from(f.quarantined),
                f.source,
                f.created_at
            ],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    fn file_where(&self, clause: &str, arg: String) -> DbResult<Option<FileRec>> {
        self.conn()
            .query_row(
                &format!("SELECT {FILE_COLS} FROM files f JOIN users u ON u.id = f.user_id WHERE {clause}"),
                [arg],
                file_at,
            )
            .optional()
            .db()
    }

    pub fn file_by_name(&self, name: String) -> DbResult<Option<FileRec>> {
        self.file_where("f.name = ?1", name)
    }

    pub fn file_by_delete_token(&self, hash: String) -> DbResult<Option<FileRec>> {
        self.file_where("f.delete_token_hash = ?1", hash)
    }

    pub fn file_list(&self, q: FileQuery) -> DbResult<Page<FileRec>> {
        let (limit, offset) = page_bounds(q.page, q.per_page);
        let pattern =
            q.q.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(like_pattern);
        let filter = "(?1 IS NULL OR f.user_id = ?1) AND (?2 = 1 OR f.quarantined = 0)
             AND (?3 IS NULL OR lower(f.original) LIKE ?3 ESCAPE '\\' OR lower(f.name) LIKE ?3 ESCAPE '\\')";
        let c = self.conn();
        let total: i64 = c
            .query_row(
                &format!("SELECT COUNT(*) FROM files f WHERE {filter}"),
                params![q.user_id, i64::from(q.include_quarantined), pattern],
                |r| r.get(0),
            )
            .db()?;
        let mut st = c
            .prepare(&format!(
                "SELECT {FILE_COLS} FROM files f JOIN users u ON u.id = f.user_id
                 WHERE {filter} ORDER BY f.id DESC LIMIT ?4 OFFSET ?5"
            ))
            .db()?;
        let items = st
            .query_map(
                params![
                    q.user_id,
                    i64::from(q.include_quarantined),
                    pattern,
                    limit,
                    offset
                ],
                file_at,
            )
            .db()?
            .collect::<Result<_, _>>()
            .db()?;
        Ok(Page { items, total })
    }

    pub fn file_delete(&self, name: String) -> DbResult<bool> {
        self.conn()
            .execute("DELETE FROM files WHERE name = ?1", [name])
            .db()
            .map(|n| n > 0)
    }

    pub fn file_set_thumb(
        &self,
        name: String,
        thumb: Option<(String, ThumbStore)>,
    ) -> DbResult<bool> {
        let (key, loc) = thumb.map_or((None, None), |(k, s)| (Some(k), Some(s.as_str())));
        self.conn()
            .execute(
                "UPDATE files SET thumb_key = ?2, thumb_location = ?3 WHERE name = ?1",
                params![name, key, loc],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn file_set_status(&self, name: String, status: String, now: i64) -> DbResult<bool> {
        self.conn()
            .execute(
                "UPDATE files SET status = ?2, last_verified_at = ?3 WHERE name = ?1",
                params![name, status, now],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn file_set_original(&self, name: String, original: String) -> DbResult<bool> {
        self.conn()
            .execute(
                "UPDATE files SET original = ?2 WHERE name = ?1",
                params![name, original],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn file_set_quarantine(
        &self,
        name: String,
        object_key: String,
        quarantined: bool,
    ) -> DbResult<bool> {
        self.conn()
            .execute(
                "UPDATE files SET object_key = ?2, quarantined = ?3 WHERE name = ?1",
                params![name, object_key, i64::from(quarantined)],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn file_set_content_type(&self, name: String, content_type: String) -> DbResult<bool> {
        self.conn()
            .execute(
                "UPDATE files SET content_type = ?2 WHERE name = ?1",
                params![name, content_type],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn file_objects(&self) -> DbResult<Vec<ObjectRow>> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT name, object_key, size, thumb_key, quarantined, status, thumb_location \
                 FROM files",
            )
            .db()?;
        st.query_map([], |r| {
            let thumb_key: Option<String> = r.get(3)?;
            Ok(ObjectRow {
                thumb_store: store_of(thumb_key.as_ref(), r.get(6)?),
                thumb_key,
                name: r.get(0)?,
                object_key: r.get(1)?,
                size: r.get(2)?,
                quarantined: r.get::<_, i64>(4)? != 0,
                status: r.get(5)?,
            })
        })
        .db()?
        .collect::<Result<_, _>>()
        .db()
    }

    pub fn files_for_thumbs(
        &self,
        user_id: Option<i64>,
        include_existing: bool,
    ) -> DbResult<Vec<FileRec>> {
        let c = self.conn();
        let mut st = c
            .prepare(&format!(
                "SELECT {FILE_COLS} FROM files f JOIN users u ON u.id = f.user_id
                 WHERE (?2 = 1 OR f.thumb_key IS NULL) AND f.quarantined = 0 AND f.status = 'ok'
                   AND (?1 IS NULL OR f.user_id = ?1)
                 ORDER BY f.id"
            ))
            .db()?;
        st.query_map(params![user_id, i64::from(include_existing)], file_at)
            .db()?
            .collect::<Result<_, _>>()
            .db()
    }
}
