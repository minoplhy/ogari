// SPDX-License-Identifier: MIT
//! chibisafe v6 → OGARI.
//!
//! Files keep their v6 names and bucket keys (bucket root, `quarantine/<name>` for
//! quarantined files), so old CDN links keep working and nothing is copied. Users keep
//! their admin flag, enabled flag, quota and API key (stored hashed, so old `ShareX`
//! configs keep working). Passwords are not carried over: every new user gets a
//! temporary password and must change it at first login. Safe to run repeatedly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use actix_web::web;
use rusqlite::types::Value;

use super::{count, has_column, open_readonly, table_exists};
use crate::db::{DbError, NewFile, NewUser};
use crate::domain::{content_type, naming};
use crate::services::{IMMUTABLE, State, auth};
use crate::storage::s3::ObjectMeta;
use crate::util::{now, parse_datetime};

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub uploads_dir: Option<PathBuf>,
    pub orphans_to: Option<String>,
    pub fix_content_types: bool,
    pub delete_quarantined: bool,
    pub skip_verify: bool,
    pub dry_run: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    /// (username, temporary password, admin)
    pub users_created: Vec<(String, String, bool)>,
    pub users_existing: Vec<String>,
    pub api_keys_imported: usize,
    pub files_imported: usize,
    pub files_existing: usize,
    pub files_uploaded_from_disk: usize,
    pub files_missing: Vec<String>,
    pub quarantined_imported: usize,
    pub quarantined_deleted: usize,
    pub orphans_reassigned: usize,
    /// Who receives files whose v6 user is gone.
    pub orphan_owner: Option<String>,
    /// Quarantined files found at the bucket root instead of `quarantine/<name>`.
    pub quarantine_at_root: usize,
    pub content_types_fixed: usize,
    pub not_imported: Vec<(String, i64)>,
    /// Bucket keys that are (or, in a dry run, would be) recorded.
    pub planned_keys: Vec<String>,
}

#[derive(Debug, Clone)]
struct V6User {
    id: i64,
    uuid: String,
    username: String,
    enabled: bool,
    quota: Option<i64>,
    api_key: Option<String>,
    roles: Vec<String>,
}

#[derive(Debug, Clone)]
struct V6File {
    user_id: Option<i64>,
    name: String,
    original: String,
    content_type: String,
    size: i64,
    is_s3: bool,
    quarantine: bool,
    created_at: i64,
}

struct V6Data {
    users: Vec<V6User>,
    files: Vec<V6File>,
    not_imported: Vec<(String, i64)>,
}

/// Prisma stores `DateTime` as integer milliseconds or ISO text depending on version.
fn to_unix(v: &Value) -> i64 {
    match v {
        Value::Integer(n) if *n > 100_000_000_000 => n / 1000,
        Value::Integer(n) => *n,
        Value::Real(f) => *f as i64 / if *f > 1e11 { 1000 } else { 1 },
        Value::Text(s) => parse_datetime(s).unwrap_or_else(now),
        _ => now(),
    }
}

fn to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(n) => Some(*n),
        Value::Real(f) => Some(*f as i64),
        Value::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn to_bool(v: &Value) -> bool {
    match v {
        Value::Integer(n) => *n != 0,
        Value::Text(s) => matches!(s.as_str(), "1" | "true"),
        _ => false,
    }
}

