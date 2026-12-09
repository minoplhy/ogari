// SPDX-License-Identifier: MIT
//! API keys, sessions, linked OIDC identities and in-flight OIDC states.

use rusqlite::{OptionalExtension, Row, params};

use super::users::{USER_COLS, user_at};
use super::{Ctx, SqliteDb};
use crate::db::model::{ApiKey, DbResult, Identity, NewIdentity, OidcState, Session};

const IDENTITY_COLS: &str = "i.id, i.user_id, i.provider, i.issuer, i.subject, i.display_name, i.created_at, i.last_login_at";

fn identity_at(r: &Row<'_>, o: usize) -> rusqlite::Result<Identity> {
    Ok(Identity {
        id: r.get(o)?,
        user_id: r.get(o + 1)?,
        provider: r.get(o + 2)?,
        issuer: r.get(o + 3)?,
        subject: r.get(o + 4)?,
        display_name: r.get(o + 5)?,
        created_at: r.get(o + 6)?,
        last_login_at: r.get(o + 7)?,
    })
}

impl SqliteDb {
    pub fn api_key_create(&self, user_id: i64, key_hash: String, label: String) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO api_keys (user_id, key_hash, label, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user_id, key_hash, label, crate::util::now()],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    pub fn api_key_lookup(&self, key_hash: String) -> DbResult<Option<(i64, crate::db::User)>> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT k.id, {USER_COLS} FROM api_keys k JOIN users u ON u.id = k.user_id
                     WHERE k.key_hash = ?1"
                ),
                [key_hash],
                |r| Ok((r.get(0)?, user_at(r, 1)?)),
            )
            .optional()
            .db()
    }

    pub fn api_key_touch(&self, id: i64, now: i64) -> DbResult<()> {
        self.conn()
            .execute(
                "UPDATE api_keys SET last_used_at = ?2 WHERE id = ?1",
                params![id, now],
            )
            .db()
            .map(drop)
    }

    pub fn api_keys_for_user(&self, user_id: i64) -> DbResult<Vec<ApiKey>> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT id, user_id, label, created_at, last_used_at FROM api_keys
                 WHERE user_id = ?1 ORDER BY id",
            )
            .db()?;
        st.query_map([user_id], |r| {
            Ok(ApiKey {
                id: r.get(0)?,
                user_id: r.get(1)?,
                label: r.get(2)?,
                created_at: r.get(3)?,
                last_used_at: r.get(4)?,
            })
        })
        .db()?
        .collect::<Result<_, _>>()
        .db()
    }

    pub fn api_key_delete(&self, user_id: i64, id: i64) -> DbResult<bool> {
        self.conn()
            .execute(
                "DELETE FROM api_keys WHERE id = ?1 AND user_id = ?2",
                params![id, user_id],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn session_create(
        &self,
        token_hash: String,
        user_id: i64,
        csrf: String,
        created: i64,
        expires: i64,
    ) -> DbResult<()> {
        self.conn()
            .execute(
                "INSERT INTO sessions (token_hash, user_id, csrf_token, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![token_hash, user_id, csrf, created, expires],
            )
            .db()
            .map(drop)
    }

    pub fn session_get(&self, token_hash: String, now: i64) -> DbResult<Option<Session>> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT s.csrf_token, s.expires_at, {USER_COLS} FROM sessions s
                     JOIN users u ON u.id = s.user_id
                     WHERE s.token_hash = ?1 AND s.expires_at > ?2"
                ),
                params![token_hash, now],
                |r| {
                    Ok(Session {
                        csrf_token: r.get(0)?,
                        expires_at: r.get(1)?,
                        user: user_at(r, 2)?,
                    })
                },
            )
            .optional()
            .db()
    }

    pub fn session_delete(&self, token_hash: String) -> DbResult<()> {
        self.conn()
            .execute("DELETE FROM sessions WHERE token_hash = ?1", [token_hash])
            .db()
            .map(drop)
    }

    pub fn sessions_delete_for_user(&self, user_id: i64, keep: Option<String>) -> DbResult<()> {
        self.conn()
            .execute(
                "DELETE FROM sessions WHERE user_id = ?1 AND (?2 IS NULL OR token_hash <> ?2)",
                params![user_id, keep],
            )
            .db()
            .map(drop)
    }

    pub fn sessions_purge(&self, now: i64) -> DbResult<u64> {
        let c = self.conn();
        let a = c
            .execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])
            .db()?;
        let b = c
            .execute("DELETE FROM oidc_states WHERE expires_at <= ?1", [now])
            .db()?;
        Ok((a + b) as u64)
    }

    pub fn identity_create(&self, i: NewIdentity) -> DbResult<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO identities (user_id, provider, issuer, subject, display_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                i.user_id,
                i.provider,
                i.issuer,
                i.subject,
                i.display_name,
                crate::util::now()
            ],
        )
        .db()?;
        Ok(c.last_insert_rowid())
    }

    pub fn identity_find(
        &self,
        issuer: String,
        subject: String,
    ) -> DbResult<Option<(Identity, crate::db::User)>> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {IDENTITY_COLS}, {USER_COLS} FROM identities i
                     JOIN users u ON u.id = i.user_id WHERE i.issuer = ?1 AND i.subject = ?2"
                ),
                params![issuer, subject],
                |r| Ok((identity_at(r, 0)?, user_at(r, 8)?)),
            )
            .optional()
            .db()
    }

    pub fn identities_for_user(&self, user_id: i64) -> DbResult<Vec<Identity>> {
        let c = self.conn();
        let mut st = c
            .prepare(&format!(
                "SELECT {IDENTITY_COLS} FROM identities i WHERE i.user_id = ?1 ORDER BY i.id"
            ))
            .db()?;
        st.query_map([user_id], |r| identity_at(r, 0))
            .db()?
            .collect::<Result<_, _>>()
            .db()
    }

    pub fn identity_delete(&self, user_id: i64, id: i64) -> DbResult<bool> {
        self.conn()
            .execute(
                "DELETE FROM identities WHERE id = ?1 AND user_id = ?2",
                params![id, user_id],
            )
            .db()
            .map(|n| n > 0)
    }

    pub fn identity_touch(&self, id: i64, now: i64) -> DbResult<()> {
        self.conn()
            .execute(
                "UPDATE identities SET last_login_at = ?2 WHERE id = ?1",
                params![id, now],
            )
            .db()
            .map(drop)
    }

    pub fn oidc_state_put(&self, state_hash: String, s: OidcState) -> DbResult<()> {
        self.conn()
            .execute(
                "INSERT INTO oidc_states (state_hash, provider, mode, user_id, pkce_verifier, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![state_hash, s.provider, s.mode, s.user_id, s.pkce_verifier, s.expires_at],
            )
            .db()
            .map(drop)
    }

    pub fn oidc_state_take(&self, state_hash: String, now: i64) -> DbResult<Option<OidcState>> {
        let mut c = self.conn();
        let tx = c.transaction().db()?;
        let row = tx
            .query_row(
                "SELECT provider, mode, user_id, pkce_verifier, expires_at FROM oidc_states
                 WHERE state_hash = ?1",
                [&state_hash],
                |r| {
                    Ok(OidcState {
                        provider: r.get(0)?,
                        mode: r.get(1)?,
                        user_id: r.get(2)?,
                        pkce_verifier: r.get(3)?,
                        expires_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .db()?;
        tx.execute(
            "DELETE FROM oidc_states WHERE state_hash = ?1",
            [&state_hash],
        )
        .db()?;
        tx.commit().db()?;
        Ok(row.filter(|s| s.expires_at > now))
    }
}
