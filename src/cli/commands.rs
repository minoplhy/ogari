// SPDX-License-Identifier: MIT
//! Maintenance commands: db, user, import, reconcile, thumbs, healthcheck.

use std::path::PathBuf;
use std::time::Duration;

use super::{Args, load_config, lock_data_dir, open_db};
use crate::services::{State, auth, reconcile, thumbs};
use crate::util::{fmt_bytes, parse_size};

fn s(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub async fn db(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("migrate") => {
            let cfg = load_config()?;
            super::check_data_dir(&cfg)?;
            let db = crate::db::Db::open(&cfg.database_url)?;
            let v = db.migrate().await.map_err(s)?;
            println!("database ({}) at schema version {v}", db.backend());
            Ok(())
        }
        _ => Err("usage: ogari db migrate".into()),
    }
}

pub async fn user(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &[], &["admin"])?;
    let cfg = load_config()?;
    let db = open_db(&cfg).await?;
    let pos: Vec<&str> = a.positional.iter().map(String::as_str).collect();
    let find = |name: &str| {
        let db = db.clone();
        let name = name.to_string();
        async move {
            db.user_by_name(name.clone())
                .await
                .map_err(s)?
                .ok_or_else(|| format!("no user named {name}"))
        }
    };
    match pos.as_slice() {
        ["add", name] => {
            let (_, temp) = auth::create_user(&db, name, a.has("admin"), None)
                .await
                .map_err(s)?;
            println!(
                "created {name}{}; temporary password: {temp}",
                if a.has("admin") { " (admin)" } else { "" }
            );
        }
        ["reset", name] => {
            let u = find(name).await?;
            let temp = auth::reset_password(&db, u.id).await.map_err(s)?;
            println!("new temporary password for {name}: {temp}");
        }
        ["quota", name, value] => {
            let u = find(name).await?;
            let q = match *value {
                "default" => None,
                "unlimited" => Some(0),
                v => Some(
                    parse_size(v).ok_or_else(|| format!("bad size {v} (e.g. 10G, 500M)"))? as i64,
                ),
            };
            db.user_update_quota(u.id, q).await.map_err(s)?;
            println!("quota for {name}: {value}");
        }
        ["enable" | "disable", name] => {
            let u = find(name).await?;
            let on = pos[0] == "enable";
            db.user_update_flags(u.id, None, Some(on))
                .await
                .map_err(s)?;
            if !on {
                db.sessions_delete_for_user(u.id, None).await.map_err(s)?;
            }
            println!("{name} {}", if on { "enabled" } else { "disabled" });
        }
        ["list"] => {
            for st in db.user_list().await.map_err(s)? {
                let limit =
                    crate::domain::quota::effective_limit(st.user.quota_bytes, cfg.default_quota);
                println!(
                    "{:<20} {:<6} {:<9} files {:>6}  links {:>5}  used {} / {}",
                    st.user.username,
                    if st.user.is_admin { "admin" } else { "" },
                    if st.user.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    },
                    st.file_count,
                    st.link_count,
                    fmt_bytes(st.used_bytes as u64),
                    if limit == 0 {
                        "unlimited".into()
                    } else {
                        fmt_bytes(limit)
                    },
                );
            }
        }
        _ => return Err("usage: ogari user add|reset|quota|enable|disable|list …".into()),
    }
    Ok(())
}

/// State with storage but without the thumbnail worker (offline commands).
async fn offline_state() -> Result<State, String> {
    let cfg = load_config()?;
    let db = open_db(&cfg).await?;
    State::new(cfg, db, thumbs::ThumbQueue::disabled())
}

/// Consistency check after an import. For a dry run it is a projection: the keys the
/// import would record count as mapped, and nothing is saved.
async fn post_import_check(state: &State, dry_run_keys: Option<Vec<String>>) -> Result<(), String> {
    println!("\nchecking bucket ⇄ database consistency …");
    let mut opts = reconcile::Options::for_config(&state.cfg);
    if let Some(keys) = dry_run_keys {
        opts.projection = true;
        opts.assume_mapped = keys.into_iter().collect();
    }
    let rep = reconcile::run(
        &state.db,
        state.bucket.clone(),
        &state.cfg.thumb_dir(),
        &opts,
    )
    .await
    .map_err(s)?;
    print!("{}", reconcile::summary(&rep));
    Ok(())
}

pub async fn import(args: &[String]) -> Result<(), String> {
    let a = Args::parse(
        args,
        &["uploads-dir", "orphans-to", "owner"],
        &[
            "fix-content-types",
            "delete-quarantined",
            "skip-verify",
            "dry-run",
            "online",
            "no-reconcile",
        ],
    )?;
    let cfg = load_config()?;
    let _lock = if a.has("online") {
        None
    } else {
        Some(lock_data_dir(&cfg)?)
    };
    let state = offline_state().await?;
    let dry = a.has("dry-run");
    let mut planned: Vec<String> = Vec::new();
    match a
        .positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["v6", path] => {
            let opts = crate::import::v6::Options {
                uploads_dir: a.value("uploads-dir").map(PathBuf::from),
                orphans_to: a.value("orphans-to").map(str::to_string),
                fix_content_types: a.has("fix-content-types"),
                delete_quarantined: a.has("delete-quarantined"),
                skip_verify: a.has("skip-verify"),
                dry_run: dry,
            };
            let rep = crate::import::v6::import(&state, std::path::Path::new(path), &opts).await?;
            print!("{}", crate::import::v6::render(&rep, dry));
            planned = rep.planned_keys;
        }
        ["chhoto", path] => {
            let owner = a.value("owner").ok_or("--owner USER is required")?;
            let rep = crate::import::chhoto::import(&state, std::path::Path::new(path), owner, dry)
                .await?;
            print!("{}", crate::import::chhoto::render(&rep, dry));
            println!("short links resolve at {}/<slug>", state.cfg.short_url.full);
        }
        _ => {
            return Err(
                "usage: ogari import v6 <db> … | ogari import chhoto <db> --owner USER …".into(),
            );
        }
    }
    if !a.has("no-reconcile") {
        post_import_check(&state, dry.then_some(planned)).await?;
    }
    Ok(())
}