fn read_source(path: &Path) -> Result<V6Data, String> {
    let c = open_readonly(path)?;
    for t in ["users", "files"] {
        if !table_exists(&c, t) {
            return Err(format!(
                "{} does not look like a chibisafe v6 database (no `{t}` table)",
                path.display()
            ));
        }
    }
    let e = |e: rusqlite::Error| e.to_string();

    let mut roles: HashMap<i64, Vec<String>> = HashMap::new();
    if table_exists(&c, "roles") && table_exists(&c, "_rolesTousers") {
        let mut st = c
            .prepare("SELECT ru.B, r.name FROM _rolesTousers ru JOIN roles r ON r.id = ru.A")
            .map_err(e)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(e)?;
        for row in rows {
            let (uid, name) = row.map_err(e)?;
            roles.entry(uid).or_default().push(name.to_lowercase());
        }
    }

    let quota_col = if has_column(&c, "users", "storageQuota") {
        "storageQuota"
    } else {
        "NULL"
    };
    let key_col = if has_column(&c, "users", "apiKey") {
        "apiKey"
    } else {
        "NULL"
    };
    let uuid_col = if has_column(&c, "users", "uuid") {
        "uuid"
    } else {
        "''"
    };
    let enabled_col = if has_column(&c, "users", "enabled") {
        "enabled"
    } else {
        "1"
    };
    let mut st = c
        .prepare(&format!("SELECT id, {uuid_col}, username, {enabled_col}, {quota_col}, {key_col} FROM users ORDER BY id"))
        .map_err(e)?;
    let users = st
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(V6User {
                id,
                uuid: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                username: r.get(2)?,
                enabled: to_bool(&r.get::<_, Value>(3)?),
                quota: to_i64(&r.get::<_, Value>(4)?),
                api_key: r.get::<_, Option<String>>(5)?.filter(|k| !k.is_empty()),
                roles: Vec::new(),
            })
        })
        .map_err(e)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(e)?
        .into_iter()
        .map(|mut u| {
            u.roles = roles.remove(&u.id).unwrap_or_default();
            u
        })
        .collect();

    let s3_col = if has_column(&c, "files", "isS3") {
        "isS3"
    } else {
        "0"
    };
    let q_col = if has_column(&c, "files", "quarantine") {
        "quarantine"
    } else {
        "0"
    };
    let mut st = c
        .prepare(&format!(
            "SELECT userId, name, original, type, size, {s3_col}, {q_col}, createdAt FROM files ORDER BY id"
        ))
        .map_err(e)?;
    let files = st
        .query_map([], |r| {
            Ok(V6File {
                user_id: r.get(0)?,
                name: r.get(1)?,
                original: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                content_type: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                size: to_i64(&r.get::<_, Value>(4)?).unwrap_or(0),
                is_s3: to_bool(&r.get::<_, Value>(5)?),
                quarantine: to_bool(&r.get::<_, Value>(6)?),
                created_at: to_unix(&r.get::<_, Value>(7)?),
            })
        })
        .map_err(e)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(e)?;

    let not_imported = [
        ("albums", "albums"),
        ("album memberships", "_albumsTofiles"),
        ("tags", "tags"),
        ("tag assignments", "_filesTotags"),
        ("snippets", "snippets"),
        ("album share links", "links"),
        ("invites", "invites"),
        ("v6 short links", "shortenedLinks"),
        ("IP bans", "bans"),
        ("statistics rows", "statistics"),
    ]
    .iter()
    .map(|(label, t)| ((*label).to_string(), count(&c, t)))
    .filter(|(_, n)| *n > 0)
    .collect();

    Ok(V6Data {
        users,
        files,
        not_imported,
    })
}

/// Metadata for objects the importer writes: the public name as download name.
fn meta_for(ct: &str, public_name: &str) -> ObjectMeta {
    ObjectMeta {
        content_type: ct.to_string(),
        cache_control: Some(IMMUTABLE.into()),
        content_disposition: Some(content_type::content_disposition(public_name)),
    }
}

