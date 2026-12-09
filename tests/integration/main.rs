// SPDX-License-Identifier: MIT
//! End-to-end tests against a real OGARI instance, a mock S3 and a mock OpenID
//! provider — all in-process, one test binary (cheap to link on small machines).
// Test scaffolding: pedantic style lints are not enforced here (the library is).
#![allow(clippy::unwrap_used, clippy::pedantic)]

mod harness;
mod mock_cdn;
mod mock_oidc;
mod mock_s3;

mod cdn;
mod devserver;
mod direct;
mod edit;
mod flows;
mod import;
mod oidc;
mod privacy;
mod reconcile;
mod subpath;
