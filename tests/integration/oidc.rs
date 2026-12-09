// SPDX-License-Identifier: MIT
//! OpenID Connect: linking, linked-only login, state handling, issuer checks and the
//! "last login method" rule.

use super::harness::{ADMIN_PW, Client, Opts, Resp, block_on, spawn};

/// Follow provider redirects by hand: OGARI → provider authorize → OGARI callback.
fn follow_to_callback(c: &Client, start: &Resp) -> (String, Resp) {
    assert!(
        matches!(start.status, 200 | 302),
        "start: {} {}",
        start.status,
        start.text()
    );
    let authorize = start
        .header("location")
        .or_else(|| start.json()["redirect"].as_str().map(str::to_string))
        .expect("redirect to provider");
    let at_provider = c.get(&authorize);
    assert_eq!(at_provider.status, 302, "{}", at_provider.text());
    let callback = at_provider.header("location").unwrap();
    let done = c.get(&callback);
    (callback, done)
}

#[test]
fn link_then_login_and_state_rules() {
    let app = spawn(Opts {
        oidc: true,
        ..Opts::default()
    });
    let oidc = app.oidc.clone().unwrap();

    let providers = Client::new(&app.panel).get("api/auth/providers").json();
    assert_eq!(providers["providers"].as_array().unwrap().len(), 3);

    // Unlinked identity cannot log in, and no user is created.
    let anon = Client::new(&app.panel);
    let start = anon.get("auth/mock/login");
    assert!(anon.has_cookie("ogari-oidc"));
    let (_, done) = follow_to_callback(&anon, &start);
    assert_eq!(done.status, 302);
    assert!(
        done.header("location")
            .unwrap()
            .ends_with("login?error=not_linked"),
        "{:?}",
        done.header("location")
    );
    assert_eq!(block_on(app.state.db.user_count()).unwrap(), 1);

    // Admin links the identity from the account page.
    let admin = Client::new(&app.panel);
    admin.login("admin", ADMIN_PW);
    let start = admin.post("api/auth/oidc/mock/link", serde_json::json!({}));
    assert_eq!(start.status, 200, "{}", start.text());
    let (_, done) = follow_to_callback(&admin, &start);
    assert!(
        done.header("location")
            .unwrap()
            .ends_with("account?linked=mock"),
        "{:?}",
        done.header("location")
    );
    let ids = admin.get("api/me/identities").json();
    assert_eq!(ids["identities"][0]["display_name"], "alice-sub-name");

    // Now the same provider account logs in as admin.
    let fresh = Client::new(&app.panel);
    let start = fresh.get("auth/mock/login");
    let (callback, done) = follow_to_callback(&fresh, &start);
    assert!(
        done.header("location").unwrap().ends_with("/files"),
        "{:?}",
        done.header("location")
    );
    fresh.refresh_csrf();
    assert_eq!(fresh.get("api/me").json()["user"]["username"], "admin");

    // Replaying the callback fails (single-use state).
    let replay = fresh.get(&callback);
    assert!(
        replay
            .header("location")
            .unwrap()
            .contains("error=invalid_state")
    );

    // A callback without the browser-bound state cookie fails.
    let other = Client::new(&app.panel);
    let start = other.get("auth/mock/login");
    let authorize = start.header("location").unwrap();
    let cb = other.get(&authorize).header("location").unwrap();
    let thief = Client::new(&app.panel);
    let r = thief.get(&cb);
    assert!(
        r.header("location")
            .unwrap()
            .contains("error=invalid_state")
    );

    // Linking the same identity to a second user is refused.
    let (_, temp) = block_on(ogari::services::auth::create_user(
        &app.state.db,
        "carol",
        false,
        None,
    ))
    .unwrap();
    let carol = Client::new(&app.panel);
    carol.login("carol", &temp);
    carol.post(
        "api/me/password",
        serde_json::json!({ "current": temp, "new": "carol-password-1" }),
    );
    let start = carol.post("api/auth/oidc/mock/link", serde_json::json!({}));
    let (_, done) = follow_to_callback(&carol, &start);
    assert!(
        done.header("location")
            .unwrap()
            .contains("account?error=already_linked")
    );

    // Issuer mismatch in discovery → provider unavailable, nothing else happens.
    let bad = Client::new(&app.panel).get("auth/bad/login");
    assert!(
        bad.header("location")
            .unwrap()
            .contains("login?error=provider_unavailable")
    );

    // The admin still has a password, so unlinking is allowed.
    let iid = ids["identities"][0]["id"].as_i64().unwrap();
    assert_eq!(
        admin.delete(&format!("api/me/identities/{iid}")).status,
        200
    );
    oidc.next_sub.lock().unwrap().clear();
}

#[test]
fn password_login_can_be_disabled() {
    let app = spawn(Opts {
        oidc: true,
        env: vec![("OGARI_DISABLE_PASSWORD_LOGIN", "true".into())],
        ..Opts::default()
    });
    let admin = block_on(app.state.db.user_by_name("admin".into()))
        .unwrap()
        .unwrap();
    block_on(app.state.db.identity_create(ogari::db::NewIdentity {
        user_id: admin.id,
        provider: "mock".into(),
        issuer: app.state.cfg.oidc[0].issuer.clone(),
        subject: "alice-sub".into(),
        display_name: "alice".into(),
    }))
    .unwrap();
    let key = block_on(ogari::services::auth::issue_api_key(
        &app.state.db,
        admin.id,
        "k",
    ))
    .unwrap();

    let c = Client::new(&app.panel);
    assert_eq!(
        c.login("admin", ADMIN_PW).json()["error"]["code"],
        "password_login_disabled"
    );
    assert_eq!(c.get("api/auth/providers").json()["passwordLogin"], false);
    assert_eq!(
        Client::with_key(&app.panel, &key).get("api/files").status,
        200,
        "API keys keep working"
    );

    let start = c.get("auth/mock/login");
    let (_, done) = follow_to_callback(&c, &start);
    assert!(done.header("location").unwrap().ends_with("/files"));
    c.refresh_csrf();
    let ids = c.get("api/me/identities").json();
    let iid = ids["identities"][0]["id"].as_i64().unwrap();
    assert_eq!(
        c.delete(&format!("api/me/identities/{iid}")).json()["error"]["code"],
        "last_login_method"
    );
}

/// A Gitea under a sub-path that publishes root-relative discovery URLs still works:
/// they are resolved against the issuer's own host, and the issuer check still applies.
#[test]
fn relative_discovery_urls_are_resolved() {
    let app = spawn(Opts {
        oidc: true,
        ..Opts::default()
    });
    let admin = Client::new(&app.panel);
    admin.login("admin", ADMIN_PW);
    let start = admin.post("api/auth/oidc/gitea/link", serde_json::json!({}));
    assert_eq!(start.status, 200, "{}", start.text());
    let (_, done) = follow_to_callback(&admin, &start);
    assert!(
        done.header("location")
            .unwrap()
            .ends_with("account?linked=gitea"),
        "{:?}",
        done.header("location")
    );
    let fresh = Client::new(&app.panel);
    let start = fresh.get("auth/gitea/login");
    let (_, done) = follow_to_callback(&fresh, &start);
    assert!(
        done.header("location").unwrap().ends_with("/files"),
        "{:?}",
        done.header("location")
    );
}
