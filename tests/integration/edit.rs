// SPDX-License-Identifier: MIT
//! Editing uploaded files (rename, quarantine, regenerate thumbnail), versioned
//! thumbnail keys with `thumbs backfill --rebuild`, and ffmpeg thumbnails.

use serde_json::json;

use super::harness::{ADMIN_PW, Client, Opts, block_on, eventually, png, spawn, thumb_key_of};
use super::mock_cdn;
use ogari::domain::thumb::{is_current, legacy_thumb_key};
use ogari::services::reconcile;

fn clean(app: &super::harness::TestApp) -> bool {
    let rep = block_on(reconcile::run(
        &app.state.db,
        app.state.bucket.clone(),
        &app.state.cfg.thumb_dir(),
        &reconcile::Options::for_config(&app.state.cfg),
    ))
    .unwrap();
    if !rep.is_clean() {
        eprintln!("{}", reconcile::summary(&rep));
    }
    rep.is_clean()
}

#[test]
fn rename_quarantine_and_regenerate() {
    let (cdn, hits) = mock_cdn::start();
    let app = spawn(Opts {
        env: vec![
            ("OGARI_CDN_PURGE", "webhook".into()),
            ("OGARI_CDN_PURGE_URL", format!("{cdn}/hook")),
        ],
        ..Opts::default()
    });
    let admin = Client::new(&app.panel);
    admin.login("admin", ADMIN_PW);
    let name = admin
        .upload(
            "api/files",
            "file",
            "Cat.png",
            "image/png",
            &png(640, 480),
            &[],
        )
        .json()["name"]
        .as_str()
        .unwrap()
        .to_string();
    let first_thumb = thumb_key_of(&app, &name).unwrap();
    assert!(is_current(&first_thumb));

    // The public object never carries the uploader's file name.
    let public_cd = format!("inline; filename=\"{name}\"");
    let obj = app.s3.get(&name).unwrap();
    assert_eq!(obj.content_disposition.as_deref(), Some(public_cd.as_str()));

    // Rename: private to the dashboard; the object, its metadata and the link are untouched.
    let before = hits.hits.lock().unwrap().len();
    let r = admin.json(
        "PATCH",
        &format!("api/files/{name}"),
        json!({ "original": "Holiday cat.png" }),
    );
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["original"], "Holiday cat.png");
    assert_eq!(r.json()["url"], format!("https://cdn.example/{name}"));
    let obj = app.s3.get(&name).unwrap();
    assert_eq!(obj.content_disposition.as_deref(), Some(public_cd.as_str()));
    assert_eq!(obj.content_type, "image/png");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(hits.hits.lock().unwrap().len(), before, "no purge needed");
    assert_eq!(
        admin
            .json(
                "PATCH",
                &format!("api/files/{name}"),
                json!({ "original": "  " })
            )
            .json()["error"]["code"],
        "bad_name"
    );

    // Another user can neither see nor edit it; a non-admin cannot quarantine.
    let temp = admin
        .post("api/admin/users", json!({ "username": "eve" }))
        .json()["tempPassword"]
        .as_str()
        .unwrap()
        .to_string();
    let eve = Client::new(&app.panel);
    eve.login("eve", &temp);
    eve.post(
        "api/me/password",
        json!({ "current": temp, "new": "eve-password-123" }),
    );
    assert_eq!(
        eve.json(
            "PATCH",
            &format!("api/files/{name}"),
            json!({ "original": "x" })
        )
        .status,
        404
    );
    assert_eq!(
        eve.post(&format!("api/files/{name}/thumbnail"), json!({}))
            .status,
        404
    );
    assert_eq!(
        eve.post(&format!("api/files/{name}/quarantine"), json!({}))
            .json()["error"]["code"],
        "admin_only"
    );

    // Regenerate: a new key (so caches can't go stale), the old copy removed.
    let r = admin.post(&format!("api/files/{name}/thumbnail"), json!({}));
    assert_eq!(r.status, 202, "{}", r.text());
    assert!(eventually(
        || thumb_key_of(&app, &name).unwrap() != first_thumb
    ));
    let second_thumb = thumb_key_of(&app, &name).unwrap();
    assert!(
        r.json()["thumbnailUrl"]
            .as_str()
            .unwrap()
            .ends_with(&second_thumb)
    );
    assert!(eventually(|| !app.data_dir.join(&first_thumb).exists()));
    assert!(app.data_dir.join(&second_thumb).exists());
    assert!(clean(&app));

    // Quarantine: object moves, thumbnail goes, the legacy link stops redirecting.
    let r = admin.post(&format!("api/files/{name}/quarantine"), json!({}));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.json()["warning"].as_str().unwrap().contains("public"));
    assert!(app.s3.get(&name).is_none());
    let moved = app.s3.get(&format!("quarantine/{name}")).unwrap();
    assert_eq!(
        moved.content_disposition.as_deref(),
        Some(public_cd.as_str())
    );
    assert!(!app.data_dir.join(&second_thumb).exists());
    assert_eq!(admin.get(&second_thumb).status, 404);
    assert_eq!(admin.get(&name).status, 404, "no legacy redirect");
    let f = block_on(app.state.db.file_by_name(name.clone()))
        .unwrap()
        .unwrap();
    assert!(f.quarantined && f.thumb_key.is_none());
    assert!(clean(&app));

    // Release: back at the root, a fresh thumbnail is made.
    let r = admin.post(&format!("api/files/{name}/unquarantine"), json!({}));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(app.s3.get(&name).is_some());
    assert!(app.s3.get(&format!("quarantine/{name}")).is_none());
    let third = thumb_key_of(&app, &name).expect("thumbnail after release");
    assert!(eventually(|| app.data_dir.join(&third).exists()));
    assert_eq!(admin.get(&name).status, 301);
    assert!(clean(&app));

    // An interrupted move (copy made, record unchanged) is undone on recovery.
    app.s3
        .put(&format!("quarantine/{name}"), b"half", "image/png");
    block_on(app.state.db.pending_add(
        "move".into(),
        name.clone(),
        Some(format!("{name}\nquarantine/{name}")),
    ))
    .unwrap();
    block_on(ogari::services::uploads::recover_pending(&app.state)).unwrap();
    assert!(app.s3.get(&format!("quarantine/{name}")).is_none());
    assert!(app.s3.get(&name).is_some(), "the recorded copy is kept");
    assert!(block_on(app.state.db.pending_all()).unwrap().is_empty());
}

