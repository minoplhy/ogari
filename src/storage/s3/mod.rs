// SPDX-License-Identifier: MIT
//! A small, hand-written S3 client (`SigV4`) covering exactly what OGARI needs:
//! Put / Get / Head / Delete / Copy, `ListObjectsV2`, `ListObjectVersions` (sample) and
//! multipart upload. `ListParts` is deliberately absent: part `ETags` are kept locally,
//! which sidesteps B2's pagination quirk that hung chibisafe v7.
//!
//! All calls are blocking (ureq); async callers run them on the blocking pool.
//! Keys passed in and returned are relative to the configured `OGARI_S3_PREFIX`.

mod client;
mod multipart;
pub mod sigv4;
pub mod xml;

use std::fmt;

pub use client::{Bucket, HeadInfo, ListedObject, ObjectMeta, VersionSample};
pub use multipart::effective_part_size;

/// An S3 failure: HTTP status (0 for transport errors), S3 error code and message.
#[derive(Debug, Clone)]
pub struct S3Error {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl S3Error {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for S3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "S3 {} {}: {}", self.status, self.code, self.message)
    }
}

impl std::error::Error for S3Error {}
