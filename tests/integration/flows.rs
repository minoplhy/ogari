// SPDX-License-Identifier: MIT
//! Core flows on the default layout: panel and shortener on two ports, root mounts.

use serde_json::json;

use super::harness::{ADMIN_PW, Client, Opts, eventually, png, spawn, thumb_key_of};

#[test]
fn auth_csrf_and_uploads() {
    let app = spawn(Opts::default());
    let c = Client::new(&app.panel);

    assert_eq!(c.get("api/health").json()["status"], "ok");
    assert_eq!(c.get("api/files").status, 401);
    assert_eq!(c.login("admin", "wrong-password").status, 401);
    let r = c.login("admin", ADMIN_PW);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["mustChangePassword"], false);
    let cookie = r.set_cookies().join(" ");
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax") && cookie.contains("Path=/"),
        "{cookie}"
    );

    // CSRF: a session request without the token is refused, a foreign Origin too.
    let csrf = c.csrf.lock().unwrap().take();
    assert_eq!(
        c.upload("api/files", "file", "a.txt", "text/plain", b"hi", &[])
            .json()["error"]["code"],
        "csrf"
    );
    *c.csrf.lock().unwrap() = csrf.clone();
    let foreign = c.upload(
        "api/files",
        "file",
        "a.txt",
        "text/plain",
        b"hi",
        &[("origin", "https://evil.example".into())],
    );
    assert_eq!(foreign.status, 403);

    // Upload: object lands in the bucket with immutable caching and the CDN URL comes back.
    let r = c.upload(
        "api/files",
        "file",
        "Holiday Photo.PNG",
        "image/png",
        &png(640, 480),
        &[],
    );
    assert_eq!(r.status, 200, "{}", r.text());
    let up = r.json();
    let name = up["name"].as_str().unwrap().to_string();
    assert!(name.ends_with(".png") && name.len() == 16, "{name}");
    assert_eq!(up["url"], format!("https://cdn.example/{name}"));
    let obj = app.s3.get(&name).unwrap();
    assert_eq!(obj.content_type, "image/png");
    assert_eq!(
        obj.cache_control.as_deref(),
        Some("public, max-age=31536000, immutable")
    );

    // Thumbnail is generated in the background, stored locally by default and served
    // by the panel (not the bucket).
    let thumb = thumb_key_of(&app, &name).expect("thumbnail not created");
    assert!(
        ogari::domain::thumb::is_current(&thumb),
        "fresh versioned key: {thumb}"
    );
    let local = app.data_dir.join(&thumb);
    assert!(eventually(|| local.exists()), "thumbnail not written");
    assert!(
        app.s3.get(&thumb).is_none(),
        "local storage keeps the bucket clean"
    );
    assert!(eventually(|| {
        c.get("api/files").json()["items"][0]["thumbnailUrl"]
            == format!("{}/{thumb}", app.panel).as_str()
    }));
    let t = c.get(&thumb);
    assert_eq!(t.status, 200);
    assert_eq!(t.header("content-type").unwrap(), "image/jpeg");
    assert_eq!(&t.body[..2], &[0xFF, 0xD8]);
    assert!(t.header("cache-control").unwrap().contains("immutable"));
    // Only recorded thumbnails are served, and odd names never reach the filesystem.
    let legacy = ogari::domain::thumb::legacy_thumb_key(&name);
    for bad in [
        legacy.as_str(), // not the recorded key
        "thumbs/nope.png.jpg",
        "thumbs/..%2Fogari.db",
        "thumbs/.tmp-x.jpg",
    ] {
        assert_eq!(c.get(bad).status, 404, "{bad}");
    }

    // Dangerous types are neutralized.
    let r = c
        .upload(
            "api/files",
            "file",
            "x.html",
            "text/html",
            b"<script>alert(1)</script>",
            &[],
        )
        .json();
    let html_name = r["name"].as_str().unwrap();
    assert_eq!(
        app.s3.get(html_name).unwrap().content_type,
        "text/plain; charset=utf-8"
    );
    assert!(r["thumbnailUrl"].is_null());

    // Multipart above the threshold (5 MiB in tests).
    let big: Vec<u8> = (0..6 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let r = c.upload(
        "api/files",
        "file",
        "big.bin",
        "application/octet-stream",
        &big,
        &[],
    );
    assert_eq!(r.status, 200, "{}", r.text());
    let big_name = r.json()["name"].as_str().unwrap().to_string();
    assert_eq!(app.s3.get(&big_name).unwrap().data, big);

    // Legacy chibisafe link on the panel domain → 301 to the CDN; unknown → 404.
    let r = c.get(&name);
    assert_eq!(r.status, 301);
    assert_eq!(
        r.header("location").unwrap(),
        format!("https://cdn.example/{name}")
    );
    assert_eq!(c.get("nope.png").status, 404);

    // Search and listing.
    let l = c.get("api/files?q=holiday").json();
    assert_eq!(l["total"], 1);
    assert_eq!(c.get("api/files").json()["total"], 3);

    // Security headers: no CSP by default (OGARI_CSP is opt-in), the rest always.
    let page = c.get("files");
    assert!(page.header("content-security-policy").is_none());
    assert_eq!(page.header("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(page.header("x-frame-options").unwrap(), "DENY");
    assert!(page.text().contains("<base href=\"/\">"));
    assert_eq!(c.get("static/js/boot.js").status, 200);
    // Pages load assets from static/<version>/…, which is cached as immutable; the
    // modules' relative imports inherit the version.
    let html = page.text();
    let at = html.find("static/").unwrap() + "static/".len();
    let entry = c.get(&format!(
        "static/{}/js/pages/files/main.js",
        &html[at..at + 12]
    ));
    assert_eq!(entry.status, 200);
    assert!(entry.header("cache-control").unwrap().contains("immutable"));
    assert!(html.contains("<title>Files - OGARI</title>"));

    // Bulk delete removes objects and thumbnails.
    let r = c
        .post(
            "api/files/delete",
            json!({ "names": [name.clone(), "missing.txt"] }),
        )
        .json();
    assert_eq!(r["deleted"][0], name.as_str());
    assert_eq!(r["failed"][0]["error"], "not_found");
    assert!(app.s3.get(&name).is_none());
    assert!(!local.exists(), "local thumbnail removed with the file");
    assert_eq!(c.get(&thumb).status, 404);
}

#[test]
fn quotas_keys_v6_compat_and_delete_links() {
    let app = spawn(Opts::default());
    let admin = Client::new(&app.panel);
    admin.login("admin", ADMIN_PW);

    // Admin creates a user with a 1 MiB quota; temp password must be changed first.
    let r = admin.post(
        "api/admin/users",
        json!({ "username": "bob", "quota": 1_048_576 }),
    );
    assert_eq!(r.status, 201, "{}", r.text());
    let temp = r.json()["tempPassword"].as_str().unwrap().to_string();
    assert_eq!(
        admin
            .post("api/admin/users", json!({ "username": "BOB" }))
            .status,
        409
    );

    let bob = Client::new(&app.panel);
    assert_eq!(bob.login("bob", &temp).json()["mustChangePassword"], true);
    assert_eq!(
        bob.get("api/files").json()["error"]["code"],
        "password_change_required"
    );
    assert_eq!(bob.get("api/me").status, 200);
    assert_eq!(
        bob.post(
            "api/me/password",
            json!({ "current": temp, "new": "short" })
        )
        .status,
        400
    );
    assert_eq!(
        bob.post(
            "api/me/password",
            json!({ "current": "wrong", "new": "bob-new-password" })
        )
        .status,
        403
    );
    assert_eq!(
        bob.post(
            "api/me/password",
            json!({ "current": temp, "new": "bob-new-password" })
        )
        .status,
        200
    );
    assert_eq!(bob.get("api/files").status, 200);

    // Quota: 2 MiB does not fit into 1 MiB; 100 KiB does.
    let r = bob.upload(
        "api/files",
        "file",
        "big.bin",
        "application/octet-stream",
        &vec![1u8; 2 << 20],
        &[],
    );
    assert_eq!(r.json()["error"]["code"], "quota_exceeded");
    assert_eq!(
        bob.upload(
            "api/files",
            "file",
            "s.bin",
            "application/octet-stream",
            &vec![1u8; 100 << 10],
            &[]
        )
        .status,
        200
    );
    assert_eq!(bob.get("api/me").json()["quota"]["used"], 100 << 10);

    // API keys work without CSRF; ShareX config embeds a fresh key.
    let key = bob.post("api/me/keys", json!({ "label": "script" })).json()["key"]
        .as_str()
        .unwrap()
        .to_string();
    let k = Client::with_key(&app.panel, &key);
    assert_eq!(
        k.upload("api/files", "file", "k.txt", "text/plain", b"via key", &[])
            .status,
        200
    );
    let sx = bob.post("api/me/sharex", json!({ "kind": "files" })).json();
    assert_eq!(
        sx["config"]["RequestURL"],
        format!("{}/api/files", app.panel)
    );
    assert!(
        sx["config"]["Headers"]["x-api-key"]
            .as_str()
            .unwrap()
            .starts_with("og_")
    );
    assert_eq!(
        Client::with_key(&app.panel, "og_bogus")
            .get("api/files")
            .status,
        401
    );

    // chibisafe v6 compatible upload.
    let r = k.upload(
        "api/upload",
        "file",
        "old.jpg",
        "image/jpeg",
        b"\xff\xd8not-really",
        &[],
    );
    assert_eq!(r.status, 200, "{}", r.text());
    let v6 = r.json();
    assert_eq!(v6["uuid"].as_str().unwrap().len(), 36);
    assert_eq!(v6["url"], v6["publicUrl"]);
    let chunked = k.upload(
        "api/upload",
        "file",
        "c.jpg",
        "image/jpeg",
        b"x",
        &[("chibi-chunk-number", "0".into())],
    );
    assert_eq!(chunked.json()["error"]["code"], "unsupported_v6_mode");
    assert_eq!(
        k.post("api/upload/process", json!({ "identifier": "x" }))
            .json()["error"]["code"],
        "unsupported_v6_mode"
    );

    // Deletion link: page, info, delete, then gone.
    let up = k
        .upload("api/files", "file", "del.txt", "text/plain", b"bye", &[])
        .json();
    let del = up["deletionUrl"].as_str().unwrap().to_string();
    let anon = Client::new(&app.panel);
    assert_eq!(anon.get(&del).status, 200);
    assert_eq!(
        anon.get(&format!("{del}/info")).json()["original"],
        "del.txt"
    );
    assert_eq!(anon.request("POST", &del, &[], None).status, 200);
    assert!(app.s3.get(up["name"].as_str().unwrap()).is_none());
    assert_eq!(anon.request("POST", &del, &[], None).status, 404);

    // Users cannot delete other users' files; admins can.
    let other = admin
        .upload("api/files", "file", "adm.txt", "text/plain", b"a", &[])
        .json();
    let oname = other["name"].as_str().unwrap();
    assert_eq!(bob.delete(&format!("api/files/{oname}")).status, 404);
    assert_eq!(admin.get("api/files?all=1").json()["total"], 4);
    assert_eq!(bob.get("api/files?all=1").status, 403);

    // Admin: cannot lock themselves out; can disable bob (sessions end).
    let me_id = admin.get("api/me").json()["user"]["id"].as_i64().unwrap();
    assert_eq!(
        admin
            .json(
                "PATCH",
                &format!("api/admin/users/{me_id}"),
                json!({ "isAdmin": false })
            )
            .status,
        409
    );
    let users = admin.get("api/admin/users").json();
    let bob_id = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "bob")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        admin
            .json(
                "PATCH",
                &format!("api/admin/users/{bob_id}"),
                json!({ "enabled": false, "quota": null })
            )
            .status,
        200
    );
    assert_eq!(bob.get("api/files").status, 401);
    assert_eq!(
        k.get("api/files").status,
        401,
        "disabled user's API key stops working"
    );
}

