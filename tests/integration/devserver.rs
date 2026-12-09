// SPDX-License-Identifier: MIT
//! Not a test: keeps an instance with the mock bucket running for manual or browser
//! checks. `OGARI_DEV_DIR=<dir> cargo test devserver -- --ignored`
//! - writes the panel URL to `<dir>/url` once up,
//! - creating `<dir>/deny_cors` makes the bucket refuse browser uploads,
//! - removing `<dir>/url` (or 10 minutes) stops it.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::harness::{Opts, spawn};

#[test]
#[ignore = "manual: dev server for browser checks"]
fn devserver() {
    let dir = std::path::PathBuf::from(std::env::var("OGARI_DEV_DIR").expect("OGARI_DEV_DIR"));
    let app = spawn(Opts {
        env: vec![("OGARI_ADMIN_PASSWORD", "devpassword123".into())],
        ..Opts::default()
    });
    let url_file = dir.join("url");
    std::fs::write(&url_file, &app.panel).unwrap();
    let start = Instant::now();
    while url_file.exists() && start.elapsed() < Duration::from_secs(600) {
        app.s3
            .deny_cors
            .store(dir.join("deny_cors").exists(), Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
    }
    // report what the bucket saw, for the browser script's caller
    let objects: Vec<serde_json::Value> = app
        .s3
        .objects
        .lock()
        .unwrap()
        .iter()
        .map(|(k, o)| {
            let leaks = [&b"GPS"[..], b"Bob", b"xmpmeta", b"secret"]
                .iter()
                .any(|n| o.data.windows(n.len()).any(|w| w == *n));
            serde_json::json!({
                "key": k,
                "sha256": ogari::util::sha256_hex(&o.data),
                "leaks": leaks,
                "disposition": o.content_disposition,
            })
        })
        .collect();
    std::fs::write(
        dir.join("report"),
        serde_json::json!({
            "presigned_ok": app.s3.presigned_ok.load(Ordering::SeqCst),
            "presigned_refused": app.s3.presigned_refused.load(Ordering::SeqCst),
            "open_uploads": app.s3.open_uploads(),
            "objects": objects,
        })
        .to_string(),
    )
    .unwrap();
}
