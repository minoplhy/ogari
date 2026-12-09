// SPDX-License-Identifier: MIT
//! Importers for the systems OGARI replaces. Source databases are always SQLite files
//! and are opened strictly read-only, so these readers use rusqlite directly — they
//! read foreign schemas and are independent of OGARI's own database backend.

pub mod chhoto;
pub mod v6;

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

/// Open a foreign SQLite database read-only (never creates or modifies it).
pub fn open_readonly(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", path.display()))
}

pub(crate) fn table_exists(c: &Connection, table: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |_| Ok(()),
    )
    .is_ok()
}

pub(crate) fn has_column(c: &Connection, table: &str, column: &str) -> bool {
    c.prepare(&format!("SELECT * FROM \"{table}\" LIMIT 0"))
        .is_ok_and(|st| st.column_names().any(|c| c == column))
}

pub(crate) fn count(c: &Connection, table: &str) -> i64 {
    if !table_exists(c, table) {
        return 0;
    }
    c.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
        r.get(0)
    })
    .unwrap_or(0)
}