#[test]
fn short_links_on_their_own_port() {
    let app = spawn(Opts::default());
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let short = Client::new(&app.short);

    let r = c.post(
        "api/links",
        json!({ "url": "https://example.com/page?x=1", "slug": "my-link" }),
    );
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json()["shortUrl"], format!("{}/my-link", app.short));
    assert_eq!(
        c.post(
            "api/links",
            json!({ "url": "https://example.com", "slug": "my-link" })
        )
        .json()["error"]["code"],
        "slug_taken"
    );
    assert_eq!(
        c.post(
            "api/links",
            json!({ "url": "javascript:alert('http://x')" })
        )
        .status,
        400
    );
    assert_eq!(
        c.post(
            "api/links",
            json!({ "url": "https://example.com", "slug": "api" })
        )
        .status,
        400
    );
    let generated = c
        .post("api/links", json!({ "url": "https://example.org" }))
        .json();
    assert!(
        generated["slug"].as_str().unwrap().contains('-'),
        "readable slug: {generated}"
    );

    let r = short.get("my-link");
    assert_eq!(r.status, 308);
    assert_eq!(
        r.header("location").unwrap(),
        "https://example.com/page?x=1"
    );
    assert_eq!(r.header("referrer-policy").unwrap(), "no-referrer");
    assert!(short.get("my-link").header("set-cookie").is_none());
    assert_eq!(c.get("api/links?q=my-link").json()["items"][0]["hits"], 2);

    assert_eq!(
        c.json(
            "PATCH",
            "api/links/my-link",
            json!({ "url": "https://changed.example/" })
        )
        .status,
        200
    );
    assert_eq!(
        short.get("my-link").header("location").unwrap(),
        "https://changed.example/"
    );

    // Port separation: the shortener knows nothing about the panel and vice versa.
    assert_eq!(short.get("api/health").status, 404);
    assert_eq!(short.get("login").status, 404);
    assert_eq!(short.get("static/js/boot.js").status, 404);
    assert_eq!(short.get("").status, 200);
    assert_eq!(c.get("my-link").status, 404);

    assert_eq!(c.delete("api/links/my-link").status, 200);
    assert_eq!(short.get("my-link").status, 404);
}
