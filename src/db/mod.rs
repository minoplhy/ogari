// SPDX-License-Identifier: MIT
//! Database access. The only place SQL lives.
//!
//! [`Db`] is an enum over the compiled-in backends; every repository method is an
//! `async fn` that dispatches to the backend. SQLite work runs on the blocking pool.
//! Adding Postgres/MariaDB later means one more variant, one `db/<backend>/` module and
//! one `migrations/<backend>/` directory; `conformance` tests run against each backend.

pub mod model;
mod repo;
#[cfg(feature = "sqlite")]
pub mod sqlite;

#[cfg(test)]
mod conformance;

pub use model::*;
pub use repo::Db;

#[cfg(not(any(feature = "sqlite")))]
compile_error!("enable at least one database backend feature (e.g. `sqlite`)");

impl Db {
    /// Open the database named by `url` (`sqlite://path`), creating it if needed.
    pub fn open(url: &str) -> Result<Self, String> {
        if let Some(path) = url.strip_prefix("sqlite://") {
            #[cfg(feature = "sqlite")]
            {
                return sqlite::SqliteDb::open(path)
                    .map(Db::Sqlite)
                    .map_err(|e| e.to_string());
            }
            #[cfg(not(feature = "sqlite"))]
            {
                let _ = path;
                return Err("this build has no SQLite support (feature `sqlite`)".into());
            }
        }
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            return Err("PostgreSQL support is planned but not compiled into this build".into());
        }
        if url.starts_with("mysql://") || url.starts_with("mariadb://") {
            return Err("MariaDB/MySQL support is planned but not compiled into this build".into());
        }
        Err(format!("unsupported OGARI_DATABASE_URL scheme: {url}"))
    }

    /// Short backend name for logs.
    pub fn backend(&self) -> &'static str {
        match self {
            #[cfg(feature = "sqlite")]
            Db::Sqlite(_) => "sqlite",
        }
    }
}