#[test]
fn legacy_keys_still_serve_and_rebuild_replaces_them() {
    let app = spawn(Opts {
        env: vec![("OGARI_THUMBNAILS", "false".into())], // no worker: we drive it by hand
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let name = c
        .upload(
            "api/files",
            "file",
            "p.png",
            "image/png",
            &png(800, 600),
            &[],
        )
        .json()["name"]
        .as_str()
        .unwrap()
        .to_string();
    // A thumbnail from before versioned keys.
    let legacy = legacy_thumb_key(&name);
    std::fs::create_dir_all(app.data_dir.join("thumbs")).unwrap();
    std::fs::write(app.data_dir.join(&legacy), b"\xFF\xD8old").unwrap();
    block_on(app.state.db.file_set_thumb(
        name.clone(),
        Some((legacy.clone(), ogari::db::ThumbStore::Local)),
    ))
    .unwrap();
    assert_eq!(c.get(&legacy).status, 200, "legacy keys keep working");

    // backfill without --rebuild leaves it; with --rebuild it is remade and replaced.
    let st = &app.state;
    let r = block_on(ogari::services::thumbs::backfill(st, None, false, false)).unwrap();
    assert_eq!(r.made, 0);
    // Thumbnails are disabled in this instance; the rebuild must still be allowed.
    let mut cfg = (*app.state.cfg).clone();
    cfg.thumbnails = true;
    let st = ogari::services::State {
        cfg: std::sync::Arc::new(cfg),
        ..app.state.clone()
    };
    let r = block_on(ogari::services::thumbs::backfill(&st, None, true, false)).unwrap();
    assert_eq!((r.made, r.failed), (1, 0));
    let key = block_on(app.state.db.file_by_name(name.clone()))
        .unwrap()
        .unwrap()
        .thumb_key
        .unwrap();
    assert!(is_current(&key), "{key}");
    assert!(!app.data_dir.join(&legacy).exists(), "old copy deleted");
    let t = c.get(&key);
    assert_eq!(t.status, 200);
    let img = image::load_from_memory(&t.body).unwrap();
    assert_eq!((img.width(), img.height()), (360, 270));
    assert_eq!(c.get(&legacy).status, 404);
    assert!(clean(&app));
    // A second rebuild has nothing to do.
    let r = block_on(ogari::services::thumbs::backfill(&st, None, true, false)).unwrap();
    assert_eq!(r.made, 0);
}

#[test]
fn shortener_sends_no_csp_by_default() {
    let app = spawn(Opts::default());
    let r = Client::new(&app.short).get("does-not-exist");
    assert!(r.header("content-security-policy").is_none());
    assert_eq!(r.header("referrer-policy").unwrap(), "no-referrer");
    let app = spawn(Opts {
        env: vec![("OGARI_CSP", "on".into())],
        ..Opts::default()
    });
    let r = Client::new(&app.short).get("does-not-exist");
    assert!(r.header("content-security-policy").is_some());
}

/// AVIF and video thumbnails through ffmpeg (the `-ffmpeg` image variant). Skipped when
/// ffmpeg, or an AV1 encoder for the test fixture, is not installed.
#[test]
fn ffmpeg_thumbnails_for_avif_and_video() {
    let Ok(ffmpeg) = which("ffmpeg") else {
        eprintln!("ffmpeg not installed; skipping");
        return;
    };
    let dir =
        std::env::temp_dir().join(format!("ogari-ff-{}", ogari::util::random_alnum(8, false)));
    std::fs::create_dir_all(&dir).unwrap();
    let make = |out: &str, extra: &[&str]| {
        let mut args = vec![
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ];
        args.extend(extra);
        std::process::Command::new(&ffmpeg)
            .args(&args)
            .arg(dir.join(out))
            .status()
            .is_ok_and(|s| s.success())
    };
    let have_mp4 = make("clip.mp4", &["testsrc=size=640x480:rate=10:duration=2"]);
    let have_avif = make("still.avif", &["testsrc=size=800x600", "-frames:v", "1"]);
    assert!(have_mp4, "ffmpeg could not make a test MP4");

    let app = spawn(Opts {
        env: vec![("OGARI_FFMPEG_PATH", ffmpeg.clone())],
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let mut cases = vec![("clip.mp4", "video/mp4")];
    if have_avif {
        cases.push(("still.avif", "image/avif"));
    } else {
        eprintln!("no AV1 encoder in this ffmpeg; AVIF case skipped");
    }
    for (file, ct) in cases {
        let data = std::fs::read(dir.join(file)).unwrap();
        let up = c.upload("api/files", "file", file, ct, &data, &[]).json();
        let name = up["name"].as_str().unwrap().to_string();
        let key = thumb_key_of(&app, &name).unwrap_or_else(|| panic!("no thumbnail for {file}"));
        let t = c.get(&key);
        assert_eq!(t.status, 200, "{file}");
        let img = image::load_from_memory(&t.body).unwrap();
        assert_eq!((img.width(), img.height()), (360, 270), "{file}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn which(bin: &str) -> Result<String, ()> {
    std::env::var_os("PATH")
        .and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join(bin))
                .find(|p| p.is_file())
        })
        .map(|p| p.display().to_string())
        .ok_or(())
}
