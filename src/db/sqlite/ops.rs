// SPDX-License-Identifier: MIT
//! Pending storage operations (intent log) and the key/value meta table.

use rusqlite::{OptionalExtension, params};

use super::{Ctx, SqliteDb};
use crate::db::model::{DbResult, PendingOp};

impl SqliteDb {
    pub fn pending_add(
        &self,
        kind: String,
        object_key: String,
        extra_key: Option<String>,
    ) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO pending_ops (kind, object_key, extra_key, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![kind, object_key, extra_key, crate::util::now()],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    pub fn pending_set_extra(&self, id: i64, extra_key: Option<String>) -> DbResult<()> {
        self.conn()
            .execute(
                "UPDATE pending_ops SET extra_key = ?2 WHERE id = ?1",
                params![id, extra_key],
            )
            .db()
            .map(drop)
    }

    pub fn pending_remove(&self, id: i64) -> DbResult<()> {
        self.conn()
            .execute("DELETE FROM pending_ops WHERE id = ?1", [id])
            .db()
            .map(drop)
    }

    pub fn pending_all(&self) -> DbResult<Vec<PendingOp>> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT id, kind, object_key, extra_key, created_at FROM pending_ops ORDER BY id",
            )
            .db()?;
        st.query_map([], |r| {
            Ok(PendingOp {
                id: r.get(0)?,
                kind: r.get(1)?,
                object_key: r.get(2)?,
                extra_key: r.get(3)?,
                created_at: r.get(4)?,
            })
        })
        .db()?
        .collect::<Result<_, _>>()
        .db()
    }

    pub fn meta_get(&self, k: String) -> DbResult<Option<String>> {
        self.conn()
            .query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0))
            .optional()
            .db()
    }

    pub fn meta_set(&self, k: String, v: String) -> DbResult<()> {
        let mut c = self.conn();
        let tx = c.transaction().db()?;
        tx.execute("DELETE FROM meta WHERE k = ?1", [&k]).db()?;
        tx.execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", params![k, v])
            .db()?;
        tx.commit().db()
    }
}
