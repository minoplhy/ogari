// SPDX-License-Identifier: MIT
//! Backend-agnostic repository tests. Every compiled backend runs the same suite, so a
//! future Postgres/MariaDB backend only needs a `#[test]` that opens it and calls `suite`.

use super::*;

fn new_user(name: &str, admin: bool) -> NewUser {
    NewUser {
        username: name.into(),
        password_hash: Some("h".into()),
        must_change_password: false,
        is_admin: admin,
        enabled: true,
        quota_bytes: None,
        v6_uuid: None,
    }
}

fn new_file(name: &str, user_id: i64, size: i64, original: &str) -> NewFile {
    NewFile {
        name: name.into(),
        object_key: name.into(),
        user_id,
        original: original.into(),
        content_type: "image/png".into(),
        size,
        sha256: None,
        delete_token_hash: Some(crate::util::sha256_hex(name.as_bytes())),
        thumb_key: None,
        quarantined: false,
        source: "upload".into(),
        created_at: 1,
    }
}

pub async fn suite(db: Db) {
    assert_eq!(db.migrate().await.unwrap(), 2);
    assert_eq!(db.migrate().await.unwrap(), 2, "migrate is idempotent");

    // users: case-insensitive uniqueness, lookups
    let alice = db.user_create(new_user("Alice", true)).await.unwrap();
    assert!(matches!(
        db.user_create(new_user("alice", false)).await,
        Err(DbError::Conflict)
    ));
    let bob = db.user_create(new_user("bob", false)).await.unwrap();
    assert_eq!(
        db.user_by_name("ALICE".into()).await.unwrap().unwrap().id,
        alice
    );
    assert_eq!(db.user_first_admin().await.unwrap().unwrap().id, alice);
    assert_eq!(db.user_count().await.unwrap(), 2);
    db.user_update_flags(bob, Some(true), Some(false))
        .await
        .unwrap();
    let b = db.user_by_id(bob).await.unwrap().unwrap();
    assert!(b.is_admin && !b.enabled);
    db.user_update_password(bob, None, true).await.unwrap();
    let b = db.user_by_id(bob).await.unwrap().unwrap();
    assert!(b.password_hash.is_none() && b.must_change_password);

    // files: names/keys are case-sensitive
    db.file_insert(new_file("aB3x.jpg", alice, 100, "Holiday_Photo.jpg"))
        .await
        .unwrap();
    db.file_insert(new_file("ab3x.jpg", alice, 50, "100%_done.png"))
        .await
        .unwrap();
    assert!(matches!(
        db.file_insert(new_file("aB3x.jpg", bob, 1, "x")).await,
        Err(DbError::Conflict)
    ));
    db.file_insert(new_file("zz.txt", bob, 7, "notes.txt"))
        .await
        .unwrap();
    assert_eq!(db.user_used_bytes(alice).await.unwrap(), 150);
    assert_eq!(
        db.file_by_name("aB3x.jpg".into())
            .await
            .unwrap()
            .unwrap()
            .size,
        100
    );
    assert!(db.file_by_name("AB3X.JPG".into()).await.unwrap().is_none());

    // search escaping: '%' is literal, case-insensitive
    let page = |q: &str, user: Option<i64>| FileQuery {
        user_id: user,
        q: Some(q.into()),
        include_quarantined: false,
        page: 1,
        per_page: 10,
    };
    assert_eq!(db.file_list(page("100%", None)).await.unwrap().total, 1);
    assert_eq!(db.file_list(page("holiday", None)).await.unwrap().total, 1);
    assert_eq!(
        db.file_list(page("_", None)).await.unwrap().total,
        2,
        "'_' matches literally"
    );
    assert_eq!(db.file_list(page("", Some(bob))).await.unwrap().total, 1);
    let p = db
        .file_list(FileQuery {
            per_page: 2,
            page: 2,
            ..FileQuery::default()
        })
        .await
        .unwrap();
    assert_eq!((p.total, p.items.len()), (3, 1));
    assert_eq!(
        p.items[0].name, "aB3x.jpg",
        "newest first, page 2 holds the oldest"
    );

    let tok = crate::util::sha256_hex(b"zz.txt");
    assert_eq!(
        db.file_by_delete_token(tok).await.unwrap().unwrap().name,
        "zz.txt"
    );
    assert!(
        db.file_set_thumb(
            "zz.txt".into(),
            Some(("thumbs/zz.txt.jpg".into(), ThumbStore::Local))
        )
        .await
        .unwrap()
    );
    assert_eq!(db.files_for_thumbs(None, false).await.unwrap().len(), 2);
    assert_eq!(db.files_for_thumbs(None, true).await.unwrap().len(), 3);
    // rename and quarantine setters
    assert!(
        db.file_set_original("zz.txt".into(), "renamed.txt".into())
            .await
            .unwrap()
    );
    assert!(
        db.file_set_quarantine("zz.txt".into(), "quarantine/zz.txt".into(), true)
            .await
            .unwrap()
    );
    let q = db.file_by_name("zz.txt".into()).await.unwrap().unwrap();
    assert_eq!(
        (q.original.as_str(), q.object_key.as_str(), q.quarantined),
        ("renamed.txt", "quarantine/zz.txt", true)
    );
    assert!(
        db.file_set_quarantine("zz.txt".into(), "zz.txt".into(), false)
            .await
            .unwrap()
    );
    assert!(
        !db.file_set_original("nope".into(), "x".into())
            .await
            .unwrap()
    );
    let zz = db.file_by_name("zz.txt".into()).await.unwrap().unwrap();
    assert_eq!(zz.thumb_store, Some(ThumbStore::Local));
    let row = db
        .file_objects()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.name == "zz.txt")
        .unwrap();
    assert_eq!(row.thumb_store, Some(ThumbStore::Local));
    db.file_set_thumb(
        "zz.txt".into(),
        Some(("thumbs/zz.txt.jpg".into(), ThumbStore::S3)),
    )
    .await
    .unwrap();
    assert_eq!(
        db.file_by_name("zz.txt".into())
            .await
            .unwrap()
            .unwrap()
            .thumb_store,
        Some(ThumbStore::S3)
    );
    db.file_set_thumb("zz.txt".into(), None).await.unwrap();
    assert_eq!(
        db.file_by_name("zz.txt".into())
            .await
            .unwrap()
            .unwrap()
            .thumb_store,
        None
    );
    assert_eq!(db.files_for_thumbs(None, false).await.unwrap().len(), 3);
    assert_eq!(db.files_for_thumbs(None, true).await.unwrap().len(), 3);
    assert!(
        db.file_set_status("zz.txt".into(), "missing".into(), 5)
            .await
            .unwrap()
    );
    assert_eq!(db.file_objects().await.unwrap().len(), 3);
    assert!(db.file_delete("zz.txt".into()).await.unwrap());
    assert!(!db.file_delete("zz.txt".into()).await.unwrap());

    // links: case-sensitive slugs, hit counter
    let link = |slug: &str| NewLink {
        slug: slug.into(),
        url: "https://example.com/".into(),
        user_id: alice,
        hits: 3,
        created_at: 1,
        source: "chhoto".into(),
    };
    db.link_insert(link("Old_Link")).await.unwrap();
    db.link_insert(link("old_link")).await.unwrap();
    assert!(matches!(
        db.link_insert(link("old_link")).await,
        Err(DbError::Conflict)
    ));
    assert_eq!(
        db.link_hit("Old_Link".into()).await.unwrap().as_deref(),
        Some("https://example.com/")
    );
    assert_eq!(
        db.link_by_slug("Old_Link".into())
            .await
            .unwrap()
            .unwrap()
            .hits,
        4
    );
    assert!(db.link_hit("nope".into()).await.unwrap().is_none());
    assert!(
        db.link_update_url("old_link".into(), "https://b.example/".into(), 9)
            .await
            .unwrap()
    );
    let lp = db
        .link_list(LinkQuery {
            q: Some("b.example".into()),
            ..LinkQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(lp.total, 1);
    assert!(db.link_delete("old_link".into()).await.unwrap());

    // api keys + sessions
    let kid = db
        .api_key_create(alice, "kh".into(), "test".into())
        .await
        .unwrap();
    assert!(matches!(
        db.api_key_create(bob, "kh".into(), "dup".into()).await,
        Err(DbError::Conflict)
    ));
    assert_eq!(
        db.api_key_lookup("kh".into()).await.unwrap().unwrap().1.id,
        alice
    );
    db.api_key_touch(kid, 42).await.unwrap();
    assert_eq!(
        db.api_keys_for_user(alice).await.unwrap()[0].last_used_at,
        Some(42)
    );
    assert!(
        !db.api_key_delete(bob, kid).await.unwrap(),
        "cannot delete another user's key"
    );
    assert!(db.api_key_delete(alice, kid).await.unwrap());

    db.session_create("s1".into(), alice, "c".into(), 0, 100)
        .await
        .unwrap();
    db.session_create("s2".into(), alice, "c".into(), 0, 100)
        .await
        .unwrap();
    assert!(db.session_get("s1".into(), 50).await.unwrap().is_some());
    assert!(
        db.session_get("s1".into(), 100).await.unwrap().is_none(),
        "expired"
    );
    db.sessions_delete_for_user(alice, Some("s1".into()))
        .await
        .unwrap();
    assert!(db.session_get("s2".into(), 50).await.unwrap().is_none());
    assert!(db.session_get("s1".into(), 50).await.unwrap().is_some());

    // identities + single-use OIDC state
    let iid = db
        .identity_create(NewIdentity {
            user_id: alice,
            provider: "gitea".into(),
            issuer: "https://git.example".into(),
            subject: "42".into(),
            display_name: "alice".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        db.identity_find("https://git.example".into(), "42".into())
            .await
            .unwrap()
            .unwrap()
            .1
            .id,
        alice
    );
    db.identity_touch(iid, 7).await.unwrap();
    assert_eq!(db.user_list().await.unwrap()[0].identity_count, 1);
    let st = OidcState {
        provider: "gitea".into(),
        mode: "login".into(),
        user_id: None,
        pkce_verifier: "v".into(),
        expires_at: 100,
    };
    db.oidc_state_put("st".into(), st.clone()).await.unwrap();
    assert!(db.oidc_state_take("st".into(), 50).await.unwrap().is_some());
    assert!(
        db.oidc_state_take("st".into(), 50).await.unwrap().is_none(),
        "single use"
    );
    db.oidc_state_put("old".into(), st).await.unwrap();
    assert!(
        db.oidc_state_take("old".into(), 200)
            .await
            .unwrap()
            .is_none(),
        "expired"
    );
    assert!(db.identity_delete(alice, iid).await.unwrap());

    // pending ops reserve keys; meta upserts
    let op = db
        .pending_add("upload".into(), "k1".into(), None)
        .await
        .unwrap();
    assert!(matches!(
        db.pending_add("upload".into(), "k1".into(), None).await,
        Err(DbError::Conflict)
    ));
    assert_eq!(db.pending_all().await.unwrap().len(), 1);
    db.pending_remove(op).await.unwrap();
    db.meta_set("k".into(), "1".into()).await.unwrap();
    db.meta_set("k".into(), "2".into()).await.unwrap();
    assert_eq!(db.meta_get("k".into()).await.unwrap().as_deref(), Some("2"));
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn sqlite_conformance() {
    let dir = std::env::temp_dir().join(format!(
        "ogari-conf-{}",
        crate::util::random_alnum(10, false)
    ));
    let db = Db::open(&format!("sqlite://{}", dir.join("t.db").display())).unwrap();
    suite(db).await;
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rejects_unknown_backends() {
    assert!(Db::open("postgres://x").is_err());
    assert!(Db::open("mysql://x").is_err());
    assert!(Db::open("redis://x").is_err());
}