/// Run the import. Prints nothing; the CLI renders the report.
pub async fn import(state: &State, source: &Path, opts: &Options) -> Result<Report, String> {
    let p = source.to_path_buf();
    let data = web::block(move || read_source(&p))
        .await
        .map_err(|e| e.to_string())??;
    let mut rep = Report {
        not_imported: data.not_imported.clone(),
        ..Report::default()
    };
    let db = &state.db;
    let es = |e: DbError| e.to_string();

    // Users
    let mut id_map: HashMap<i64, i64> = HashMap::new();
    for u in &data.users {
        if let Some(existing) = db.user_by_name(u.username.clone()).await.map_err(es)? {
            id_map.insert(u.id, existing.id);
            rep.users_existing.push(u.username.clone());
        } else {
            let admin = u.roles.iter().any(|r| r == "owner" || r == "admin");
            if opts.dry_run {
                id_map.insert(u.id, -1);
                rep.users_created
                    .push((u.username.clone(), "(dry run)".into(), admin));
            } else {
                let temp = auth::temp_password();
                let t2 = temp.clone();
                let hash = web::block(move || auth::hash_password(&t2))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let id = db
                    .user_create(NewUser {
                        username: u.username.clone(),
                        password_hash: Some(hash),
                        must_change_password: true,
                        is_admin: admin,
                        enabled: u.enabled,
                        quota_bytes: u.quota,
                        v6_uuid: Some(u.uuid.clone()).filter(|s| !s.is_empty()),
                    })
                    .await
                    .map_err(es)?;
                id_map.insert(u.id, id);
                rep.users_created.push((u.username.clone(), temp, admin));
            }
        }
        if let Some(key) = &u.api_key {
            let target = id_map.get(&u.id).copied().unwrap_or(-1);
            if opts.dry_run {
                rep.api_keys_imported += 1;
            } else if target > 0 {
                match db
                    .api_key_create(target, auth::hash_key(key), "chibisafe v6".into())
                    .await
                {
                    Ok(_) => rep.api_keys_imported += 1,
                    Err(DbError::Conflict) => {} // already imported on a previous run
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }

    // Owner for files whose v6 user is gone (FK violations / deleted users).
    let orphan_owner: i64 = if let Some(name) = &opts.orphans_to {
        rep.orphan_owner = Some(name.clone());
        match db.user_by_name(name.clone()).await.map_err(es)? {
            Some(u) => u.id,
            None if opts.dry_run && data.users.iter().any(|u| &u.username == name) => -1,
            None => return Err(format!("--orphans-to: no user named {name}")),
        }
    } else if let Some(owner) = data
        .users
        .iter()
        .find(|u| u.roles.iter().any(|r| r == "owner"))
    {
        rep.orphan_owner = Some(format!("{} (the v6 owner)", owner.username));
        id_map.get(&owner.id).copied().unwrap_or(-1)
    } else if let Some(a) = db.user_first_admin().await.map_err(es)? {
        rep.orphan_owner = Some(format!("{} (first OGARI admin)", a.username));
        a.id
    } else {
        -1
    };

    // Files
    for f in &data.files {
        if !naming::is_plausible_name(&f.name) {
            rep.files_missing
                .push(format!("{} (unusable name)", f.name));
            continue;
        }
        if db.file_by_name(f.name.clone()).await.map_err(es)?.is_some() {
            rep.files_existing += 1;
            continue;
        }
        let owner = if let Some(id) = f.user_id.and_then(|u| id_map.get(&u).copied()) {
            id
        } else {
            rep.orphans_reassigned += 1;
            orphan_owner
        };
        if owner == -1 && !opts.dry_run {
            return Err("no owner for orphaned files; pass --orphans-to <user>".into());
        }
        let mut key = if f.quarantine {
            format!("quarantine/{}", f.name)
        } else {
            f.name.clone()
        };
        let original = naming::sanitize_original(if f.original.is_empty() {
            &f.name
        } else {
            &f.original
        });
        let safe_ct = content_type::neutralize(if f.content_type.is_empty() {
            "application/octet-stream"
        } else {
            &f.content_type
        });

        if f.quarantine && opts.delete_quarantined {
            if !opts.dry_run {
                let b = state.bucket.clone();
                let k = key.clone();
                web::block(move || b.delete(&k))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
            }
            rep.quarantined_deleted += 1;
            continue;
        }

        // Is the object in the bucket? (HEAD), else upload a local copy if we have one.
        let mut size = f.size;
        let present = if opts.skip_verify && f.is_s3 {
            true
        } else {
            // Quarantined files are expected under quarantine/, but some v6 setups never
            // moved the object: fall back to the bucket root.
            let mut candidates = vec![key.clone()];
            if f.quarantine {
                candidates.push(f.name.clone());
            }
            let mut found = None;
            for k in candidates {
                let b = state.bucket.clone();
                let kk = k.clone();
                if let Some(h) = web::block(move || b.head(&kk))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?
                {
                    found = Some((k, h.size));
                    break;
                }
            }
            if let Some((k, sz)) = found {
                if k != key {
                    rep.quarantine_at_root += 1;
                    key = k;
                }
                size = sz as i64;
                true
            } else {
                let local = opts
                    .uploads_dir
                    .as_ref()
                    .map(|d| d.join(&f.name))
                    .filter(|p| p.is_file());
                match local {
                    Some(path) => {
                        if !opts.dry_run {
                            let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
                            let b = state.bucket.clone();
                            let (k, m) = (key.clone(), meta_for(&safe_ct, &f.name));
                            let (threshold, part) =
                                (state.cfg.multipart_threshold, state.cfg.part_size);
                            web::block(move || {
                                if len >= threshold {
                                    b.put_file_multipart(&k, &path, len, part, &m)
                                } else {
                                    b.put_file(&k, &path, len, &m)
                                }
                            })
                            .await
                            .map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?;
                            size = len as i64;
                        }
                        rep.files_uploaded_from_disk += 1;
                        true
                    }
                    None => false,
                }
            }
        };
        if !present {
            rep.files_missing.push(key);
            continue;
        }

        if opts.fix_content_types && content_type::is_dangerous(&f.content_type) {
            if !opts.dry_run {
                let b = state.bucket.clone();
                let (k, m) = (key.clone(), meta_for(&safe_ct, &f.name));
                web::block(move || b.copy_replace_meta(&k, &m))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
            }
            rep.content_types_fixed += 1;
        }

        rep.planned_keys.push(key.clone());
        if !opts.dry_run {
            db.file_insert(NewFile {
                name: f.name.clone(),
                object_key: key,
                user_id: owner,
                original,
                content_type: safe_ct,
                size,
                sha256: None,
                delete_token_hash: None,
                thumb_key: None,
                quarantined: f.quarantine,
                source: "v6".into(),
                created_at: f.created_at,
            })
            .await
            .map_err(es)?;
        }
        if f.quarantine {
            rep.quarantined_imported += 1;
        } else {
            rep.files_imported += 1;
        }
    }
    Ok(rep)
}

/// Human-readable report. Temporary passwords are printed once, here.
pub fn render(rep: &Report, dry_run: bool) -> String {
    let mut s = String::new();
    s.push_str(if dry_run {
        "chibisafe v6 import — DRY RUN (nothing written)\n"
    } else {
        "chibisafe v6 import — done\n"
    });
    s.push_str(&format!(
        "users created: {}, already present: {}\nAPI keys imported: {}\nfiles imported: {} (uploaded from disk: {}), already present: {}\n\
         quarantined imported (admin-only): {}, deleted: {}\nfiles reassigned from missing users: {}\ncontent types fixed in bucket: {}\n",
        rep.users_created.len(),
        rep.users_existing.len(),
        rep.api_keys_imported,
        rep.files_imported,
        rep.files_uploaded_from_disk,
        rep.files_existing,
        rep.quarantined_imported,
        rep.quarantined_deleted,
        rep.orphans_reassigned,
        rep.content_types_fixed,
    ));
    if !rep.users_existing.is_empty() {
        s.push_str(&format!(
            "merged into existing OGARI accounts (same username; their files and API keys \
             are added, their OGARI password is kept): {}\n",
            rep.users_existing.join(", ")
        ));
    }
    if rep.orphans_reassigned > 0
        && let Some(o) = &rep.orphan_owner
    {
        s.push_str(&format!(
            "files from missing users go to: {o} (choose with --orphans-to USER)\n"
        ));
    }
    if rep.quarantine_at_root > 0 {
        s.push_str(&format!(
            "quarantined files found at the bucket root (not under quarantine/): {}\n",
            rep.quarantine_at_root
        ));
    }
    if !rep.files_missing.is_empty() {
        s.push_str(&format!(
            "files NOT imported (object missing): {}\n",
            rep.files_missing.len()
        ));
        for m in &rep.files_missing {
            s.push_str(&format!("  missing: {m}\n"));
        }
    }
    if rep.quarantined_imported > 0 {
        s.push_str("WARNING: quarantined objects under quarantine/ are still publicly readable in a public bucket.\n  \
                    Review them as an admin or re-run with --delete-quarantined.\n");
    }
    if !rep.not_imported.is_empty() {
        s.push_str("not imported (no OGARI equivalent):\n");
        for (what, n) in &rep.not_imported {
            s.push_str(&format!("  {what}: {n}\n"));
        }
    }
    if !rep.users_created.is_empty() {
        s.push_str(
            "\nTemporary passwords (shown once — each user must change it at first login):\n",
        );
        for (u, p, admin) in &rep.users_created {
            s.push_str(&format!(
                "  {u}{}: {p}\n",
                if *admin { " (admin)" } else { "" }
            ));
        }
    }
    s
}
