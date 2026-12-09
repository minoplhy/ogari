// SPDX-License-Identifier: MIT
//! chibisafe v6 and chhoto-url imports against synthetic source databases.

use std::path::Path;

use rusqlite::Connection;

use super::harness::{Client, Opts, block_on, spawn};

/// A synthetic chibisafe v6 database with the real v6 schema shape.
fn make_v6(path: &Path) {
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        r#"
        CREATE TABLE users (id INTEGER PRIMARY KEY, uuid TEXT, username TEXT, password TEXT, enabled BOOLEAN,
            storageQuota TEXT NOT NULL DEFAULT '0', apiKey TEXT, createdAt DATETIME);
        CREATE TABLE roles (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE _rolesTousers (A INTEGER, B INTEGER);
        CREATE TABLE files (id INTEGER PRIMARY KEY, uuid TEXT, userId INTEGER, name TEXT, original TEXT, type TEXT,
            size TEXT, hash TEXT, ip TEXT, isS3 BOOLEAN, isWatched BOOLEAN, createdAt DATETIME, quarantine BOOLEAN);
        CREATE TABLE albums (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE snippets (id INTEGER PRIMARY KEY, name TEXT);
        INSERT INTO roles VALUES (1,'owner'),(2,'admin'),(3,'user');
        INSERT INTO users VALUES
          (1,'u-1','owner1','$2a$10$x',1,'0','OWNERKEY0000000000000000000000000000000000000000000000000000000',1706000000000),
          (2,'u-2','helper',  '$2a$10$x',1,'10737418240',NULL,'2024-01-02 03:04:05'),
          (3,'u-3','plain',   '$2a$10$x',0,'0','PLAINKEY0000000000000000000000000000000000000000000000000000000',1706000000000);
        INSERT INTO _rolesTousers VALUES (1,1),(2,2),(3,3);
        INSERT INTO files VALUES
          (1,'f1',1,'AbCdEf.png','cat.png','image/png','4','h','ip',1,0,1706000000000,0),
          (2,'f2',2,'GhIjKl.jpg','dog.jpg','image/jpeg','4','h','ip',1,0,1706000000000,0),
          (3,'f3',3,'MnOpQr.txt','gone.txt','text/plain','4','h','ip',1,0,1706000000000,0),
          (4,'f4',3,'LocalF.bin','local.bin','application/octet-stream','5','h','ip',0,0,1706000000000,0),
          (5,'f5',1,'QuArAn.jpg','bad.jpg','image/jpeg','4','h','ip',1,0,1706000000000,1),
          (6,'f6',99,'OrPhAn.gif','orphan.gif','image/gif','4','h','ip',1,0,1706000000000,0),
          (7,'f7',1,'HtMlPg.html','page.html','text/html','4','h','ip',1,0,1706000000000,0);
        INSERT INTO albums VALUES (1,'a'),(2,'b');
        INSERT INTO snippets VALUES (1,'s');
        "#,
    )
    .unwrap();
}

#[test]
fn v6_import_is_complete_safe_and_idempotent() {
    let app = spawn(Opts {
        env: vec![("OGARI_THUMBNAILS", "false".into())],
        ..Opts::default()
    });
    for k in ["AbCdEf.png", "GhIjKl.jpg", "OrPhAn.gif", "HtMlPg.html"] {
        app.s3.put(k, b"data", "application/octet-stream");
    }
    app.s3.put("quarantine/QuArAn.jpg", b"evil", "image/jpeg");
    let src = app.data_dir.join("v6.sqlite");
    make_v6(&src);
    let uploads = app.data_dir.join("v6-uploads");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::write(uploads.join("LocalF.bin"), b"local").unwrap();
    let before = std::fs::read(&src).unwrap();

    let run = |dry: bool| {
        let opts = ogari::import::v6::Options {
            uploads_dir: Some(uploads.clone()),
            fix_content_types: true,
            dry_run: dry,
            ..Default::default()
        };
        block_on(ogari::import::v6::import(&app.state, &src, &opts)).unwrap()
    };

    // Dry run: reports, writes nothing.
    let dry = run(true);
    assert_eq!(dry.users_created.len(), 3);
    assert_eq!(block_on(app.state.db.user_count()).unwrap(), 1);
    assert!(app.s3.get("LocalF.bin").is_none());

    let rep = run(false);
    let text = ogari::import::v6::render(&rep, false);
    assert_eq!(rep.users_created.len(), 3, "{text}");
    assert_eq!(rep.api_keys_imported, 2);
    assert_eq!(rep.files_imported, 5, "{text}"); // png, jpg, local, orphan, html
    assert_eq!(rep.files_uploaded_from_disk, 1);
    assert_eq!(rep.files_missing, vec!["MnOpQr.txt".to_string()]);
    assert_eq!(rep.quarantined_imported, 1);
    assert_eq!(rep.orphans_reassigned, 1);
    assert_eq!(rep.content_types_fixed, 1);
    assert!(
        text.contains("albums: 2") && text.contains("snippets: 1"),
        "{text}"
    );
    assert_eq!(
        std::fs::read(&src).unwrap(),
        before,
        "source database must not be modified"
    );

    // Roles, flags, quotas carried over.
    let db = &app.state.db;
    let owner = block_on(db.user_by_name("owner1".into())).unwrap().unwrap();
    let helper = block_on(db.user_by_name("helper".into())).unwrap().unwrap();
    let plain = block_on(db.user_by_name("plain".into())).unwrap().unwrap();
    assert!(owner.is_admin && helper.is_admin && !plain.is_admin);
    assert!(!plain.enabled);
    assert_eq!(helper.quota_bytes, Some(10_737_418_240));
    assert!(owner.must_change_password);
    let orphan = block_on(db.file_by_name("OrPhAn.gif".into()))
        .unwrap()
        .unwrap();
    assert_eq!(orphan.user_id, owner.id, "orphans go to the v6 owner");
    let q = block_on(db.file_by_name("QuArAn.jpg".into()))
        .unwrap()
        .unwrap();
    assert!(q.quarantined && q.object_key == "quarantine/QuArAn.jpg");
    assert_eq!(
        app.s3.get("HtMlPg.html").unwrap().content_type,
        "text/plain; charset=utf-8"
    );
    assert_eq!(app.s3.get("LocalF.bin").unwrap().data, b"local");

    // Old ShareX config (v6 key → /api/upload) keeps working; legacy links redirect.
    let k = Client::with_key(
        &app.panel,
        "OWNERKEY0000000000000000000000000000000000000000000000000000000",
    );
    let r = k.upload("api/upload", "file", "new.txt", "text/plain", b"hello", &[]);
    assert_eq!(r.status, 200, "{}", r.text());
    let c = Client::new(&app.panel);
    assert_eq!(
        c.get("AbCdEf.png").header("location").unwrap(),
        "https://cdn.example/AbCdEf.png"
    );
    assert_eq!(
        c.get("QuArAn.jpg").status,
        404,
        "quarantined files are not redirected"
    );
    // Disabled user's key does not work.
    let pk = Client::with_key(
        &app.panel,
        "PLAINKEY0000000000000000000000000000000000000000000000000000000",
    );
    assert_eq!(pk.get("api/files").status, 401);

    // Second run: nothing new.
    let again = run(false);
    assert_eq!(again.users_created.len(), 0);
    assert_eq!(again.users_existing.len(), 3);
    assert_eq!(again.files_existing, 6);
    assert_eq!(again.api_keys_imported, 0);
}

#[test]
fn chhoto_import_keeps_slugs_and_hits() {
    let app = spawn(Opts::default());
    let src = app.data_dir.join("urls.sqlite");
    let c = Connection::open(&src).unwrap();
    c.execute_batch(
        "CREATE TABLE urls (id INTEGER PRIMARY KEY AUTOINCREMENT, long_url TEXT NOT NULL, short_url TEXT NOT NULL, hits INTEGER NOT NULL);
         CREATE TABLE api (id INTEGER PRIMARY KEY CHECK (id = 0), api_key TEXT NOT NULL);
         INSERT INTO urls (long_url, short_url, hits) VALUES
           ('https://example.com/a', 'Old_Link', 42),
           ('https://example.com/b', 'calm-otter', 7),
           ('javascript:alert(\"http://x\")', 'xss', 1),
           ('https://example.com/c', 'bad/slug', 0);",
    )
    .unwrap();
    drop(c);

    let rep = block_on(ogari::import::chhoto::import(
        &app.state, &src, "admin", false,
    ))
    .unwrap();
    assert_eq!(rep.imported, 2);
    assert_eq!(rep.skipped.len(), 2);
    let again = block_on(ogari::import::chhoto::import(
        &app.state, &src, "admin", false,
    ))
    .unwrap();
    assert_eq!((again.imported, again.duplicates.len()), (0, 2));

    let short = Client::new(&app.short);
    let r = short.get("Old_Link");
    assert_eq!(r.status, 308);
    assert_eq!(r.header("location").unwrap(), "https://example.com/a");
    let l = block_on(app.state.db.link_by_slug("Old_Link".into()))
        .unwrap()
        .unwrap();
    assert_eq!(l.hits, 43);
    assert_eq!(l.source, "chhoto");
    assert_eq!(
        short.get("old_link").status,
        404,
        "slugs stay case-sensitive"
    );
}
