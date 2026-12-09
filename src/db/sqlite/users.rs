// SPDX-License-Identifier: MIT
//! Users.

use rusqlite::{OptionalExtension, Row, params};

use super::{Ctx, SqliteDb};
use crate::db::model::{DbResult, NewUser, User, UserStats};

pub(super) const USER_COLS: &str = "u.id, u.username, u.password_hash, u.must_change_password, u.is_admin, u.enabled, \
     u.quota_bytes, u.created_at";

/// Map the eight `USER_COLS` starting at column `o`.
pub(super) fn user_at(r: &Row<'_>, o: usize) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(o)?,
        username: r.get(o + 1)?,
        password_hash: r.get(o + 2)?,
        must_change_password: r.get::<_, i64>(o + 3)? != 0,
        is_admin: r.get::<_, i64>(o + 4)? != 0,
        enabled: r.get::<_, i64>(o + 5)? != 0,
        quota_bytes: r.get(o + 6)?,
        created_at: r.get(o + 7)?,
    })
}

impl SqliteDb {
    pub fn user_create(&self, u: NewUser) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO users (username, username_lower, password_hash, must_change_password,
                                is_admin, enabled, quota_bytes, v6_uuid, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                u.username,
                u.username.to_lowercase(),
                u.password_hash,
                i64::from(u.must_change_password),
                i64::from(u.is_admin),
                i64::from(u.enabled),
                u.quota_bytes,
                u.v6_uuid,
                crate::util::now()
            ],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    pub fn user_by_id(&self, id: i64) -> DbResult<Option<User>> {
        self.conn()
            .query_row(
                &format!("SELECT {USER_COLS} FROM users u WHERE u.id = ?1"),
                [id],
                |r| user_at(r, 0),
            )
            .optional()
            .db()
    }

    pub fn user_by_name(&self, username: String) -> DbResult<Option<User>> {
        self.conn()
            .query_row(
                &format!("SELECT {USER_COLS} FROM users u WHERE u.username_lower = ?1"),
                [username.to_lowercase()],
                |r| user_at(r, 0),
            )
            .optional()
            .db()
    }

    pub fn user_list(&self) -> DbResult<Vec<UserStats>> {
        let c = self.conn();
        let mut st = c
            .prepare(&format!(
                "SELECT {USER_COLS},
                    (SELECT COALESCE(SUM(f.size), 0) FROM files f WHERE f.user_id = u.id),
                    (SELECT COUNT(*) FROM files f WHERE f.user_id = u.id),
                    (SELECT COUNT(*) FROM links l WHERE l.user_id = u.id),
                    (SELECT COUNT(*) FROM identities i WHERE i.user_id = u.id)
                 FROM users u ORDER BY u.id"
            ))
            .db()?;
        st.query_map([], |r| {
            let user = user_at(r, 0)?;
            Ok(UserStats {
                has_password: user.password_hash.is_some(),
                user,
                used_bytes: r.get(8)?,
                file_count: r.get(9)?,
                link_count: r.get(10)?,
                identity_count: r.get(11)?,
            })
        })
        .db()?
        .collect::<Result<_, _>>()
        .db()
    }

    pub fn user_count(&self) -> DbResult<i64> {
        self.conn()
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .db()
    }

    pub fn user_first_admin(&self) -> DbResult<Option<User>> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {USER_COLS} FROM users u WHERE u.is_admin = 1 ORDER BY u.id LIMIT 1"
                ),
                [],
                |r| user_at(r, 0),
            )
            .optional()
            .db()
    }

    pub fn user_update_password(
        &self,
        id: i64,
        hash: Option<String>,
        must_change: bool,
    ) -> DbResult<()> {
        self.conn()
            .execute(
                "UPDATE users SET password_hash = ?2, must_change_password = ?3 WHERE id = ?1",
                params![id, hash, i64::from(must_change)],
            )
            .db()
            .map(drop)
    }

    pub fn user_update_flags(
        &self,
        id: i64,
        is_admin: Option<bool>,
        enabled: Option<bool>,
    ) -> DbResult<()> {
        let c = self.conn();
        if let Some(a) = is_admin {
            c.execute(
                "UPDATE users SET is_admin = ?2 WHERE id = ?1",
                params![id, i64::from(a)],
            )
            .db()?;
        }
        if let Some(e) = enabled {
            c.execute(
                "UPDATE users SET enabled = ?2 WHERE id = ?1",
                params![id, i64::from(e)],
            )
            .db()?;
        }
        Ok(())
    }

    pub fn user_update_quota(&self, id: i64, quota: Option<i64>) -> DbResult<()> {
        self.conn()
            .execute(
                "UPDATE users SET quota_bytes = ?2 WHERE id = ?1",
                params![id, quota],
            )
            .db()
            .map(drop)
    }

    pub fn user_used_bytes(&self, id: i64) -> DbResult<i64> {
        self.conn()
            .query_row(
                "SELECT COALESCE(SUM(size), 0) FROM files WHERE user_id = ?1",
                [id],
                |r| r.get(0),
            )
            .db()
    }
}
