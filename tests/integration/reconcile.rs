// SPDX-License-Identifier: MIT
//! Bucket ⇄ database reconciliation and listing safety.

use std::sync::atomic::Ordering;

use ogari::services::reconcile::{self, Options};

use super::harness::{ADMIN_PW, Client, Opts, block_on, spawn};

#[test]
fn finds_and_repairs_drift() {
    let app = spawn(Opts {
        env: vec![("OGARI_THUMBNAILS", "false".into())],
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let a = c
        .upload("api/files", "file", "a.txt", "text/plain", b"aaa", &[])
        .json();
    let b = c
        .upload("api/files", "file", "b.txt", "text/plain", b"bbb", &[])
        .json();
    let (a, b) = (
        a["name"].as_str().unwrap().to_string(),
        b["name"].as_str().unwrap().to_string(),
    );

    let run = |opts: Options| {
        let opts = Options {
            ignore_prefixes: app.state.cfg.reconcile_ignore.clone(),
            ..opts
        };
        block_on(reconcile::run(
            &app.state.db,
            app.state.bucket.clone(),
            &app.state.cfg.thumb_dir(),
            &opts,
        ))
        .unwrap()
    };
    assert!(run(Options::default()).is_clean());

    // Drift: an orphan, an object deleted behind our back, a dangling thumbnail, legacy copies.
    app.s3
        .put("stray.bin", b"orphan!", "application/octet-stream");
    app.s3.remove(&b);
    app.s3.put("thumbs/ghost.png.jpg", b"jpg", "image/jpeg");
    app.s3.put("chibisafe/uuid/old.png", b"v7", "image/png");
    app.s3
        .put(".well-known/matrix/client", b"{}", "application/json");
    app.s3.put("quarantine/", b"", "application/octet-stream"); // console folder marker
    for k in [
        "01M9D3YXC5ZRA5DM0V7T2G4R7K/original",
        "media/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/x.png",
        "thumbnails/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/1.webp",
    ] {
        app.s3.put(k, b"v7", "application/octet-stream");
    }
    let rep = run(Options::default());
    assert_eq!(rep.orphans.len(), 1);
    assert_eq!(rep.orphans[0].key, "stray.bin");
    assert_eq!(rep.missing, vec![b.clone()]);
    assert_eq!(
        rep.dangling_thumbnails,
        vec!["thumbs/ghost.png.jpg".to_string()]
    );
    assert_eq!(rep.legacy.get("chibisafe/"), Some(&1));
    assert_eq!(rep.legacy.get(reconcile::LEGACY_V7_ULID), Some(&2));
    assert_eq!(rep.legacy.get(reconcile::LEGACY_V7_THUMBS), Some(&1));
    assert_eq!(rep.ignored.get(".well-known/"), Some(&1), "never an orphan");
    assert_eq!(rep.ignored.get("(empty folder markers)"), Some(&1));
    assert!(
        rep.quarantine_unmapped.is_empty(),
        "a folder marker is not a quarantined file"
    );
    assert!(!rep.is_clean());

    // Admin page shows the stored report.
    let page = c.get("api/admin/storage").json();
    assert_eq!(page["report"]["orphans"][0]["key"], "stray.bin");

    // Dry run changes nothing.
    let admin_id = block_on(app.state.db.user_by_name("admin".into()))
        .unwrap()
        .unwrap()
        .id;
    let dry = run(Options {
        adopt_owner: Some(admin_id),
        mark_missing: true,
        fix_thumbs: true,
        dry_run: true,
        ..Options::default()
    });
    assert!(!dry.actions.is_empty());
    assert_eq!(run(Options::default()).orphans.len(), 1);

    // Repair.
    run(Options {
        adopt_owner: Some(admin_id),
        mark_missing: true,
        fix_thumbs: true,
        ..Options::default()
    });
    let after = run(Options::default());
    assert!(after.orphans.is_empty() && after.dangling_thumbnails.is_empty());
    assert!(app.s3.get("thumbs/ghost.png.jpg").is_none());
    let listed = c.get(&format!("api/files?q={b}")).json();
    assert_eq!(listed["items"][0]["status"], "missing");
    let adopted = c.get("api/files?q=stray").json();
    assert_eq!(adopted["items"][0]["source"], "adopted");

    // Deleting the missing row clears the last problem.
    assert_eq!(c.delete(&format!("api/files/{b}")).status, 200);
    assert!(run(Options::default()).is_clean());
    assert!(app.s3.get(&a).is_some());

    // Legacy objects are only deleted when asked explicitly.
    run(Options {
        delete_orphans: true,
        include_legacy: true,
        ..Options::default()
    });
    assert!(app.s3.get("chibisafe/uuid/old.png").is_none());
    for k in [
        "01M9D3YXC5ZRA5DM0V7T2G4R7K/original",
        "media/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/x.png",
        "thumbnails/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/1.webp",
    ] {
        assert!(app.s3.get(k).is_none(), "{k}");
    }
    assert!(
        app.s3.get(".well-known/matrix/client").is_some(),
        "ignored prefixes are never deleted"
    );
    assert!(app.s3.get(&a).is_some());
}

#[test]
fn listing_paginates_and_aborts_on_repeated_tokens() {
    let app = spawn(Opts::default());
    for i in 0..1205 {
        app.s3.put(
            &format!("bulk/{i:05}.bin"),
            b"x",
            "application/octet-stream",
        );
    }
    app.s3.page_size.store(100, Ordering::SeqCst);
    let all = app.state.bucket.list_all().unwrap();
    assert_eq!(all.len(), 1205);

    app.s3.repeat_token.store(true, Ordering::SeqCst);
    let err = app.state.bucket.list_all().unwrap_err();
    assert_eq!(err.code, "RepeatedToken");
}
