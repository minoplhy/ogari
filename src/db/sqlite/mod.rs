// SPDX-License-Identifier: MIT
//! SQLite backend (rusqlite, WAL). A tiny fixed pool of connections; every call is
//! synchronous and runs on the blocking thread pool via [`super::Db`].

// Methods take owned values on purpose: `Db` moves arguments onto the blocking pool.
#![allow(clippy::needless_pass_by_value)]

mod auth;
mod files;
mod links;
mod ops;
mod users;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, ErrorCode};

use crate::db::model::{DbError, DbResult};

/// Ordered migrations. Versions match `migrations/<backend>/NNNN_*.sql` everywhere.
const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../../../migrations/sqlite/0001_init.sql")),
    (
        2,
        include_str!("../../../migrations/sqlite/0002_thumb_location.sql"),
    ),
];

const POOL_SIZE: usize = 4;

/// SQLite database handle. Cheap to clone.
#[derive(Clone)]
pub struct SqliteDb {
    inner: Arc<Inner>,
}

struct Inner {
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

pub(crate) fn map_err(e: rusqlite::Error) -> DbError {
    match e {
        rusqlite::Error::QueryReturnedNoRows => DbError::NotFound,
        rusqlite::Error::SqliteFailure(ref f, _) if f.code == ErrorCode::ConstraintViolation => {
            // 2067 = SQLITE_CONSTRAINT_UNIQUE, 1555 = SQLITE_CONSTRAINT_PRIMARYKEY
            if matches!(f.extended_code, 2067 | 1555) {
                DbError::Conflict
            } else {
                DbError::Other(e.to_string())
            }
        }
        other => DbError::Other(other.to_string()),
    }
}

/// `?` adapter for rusqlite results.
pub(crate) trait Ctx<T> {
    fn db(self) -> DbResult<T>;
}

impl<T> Ctx<T> for rusqlite::Result<T> {
    fn db(self) -> DbResult<T> {
        self.map_err(map_err)
    }
}

impl SqliteDb {
    /// Open (and create) the database file with WAL and foreign keys on.
    pub fn open(path: &str) -> DbResult<Self> {
        if let Some(parent) = Path::new(path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| DbError::Other(format!("create {}: {e}", parent.display())))?;
        }
        let mut conns = Vec::with_capacity(POOL_SIZE);
        for i in 0..POOL_SIZE {
            let c = Connection::open(path).db()?;
            c.busy_timeout(std::time::Duration::from_secs(10)).db()?;
            if i == 0 {
                c.pragma_update(None, "journal_mode", "WAL").db()?;
            }
            c.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")
                .db()?;
            conns.push(Mutex::new(c));
        }
        Ok(Self {
            inner: Arc::new(Inner {
                conns,
                next: AtomicUsize::new(0),
            }),
        })
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        let n = self.inner.conns.len();
        let start = self.inner.next.fetch_add(1, Ordering::Relaxed);
        for k in 0..n {
            if let Ok(g) = self.inner.conns[(start + k) % n].try_lock() {
                return g;
            }
        }
        self.inner.conns[start % n]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn migrate(&self) -> DbResult<u32> {
        let mut c = self.conn();
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version INTEGER PRIMARY KEY, applied_at BIGINT NOT NULL)",
        )
        .db()?;
        let current: u32 = c
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )
            .db()?;
        let mut version = current;
        for (v, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > current) {
            let tx = c.transaction().db()?;
            tx.execute_batch(sql).db()?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                (v, crate::util::now()),
            )
            .db()?;
            tx.commit().db()?;
            log::info!("applied database migration {v}");
            version = *v;
        }
        Ok(version)
    }
}
