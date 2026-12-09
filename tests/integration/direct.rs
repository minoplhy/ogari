// SPDX-License-Identifier: MIT
//! Direct (browser → bucket) uploads with presigned URLs. The test client plays the
//! browser: it asks OGARI for URLs, PUTs to the mock bucket itself, then completes.

use std::io::Read;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::harness::{ADMIN_PW, Client, Opts, block_on, eventually, png, spawn, thumb_key_of};

/// PUT straight to the bucket like a browser would: (status, `ETag`).
fn put(url: &str, headers: &Value, body: &[u8]) -> (u16, Option<String>) {
    let mut req = ureq::put(url);
    if let Some(h) = headers.as_object() {
        for (k, v) in h {
            req = req.set(k, v.as_str().unwrap());
        }
    }
    let r = match req.send_bytes(body) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("transport error: {e}"),
    };
    let status = r.status();
    let etag = r.header("etag").map(str::to_string);
    let mut sink = Vec::new();
    r.into_reader().read_to_end(&mut sink).unwrap();
    (status, etag)
}

fn pending(app: &super::harness::TestApp) -> usize {
    block_on(app.state.db.pending_all()).unwrap().len()
}

#[test]
fn single_put_signed_type_and_size_with_s3_thumbnails() {
    let app = spawn(Opts {
        env: vec![
            ("OGARI_THUMB_STORAGE", "s3".into()),
            ("OGARI_CSP", "on".into()),
        ],
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let me = c.get("api/me").json();
    assert_eq!(me["uploadMode"], "direct");
    assert_eq!(me["directReady"], true);

    // With OGARI_CSP=on, connect-src allows exactly the origin presigned URLs point at.
    let s3_origin = app.state.bucket.browser_origin();
    let csp = c.get("files").header("content-security-policy").unwrap();
    assert!(
        csp.contains(&format!("connect-src 'self' {s3_origin}")),
        "{csp}"
    );

    // Happy path.
    let img = png(400, 300);
    let init = c
        .post(
            "api/files/direct",
            json!({ "name": "Cat.PNG", "size": img.len(), "type": "image/png" }),
        )
        .json();
    assert!(init["multipart"].is_null());
    assert_eq!(init["headers"]["content-type"], "image/png");
    let url = init["url"].as_str().unwrap();
    assert!(url.contains("X-Amz-Signature=") && url.contains("content-length"));
    assert!(
        url.starts_with(&format!("{s3_origin}/")),
        "the CSP origin matches the presigned URL"
    );
    let (status, _) = put(url, &init["headers"], &img);
    assert_eq!(status, 200);
    let id = init["id"].as_str().unwrap();
    let done = c.post(&format!("api/files/direct/{id}/complete"), json!({}));
    assert_eq!(done.status, 200, "{}", done.text());
    let done = done.json();
    let name = done["name"].as_str().unwrap().to_string();
    assert_eq!(done["url"], format!("https://cdn.example/{name}"));
    let obj = app.s3.get(&name).unwrap();
    assert_eq!(obj.data, img);
    assert_eq!(
        obj.cache_control.as_deref(),
        Some("public, max-age=31536000, immutable")
    );
    // The worker fetched the original from the bucket to make an S3 thumbnail.
    let thumb = thumb_key_of(&app, &name).expect("thumbnail");
    assert!(eventually(|| app.s3.get(&thumb).is_some()));
    assert_eq!(done["thumbnailUrl"], format!("https://cdn.example/{thumb}"));
    assert_eq!(pending(&app), 0);
    assert_eq!(c.get("api/files").json()["total"], 1);

    // The browser cannot change the signed type or size: the bucket refuses.
    let init = c
        .post(
            "api/files/direct",
            json!({ "name": "a.txt", "size": 5, "type": "text/plain" }),
        )
        .json();
    let url = init["url"].as_str().unwrap();
    let mut evil = init["headers"].clone();
    evil["content-type"] = json!("text/html");
    assert_eq!(put(url, &evil, b"hello").0, 403);
    assert_eq!(put(url, &init["headers"], b"hello, more").0, 403);
    assert!(app.s3.presigned_refused.load(Ordering::SeqCst) >= 2);
    // Completing without an object fails cleanly and leaves nothing behind.
    let id = init["id"].as_str().unwrap();
    let r = c.post(&format!("api/files/direct/{id}/complete"), json!({}));
    assert_eq!(r.json()["error"]["code"], "upload_mismatch");
    assert_eq!(
        c.post(&format!("api/files/direct/{id}/complete"), json!({}))
            .status,
        404,
        "session is gone"
    );
    assert_eq!(pending(&app), 0);

    // Dangerous types are neutralised in what gets signed.
    let init = c
        .post(
            "api/files/direct",
            json!({ "name": "x.html", "size": 3, "type": "text/html" }),
        )
        .json();
    assert_eq!(init["headers"]["content-type"], "text/plain; charset=utf-8");
    let id = init["id"].as_str().unwrap();
    assert_eq!(c.delete(&format!("api/files/direct/{id}")).status, 200);

    // API keys (ShareX) cannot use direct uploads.
    let key = c.post("api/me/keys", json!({ "label": "k" })).json()["key"]
        .as_str()
        .unwrap()
        .to_string();
    let k = Client::with_key(&app.panel, &key);
    assert_eq!(
        k.post("api/files/direct", json!({ "name": "a", "size": 1 }))
            .json()["error"]["code"],
        "session_required"
    );
}

#[test]
fn multipart_parts_etags_abort_and_recovery() {
    let app = spawn(Opts::default()); // threshold and part size: 5 MiB
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let mib = 1024 * 1024;
    let big: Vec<u8> = (0..(11 * mib) as u32).map(|i| (i % 253) as u8).collect();

    let start = |c: &Client| {
        c.post(
            "api/files/direct",
            json!({ "name": "big.bin", "size": big.len(), "type": "application/octet-stream" }),
        )
        .json()
    };
    let upload_parts = |init: &Value| -> Vec<Value> {
        let part = init["multipart"]["partSize"].as_u64().unwrap() as usize;
        init["multipart"]["urls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| {
                let n = u["n"].as_u64().unwrap() as usize;
                let chunk = &big[(n - 1) * part..(n * part).min(big.len())];
                let (status, etag) = put(u["url"].as_str().unwrap(), &json!({}), chunk);
                assert_eq!(status, 200);
                json!({ "n": n, "etag": etag.unwrap() })
            })
            .collect()
    };

    // A wrong ETag: the bucket refuses to complete, and the upload is aborted.
    let init = start(&c);
    assert_eq!(init["multipart"]["parts"], 3);
    assert_eq!(init["multipart"]["urls"].as_array().unwrap().len(), 3);
    let id = init["id"].as_str().unwrap().to_string();
    let mut parts = upload_parts(&init);
    parts[1]["etag"] = json!("\"forged\"");
    let r = c.post(
        &format!("api/files/direct/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!(r.json()["error"]["code"], "upload_incomplete");
    assert_eq!(app.s3.open_uploads(), 0);
    assert_eq!(
        app.s3
            .get(init["name"].as_str().unwrap())
            .map(|o| o.data.len()),
        None
    );
    assert_eq!(pending(&app), 0);

    // Missing parts keep the session; the client can fetch URLs again and finish.
    let init = start(&c);
    let id = init["id"].as_str().unwrap().to_string();
    let parts = upload_parts(&init);
    let r = c.post(
        &format!("api/files/direct/{id}/complete"),
        json!({ "parts": [parts[0].clone()] }),
    );
    assert_eq!(r.json()["error"]["code"], "upload_incomplete");
    let more = c
        .post(
            &format!("api/files/direct/{id}/parts"),
            json!({ "parts": [2] }),
        )
        .json();
    assert_eq!(more["urls"][0]["n"], 2);
    assert_eq!(
        c.post(
            &format!("api/files/direct/{id}/parts"),
            json!({ "parts": [9] })
        )
        .json()["error"]["code"],
        "bad_part"
    );
    let r = c.post(
        &format!("api/files/direct/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!(r.status, 200, "{}", r.text());
    let name = r.json()["name"].as_str().unwrap().to_string();
    assert_eq!(app.s3.get(&name).unwrap().data, big);
    assert_eq!(app.s3.open_uploads(), 0);
    assert_eq!(pending(&app), 0);

    // Abort: the multipart upload is aborted at once.
    let init = start(&c);
    assert_eq!(app.s3.open_uploads(), 1);
    let id = init["id"].as_str().unwrap();
    assert_eq!(c.delete(&format!("api/files/direct/{id}")).status, 200);
    assert_eq!(app.s3.open_uploads(), 0);
    assert_eq!(pending(&app), 0);

    // A restart in the middle: startup recovery aborts the upload from pending_ops.
    let init = start(&c);
    upload_parts(&init);
    assert_eq!(app.s3.open_uploads(), 1);
    assert_eq!(pending(&app), 1);
    block_on(ogari::services::uploads::recover_pending(&app.state)).unwrap();
    assert_eq!(app.s3.open_uploads(), 0);
    assert_eq!(pending(&app), 0);
}

#[test]
fn quota_reservations_proxy_mode_and_cors_check() {
    let app = spawn(Opts::default());
    let admin = Client::new(&app.panel);
    admin.login("admin", ADMIN_PW);
    let r = admin.post(
        "api/admin/users",
        json!({ "username": "dee", "quota": 1_048_576 }),
    );
    let temp = r.json()["tempPassword"].as_str().unwrap().to_string();
    let dee = Client::new(&app.panel);
    dee.login("dee", &temp);
    dee.post(
        "api/me/password",
        json!({ "current": temp, "new": "dee-password-123" }),
    );
    let init = |size: usize| dee.post("api/files/direct", json!({ "name": "f.bin", "size": size }));
    assert_eq!(
        init(2 * 1024 * 1024).json()["error"]["code"],
        "quota_exceeded"
    );
    let first = init(600_000).json();
    assert!(first["id"].is_string());
    assert_eq!(
        init(600_000).json()["error"]["code"],
        "quota_exceeded",
        "the first upload's reservation counts"
    );
    let id = first["id"].as_str().unwrap();
    dee.delete(&format!("api/files/direct/{id}"));
    assert!(init(600_000).json()["id"].is_string());

    // CORS self-check: fine by default, reported when the bucket refuses.
    let st = admin.post("api/admin/storage/check", json!({})).json();
    assert!(st["uploads"]["corsProblem"].is_null(), "{st}");
    app.s3.deny_cors.store(true, Ordering::SeqCst);
    let st = admin.post("api/admin/storage/check", json!({})).json();
    assert!(
        st["uploads"]["corsProblem"]
            .as_str()
            .unwrap()
            .contains("does not allow"),
        "{st}"
    );
    assert_eq!(admin.get("api/me").json()["directReady"], false);

    // Proxy mode: no direct uploads, the classic path still works.
    let app = spawn(Opts {
        env: vec![
            ("OGARI_UPLOAD_MODE", "proxy".into()),
            ("OGARI_CSP", "default-src 'self'; img-src *".into()),
        ],
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    assert_eq!(c.get("api/me").json()["uploadMode"], "proxy");
    assert_eq!(
        c.post("api/files/direct", json!({ "name": "a", "size": 1 }))
            .json()["error"]["code"],
        "direct_disabled"
    );
    assert_eq!(
        c.get("files").header("content-security-policy").unwrap(),
        "default-src 'self'; img-src *",
        "a custom policy is passed through verbatim"
    );
    let r = c.upload("api/files", "file", "a.txt", "text/plain", b"hi", &[]);
    assert_eq!(r.status, 200);
}
