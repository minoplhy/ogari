// SPDX-License-Identifier: MIT
//! CDN purge hooks: generic webhook and the built-in providers, plus local/S3
//! thumbnail relocation and reconcile's local checks.

use serde_json::json;

use super::harness::{ADMIN_PW, Client, Opts, block_on, eventually, png, spawn, thumb_key_of};
use super::mock_cdn::{self, Hit};
use ogari::services::thumbs::{self, ThumbStore};

/// Upload a PNG, wait for its thumbnail, delete it; returns (file name, thumbnail key).
fn upload_and_delete(app: &super::harness::TestApp) -> (String, String) {
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let up = c
        .upload("api/files", "file", "p.png", "image/png", &png(64, 64), &[])
        .json();
    let name = up["name"].as_str().unwrap().to_string();
    let thumb = thumb_key_of(app, &name).expect("thumbnail");
    assert_eq!(c.delete(&format!("api/files/{name}")).status, 200);
    (name, thumb)
}

fn wait_hits(st: &mock_cdn::CdnState, n: usize) -> Vec<Hit> {
    assert!(
        eventually(|| st.hits.lock().unwrap().len() >= n),
        "expected {n} purge call(s)"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    st.hits.lock().unwrap().clone()
}

#[test]
fn purge_providers() {
    // Generic webhook; local thumbnails are not on the CDN, so only the file is purged.
    let (base, st) = mock_cdn::start();
    let app = spawn(Opts {
        env: vec![
            ("OGARI_CDN_PURGE", "webhook".into()),
            ("OGARI_CDN_PURGE_URL", format!("{base}/hook")),
            ("OGARI_CDN_PURGE_TOKEN", "tok".into()),
        ],
        ..Opts::default()
    });
    let (name, _) = upload_and_delete(&app);
    let hits = wait_hits(&st, 1);
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].method.as_str(), hits[0].path.as_str()),
        ("POST", "/hook")
    );
    assert_eq!(hits[0].auth.as_deref(), Some("Bearer tok"));
    let body: serde_json::Value = serde_json::from_str(&hits[0].body).unwrap();
    assert_eq!(
        body,
        json!({ "urls": [format!("https://cdn.example/{name}")] })
    );

    // Cloudflare-style zone purge, with bucket thumbnails (purged too).
    let (base, st) = mock_cdn::start();
    let app = spawn(Opts {
        env: vec![
            ("OGARI_CDN_PURGE", "cloudflare".into()),
            ("OGARI_CDN_PURGE_ZONE", "zone1".into()),
            ("OGARI_CDN_PURGE_TOKEN", "cf".into()),
            ("OGARI_CDN_PURGE_API_BASE", base.clone()),
            ("OGARI_THUMB_STORAGE", "s3".into()),
        ],
        ..Opts::default()
    });
    let (name, thumb) = upload_and_delete(&app);
    let hits = wait_hits(&st, 1);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/zones/zone1/purge_cache");
    let body: serde_json::Value = serde_json::from_str(&hits[0].body).unwrap();
    assert_eq!(
        body["files"],
        json!([
            format!("https://cdn.example/{name}"),
            format!("https://cdn.example/{thumb}")
        ])
    );

    // Bunny-style purge: one call per URL with an access key.
    let (base, st) = mock_cdn::start();
    let app = spawn(Opts {
        env: vec![
            ("OGARI_CDN_PURGE", "bunny".into()),
            ("OGARI_CDN_PURGE_TOKEN", "bk".into()),
            ("OGARI_CDN_PURGE_API_BASE", base),
        ],
        ..Opts::default()
    });
    let (name, _) = upload_and_delete(&app);
    let hits = wait_hits(&st, 1);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/purge");
    assert_eq!(hits[0].accesskey.as_deref(), Some("bk"));
    assert!(
        hits[0].query.contains(&format!("cdn.example%2F{name}")),
        "{}",
        hits[0].query
    );

    // No purge configured: nothing is called (nothing to assert beyond not crashing).
    let app = spawn(Opts::default());
    assert!(app.state.cdn.is_none());
    upload_and_delete(&app);
}

#[test]
fn relocate_thumbnails_and_reconcile_local() {
    let app = spawn(Opts::default());
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let name = c
        .upload("api/files", "file", "p.png", "image/png", &png(64, 64), &[])
        .json()["name"]
        .as_str()
        .unwrap()
        .to_string();
    let key = thumb_key_of(&app, &name).expect("thumbnail");
    let local = app.data_dir.join(&key);
    assert!(eventually(|| local.exists()));

    let check = || {
        block_on(ogari::services::reconcile::run(
            &app.state.db,
            app.state.bucket.clone(),
            &app.state.cfg.thumb_dir(),
            &ogari::services::reconcile::Options::default(),
        ))
        .unwrap()
    };
    let rep = check();
    assert!(rep.is_clean(), "{rep:?}");
    assert_eq!(rep.local_thumbnails, 1);

    // Local → S3: copied, row updated, local copy removed; URL follows.
    let r = block_on(thumbs::relocate(&app.state, ThumbStore::S3, false)).unwrap();
    assert_eq!((r.moved, r.failed), (1, 0));
    assert!(app.s3.get(&key).is_some() && !local.exists());
    assert_eq!(
        c.get("api/files").json()["items"][0]["thumbnailUrl"],
        format!("https://cdn.example/{key}")
    );
    assert!(check().is_clean());
    // Running again is a no-op.
    let r = block_on(thumbs::relocate(&app.state, ThumbStore::S3, false)).unwrap();
    assert_eq!((r.moved, r.already), (0, 1));

    // S3 → local.
    let r = block_on(thumbs::relocate(&app.state, ThumbStore::Local, false)).unwrap();
    assert_eq!(r.moved, 1);
    assert!(local.exists() && app.s3.get(&key).is_none());
    assert_eq!(c.get(&key).status, 200);

    // A stray local file is reported and removed by --fix-thumbs; a missing one too.
    std::fs::write(app.data_dir.join("thumbs/stray.png.jpg"), b"x").unwrap();
    std::fs::remove_file(&local).unwrap();
    let rep = check();
    assert_eq!(
        rep.dangling_local_thumbnails,
        vec!["stray.png.jpg".to_string()]
    );
    assert_eq!(rep.missing_thumbnails, vec![name.clone()]);
    block_on(ogari::services::reconcile::run(
        &app.state.db,
        app.state.bucket.clone(),
        &app.state.cfg.thumb_dir(),
        &ogari::services::reconcile::Options {
            fix_thumbs: true,
            ..Default::default()
        },
    ))
    .unwrap();
    assert!(!app.data_dir.join("thumbs/stray.png.jpg").exists());
    assert!(check().is_clean());
}
