// SPDX-License-Identifier: MIT
//! Sub-path mounts: dashboard under `/ogaripanel`, shortener under `/cd`, both on one
//! port (merged mode) and on two ports.

use serde_json::json;

use super::harness::{ADMIN_PW, Client, Opts, spawn};

fn check_panel_under_subpath(app: &super::harness::TestApp) {
    let root = app.panel.trim_end_matches("/ogaripanel").to_string();
    let raw = Client::new(&root);

    // Trailing-slash redirect and <base href>.
    let r = raw.get("ogaripanel");
    assert_eq!(r.status, 308);
    assert_eq!(r.header("location").unwrap(), "/ogaripanel/");
    let page = raw.get("ogaripanel/files");
    assert_eq!(page.status, 200);
    assert!(page.text().contains("<base href=\"/ogaripanel/\">"));
    assert_eq!(raw.get("ogaripanel/static/js/boot.js").status, 200);
    assert_eq!(
        raw.get("static/js/boot.js").status,
        404,
        "nothing is served from the root"
    );

    let c = Client::new(&app.panel);
    let r = c.login("admin", ADMIN_PW);
    assert_eq!(r.status, 200);
    assert!(
        r.set_cookies()
            .iter()
            .any(|s| s.contains("Path=/ogaripanel/")),
        "{:?}",
        r.set_cookies()
    );
    let up = c
        .upload("api/files", "file", "a.txt", "text/plain", b"x", &[])
        .json();
    assert!(
        up["deletionUrl"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}/delete/", app.panel))
    );
    let sx = c.post("api/me/sharex", json!({ "kind": "links" })).json();
    assert_eq!(
        sx["config"]["RequestURL"],
        format!("{}/api/links", app.panel)
    );

    let l = c
        .post(
            "api/links",
            json!({ "url": "https://example.com/x", "slug": "sub" }),
        )
        .json();
    assert_eq!(l["shortUrl"], format!("{}/sub", app.short));
    let s = Client::new(&app.short);
    let r = s.get("sub");
    assert_eq!(r.status, 308);
    assert_eq!(r.header("location").unwrap(), "https://example.com/x");
}

#[test]
fn merged_single_port() {
    let app = spawn(Opts {
        base_path: "/ogaripanel",
        short_path: "/cd",
        merged: true,
        ..Opts::default()
    });
    check_panel_under_subpath(&app);
}

#[test]
fn two_ports_with_subpaths() {
    let app = spawn(Opts {
        base_path: "/ogaripanel",
        short_path: "/cd",
        ..Opts::default()
    });
    check_panel_under_subpath(&app);
    // the short port serves nothing outside /cd
    let short_root = app.short.trim_end_matches("/cd").to_string();
    assert_eq!(Client::new(&short_root).get("sub").status, 404);
}
