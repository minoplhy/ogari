// SPDX-License-Identifier: MIT
//! OGARI — a self-hosted file host and URL shortener.
//!
//! Files are uploaded through the server into an S3-compatible bucket (Backblaze B2)
//! and served straight from a CDN under permanent links. Short links are served by a
//! separate, minimal listener. Layers only depend downward:
//! `http` / `cli` → `services` → `db` / `storage` → `domain` (+ `util`).

pub mod cli;
pub mod config;
pub mod db;
pub mod domain;
pub mod error;
pub mod http;
#[cfg(feature = "sqlite")]
pub mod import;
pub mod services;
pub mod storage;
pub mod util;

/// Crate version, shown by `ogari version` and `/api/health`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