pub async fn reconcile(args: &[String]) -> Result<(), String> {
    let a = Args::parse(
        args,
        &["json", "owner"],
        &[
            "mark-missing",
            "adopt-orphans",
            "delete-orphans",
            "yes-delete",
            "include-legacy",
            "fix-thumbs",
            "dry-run",
            "online",
        ],
    )?;
    let repairs = [
        "mark-missing",
        "adopt-orphans",
        "delete-orphans",
        "fix-thumbs",
    ]
    .iter()
    .any(|f| a.has(f));
    let cfg = load_config()?;
    let _lock = if repairs && !a.has("online") && !a.has("dry-run") {
        Some(lock_data_dir(&cfg)?)
    } else {
        None
    };
    if a.has("delete-orphans") && !a.has("yes-delete") && !a.has("dry-run") {
        return Err("--delete-orphans permanently deletes objects; add --yes-delete to confirm (or --dry-run)".into());
    }
    if a.has("include-legacy") && !a.has("delete-orphans") {
        return Err("--include-legacy only applies with --delete-orphans".into());
    }
    let state = offline_state().await?;
    let adopt_owner = if a.has("adopt-orphans") {
        let name = a
            .value("owner")
            .ok_or("--adopt-orphans needs --owner USER")?;
        Some(
            state
                .db
                .user_by_name(name.into())
                .await
                .map_err(s)?
                .ok_or_else(|| format!("no user named {name}"))?
                .id,
        )
    } else {
        None
    };
    let opts = reconcile::Options {
        mark_missing: a.has("mark-missing"),
        adopt_owner,
        delete_orphans: a.has("delete-orphans"),
        include_legacy: a.has("include-legacy"),
        fix_thumbs: a.has("fix-thumbs"),
        dry_run: a.has("dry-run"),
        ..reconcile::Options::for_config(&state.cfg)
    };
    let rep = reconcile::run(
        &state.db,
        state.bucket.clone(),
        &state.cfg.thumb_dir(),
        &opts,
    )
    .await
    .map_err(s)?;
    print!("{}", reconcile::summary(&rep));
    if let Some(path) = a.value("json") {
        std::fs::write(path, serde_json::to_string_pretty(&rep).map_err(s)?)
            .map_err(|e| format!("write {path}: {e}"))?;
        println!("report written to {path}");
    }
    if opts.fix_thumbs && !opts.dry_run && !rep.missing_thumbnails.is_empty() {
        println!("run `ogari thumbs backfill` to regenerate cleared thumbnails");
    }
    Ok(())
}

pub async fn thumbs(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "usage: ogari thumbs backfill [--user USER] [--rebuild] [--dry-run]\n       \
                         ogari thumbs relocate --to local|s3 [--dry-run]";
    let a = Args::parse(args, &["user", "to"], &["dry-run", "rebuild"])?;
    match a.positional.first().map(String::as_str) {
        Some("backfill") => {}
        Some("relocate") => {
            let to = a
                .value("to")
                .and_then(thumbs::ThumbStore::parse)
                .ok_or(USAGE)?;
            let state = offline_state().await?;
            let rep = thumbs::relocate(&state, to, a.has("dry-run"))
                .await
                .map_err(s)?;
            println!(
                "thumbnails: {} moved to {}, {} already there, {} failed",
                rep.moved,
                to.as_str(),
                rep.already,
                rep.failed
            );
            if to != state.cfg.thumb_storage {
                println!(
                    "note: OGARI_THUMB_STORAGE is {}; set it to {} so new thumbnails go there too",
                    state.cfg.thumb_storage.as_str(),
                    to.as_str()
                );
            }
            return Ok(());
        }
        _ => return Err(USAGE.into()),
    }
    let state = offline_state().await?;
    let user_id = match a.value("user") {
        Some(n) => Some(
            state
                .db
                .user_by_name(n.into())
                .await
                .map_err(s)?
                .ok_or_else(|| format!("no user named {n}"))?
                .id,
        ),
        None => None,
    };
    let rep = thumbs::backfill(&state, user_id, a.has("rebuild"), a.has("dry-run"))
        .await
        .map_err(s)?;
    println!(
        "thumbnails: {} made, {} not thumbnailable, {} failed",
        rep.made, rep.skipped, rep.failed
    );
    Ok(())
}

/// Probe the local panel (for container health checks; the image has no curl).
pub fn healthcheck() -> Result<(), String> {
    let cfg = load_config()?;
    let port = cfg.listen.rsplit(':').next().unwrap_or("4567");
    let url = format!("http://127.0.0.1:{port}{}/api/health", cfg.base_url.path);
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .build()
        .get(&url)
        .call()
        .map(drop)
        .map_err(|e| format!("{url}: {e}"))
}
