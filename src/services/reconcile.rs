// SPDX-License-Identifier: MIT
//! Bucket ⇄ database consistency: every object should map to a record and every
//! record to an object. Read-only by default; repairs are opt-in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use actix_web::web;
use serde::{Deserialize, Serialize};

use crate::db::{Db, NewFile, ThumbStore};
use crate::domain::content_type;
use crate::error::{AppError, AppResult};
use crate::storage::s3::{Bucket, VersionSample};
use crate::util::now;

/// Meta key under which the latest report is stored (admin Storage page).
pub const REPORT_KEY: &str = "reconcile_report";
/// Key prefixes left behind by chibisafe v7 migration attempts.
pub const LEGACY_PREFIXES: &[&str] = &["chibisafe/", "chibisafe-test/"];
/// Report group for chibisafe v7 uploads: `[<prefix>/]<ULID or UUID>/<name>`.
pub const LEGACY_V7_ULID: &str = "<ULID>/ (chibisafe v7 uploads)";
/// Report group for chibisafe v7 thumbnails stored in the bucket
/// (`storeThumbnails`): `[<prefix>/]thumbnails/<id>/<version>.webp|webm`.
pub const LEGACY_V7_THUMBS: &str = "thumbnails/ (chibisafe v7 thumbnails)";

/// A ULID (26 chars, Crockford base32, first char 0–7). Upper case as generated, but
/// lower case is accepted too.
fn is_ulid(s: &str) -> bool {
    s.len() == 26
        && s.as_bytes()[0] <= b'7'
        && s.bytes().all(|b| {
            let b = b.to_ascii_uppercase();
            b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b))
        })
}

/// A UUID in its 8-4-4-4-12 hex form (older chibisafe v7 builds).
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Which legacy group a key belongs to, if any. OGARI's own keys never match: its
/// files sit at the bucket root and its thumbnails under `thumbs/`.
pub fn legacy_group(key: &str) -> Option<&'static str> {
    if let Some(p) = LEGACY_PREFIXES.iter().copied().find(|p| key.starts_with(p)) {
        return Some(p);
    }
    let segs: Vec<&str> = key.split('/').collect();
    let (file, dirs) = segs.split_last()?;
    if file.is_empty() || dirs.is_empty() {
        return None;
    }
    let id = |s: &str| is_ulid(s) || is_uuid(s);
    // [<prefix>/]thumbnails/<id>/<version>.webp|webm
    if dirs.len() >= 2
        && dirs[dirs.len() - 2] == "thumbnails"
        && id(dirs[dirs.len() - 1])
        && Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("webp") || e.eq_ignore_ascii_case("webm"))
    {
        return Some(LEGACY_V7_THUMBS);
    }
    // [<prefix>/]<ULID|UUID>/<name>
    if id(dirs[dirs.len() - 1]) {
        return Some(LEGACY_V7_ULID);
    }
    None
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObjectEntry {
    pub key: String,
    pub size: u64,
    pub last_modified: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SizeMismatch {
    pub key: String,
    pub db_size: i64,
    pub bucket_size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub generated_at: i64,
    pub bucket_objects: usize,
    pub db_files: usize,
    pub mapped: usize,
    /// Rows whose object is gone.
    pub missing: Vec<String>,
    pub size_mismatches: Vec<SizeMismatch>,
    /// Objects with no row (excluding thumbnails, quarantine and legacy prefixes).
    pub orphans: Vec<ObjectEntry>,
    /// Thumbnail objects in the bucket.
    pub thumbnails: usize,
    /// Bucket thumbnails no row refers to.
    pub dangling_thumbnails: Vec<String>,
    /// Thumbnail files in `DATA_DIR/thumbs`.
    #[serde(default)]
    pub local_thumbnails: usize,
    /// Local thumbnail files no row refers to (file names).
    #[serde(default)]
    pub dangling_local_thumbnails: Vec<String>,
    /// Rows pointing at a thumbnail (bucket or local) that does not exist.
    pub missing_thumbnails: Vec<String>,
    pub files_without_thumbnail: usize,
    pub quarantine_unmapped: Vec<ObjectEntry>,
    pub legacy: BTreeMap<String, usize>,
    /// Objects under prefixes OGARI leaves alone (`.well-known/`, `OGARI_RECONCILE_IGNORE`).
    #[serde(default)]
    pub ignored: BTreeMap<String, usize>,
    /// True when this was a projection for an import dry run (not saved).
    #[serde(default)]
    pub projected: bool,
    pub versions: Option<VersionSample>,
    pub actions: Vec<String>,
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty()
            && self.size_mismatches.is_empty()
            && self.orphans.is_empty()
            && self.dangling_thumbnails.is_empty()
            && self.dangling_local_thumbnails.is_empty()
            && self.missing_thumbnails.is_empty()
            && self.quarantine_unmapped.is_empty()
    }
}

/// Opt-in repairs.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub mark_missing: bool,
    /// Create rows for orphans, owned by this user id.
    pub adopt_owner: Option<i64>,
    pub delete_orphans: bool,
    /// With `delete_orphans`: also delete legacy-prefix objects.
    pub include_legacy: bool,
    pub fix_thumbs: bool,
    pub dry_run: bool,
    /// Key prefixes that belong to something else (never orphans, never touched).
    pub ignore_prefixes: Vec<String>,
    /// Import dry run: a what-if report that is neither repaired nor saved…
    pub projection: bool,
    /// …in which these keys count as if they already had rows.
    pub assume_mapped: HashSet<String>,
}

impl Options {
    /// Defaults with the configured ignore list.
    pub fn for_config(cfg: &crate::config::Config) -> Self {
        Self {
            ignore_prefixes: cfg.reconcile_ignore.clone(),
            ..Self::default()
        }
    }
}

/// `*.jpg` files directly inside the local thumbnail directory (missing dir = none).
fn local_thumb_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| {
                    !n.starts_with('.') && Path::new(n).extension().is_some_and(|e| e == "jpg")
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Run a check (and any requested repairs). `thumb_dir` is where local thumbnails
/// live. The report is saved for the admin page.
pub async fn run(
    db: &Db,
    bucket: Arc<Bucket>,
    thumb_dir: &Path,
    opts: &Options,
) -> AppResult<Report> {
    let b = bucket.clone();
    let listed = web::block(move || b.list_all()).await??;
    let b = bucket.clone();
    let versions = match web::block(move || b.sample_versions()).await? {
        Ok(v) => Some(v),
        Err(e) => {
            log::info!("version sampling unavailable: {e}");
            None
        }
    };
    let rows = db.file_objects().await?;

    let mut rep = Report {
        generated_at: now(),
        bucket_objects: listed.len(),
        db_files: rows.len() + opts.assume_mapped.len(),
        versions,
        projected: opts.projection,
        ..Report::default()
    };
    let in_bucket: HashMap<&str, u64> = listed.iter().map(|o| (o.key.as_str(), o.size)).collect();
    let by_key: HashMap<&str, &crate::db::ObjectRow> =
        rows.iter().map(|r| (r.object_key.as_str(), r)).collect();
    let refs = |store: ThumbStore| -> HashSet<&str> {
        rows.iter()
            .filter(|r| r.thumb_store == Some(store))
            .filter_map(|r| r.thumb_key.as_deref())
            .collect()
    };
    let thumb_refs = refs(ThumbStore::S3);
    let local_refs = refs(ThumbStore::Local);
    let local_files: HashSet<String> = local_thumb_files(thumb_dir).into_iter().collect();
    rep.local_thumbnails = local_files.len();
    let mut dangling_local: Vec<String> = local_files
        .iter()
        .filter(|f| !local_refs.contains(format!("thumbs/{f}").as_str()))
        .cloned()
        .collect();
    dangling_local.sort();
    rep.dangling_local_thumbnails = dangling_local;

    for o in &listed {
        let entry = || ObjectEntry {
            key: o.key.clone(),
            size: o.size,
            last_modified: o.last_modified.clone(),
        };
        if o.key.ends_with('/') && o.size == 0 {
            // A "folder" placeholder (bucket web consoles create these), not a file.
            *rep.ignored
                .entry("(empty folder markers)".into())
                .or_insert(0) += 1;
        } else if let Some(p) = opts
            .ignore_prefixes
            .iter()
            .find(|p| o.key.starts_with(p.as_str()))
        {
            *rep.ignored.entry(p.clone()).or_insert(0) += 1;
        } else if opts.assume_mapped.contains(&o.key) {
            rep.mapped += 1;
        } else if let Some(r) = by_key.get(o.key.as_str()) {
            rep.mapped += 1;
            if r.size >= 0 && r.size as u64 != o.size {
                rep.size_mismatches.push(SizeMismatch {
                    key: o.key.clone(),
                    db_size: r.size,
                    bucket_size: o.size,
                });
            }
        } else if o.key.starts_with("thumbs/") {
            rep.thumbnails += 1;
            if !thumb_refs.contains(o.key.as_str()) {
                rep.dangling_thumbnails.push(o.key.clone());
            }
        } else if o.key.starts_with("quarantine/") {
            rep.quarantine_unmapped.push(entry());
        } else if let Some(g) = legacy_group(&o.key) {
            *rep.legacy.entry(g.to_string()).or_insert(0) += 1;
        } else {
            rep.orphans.push(entry());
        }
    }
    for r in &rows {
        if !in_bucket.contains_key(r.object_key.as_str()) {
            rep.missing.push(r.name.clone());
        }
        let thumb_present = |t: &str| match r.thumb_store {
            Some(ThumbStore::Local) => t
                .strip_prefix("thumbs/")
                .is_some_and(|f| local_files.contains(f)),
            _ => in_bucket.contains_key(t),
        };
        match &r.thumb_key {
            Some(t) if !thumb_present(t) => {
                rep.missing_thumbnails.push(r.name.clone());
            }
            None if !r.quarantined
                && content_type::native_thumbnail(&guess_type(&r.object_key)) =>
            {
                rep.files_without_thumbnail += 1;
            }
            _ => {}
        }
    }

    if rep.projected {
        return Ok(rep); // a what-if for an import dry run: no repairs, not saved
    }
    repair(db, &bucket, thumb_dir, opts, &rows, &mut rep).await?;
    db.meta_set(
        REPORT_KEY.into(),
        serde_json::to_string(&rep).map_err(AppError::internal)?,
    )
    .await?;
    Ok(rep)
}

fn guess_type(key: &str) -> String {
    crate::domain::naming::clean_extension(key)
        .and_then(|e| content_type::guess_from_ext(&e))
        .unwrap_or("application/octet-stream")
        .to_string()
}

async fn repair(
    db: &Db,
    bucket: &Arc<Bucket>,
    thumb_dir: &Path,
    opts: &Options,
    rows: &[crate::db::ObjectRow],
    rep: &mut Report,
) -> AppResult<()> {
    let verb = if opts.dry_run { "would" } else { "did" };
    let t = now();
    if opts.mark_missing {
        let missing: HashSet<&str> = rep.missing.iter().map(String::as_str).collect();
        for r in rows {
            let want = if missing.contains(r.name.as_str()) {
                "missing"
            } else {
                "ok"
            };
            if r.status != want {
                rep.actions
                    .push(format!("{verb} mark {} as {want}", r.name));
                if !opts.dry_run {
                    db.file_set_status(r.name.clone(), want.into(), t).await?;
                }
            }
        }
    }
    if let Some(owner) = opts.adopt_owner {
        for o in &rep.orphans {
            rep.actions.push(format!("{verb} adopt {}", o.key));
            if opts.dry_run {
                continue;
            }
            let b = bucket.clone();
            let k = o.key.clone();
            let head = web::block(move || b.head(&k)).await??;
            let ct = head
                .and_then(|h| h.content_type)
                .map_or_else(|| guess_type(&o.key), |c| content_type::essence(&c));
            let original = o.key.rsplit('/').next().unwrap_or(&o.key).to_string();
            db.file_insert(NewFile {
                name: o.key.clone(),
                object_key: o.key.clone(),
                user_id: owner,
                original,
                content_type: ct,
                size: o.size as i64,
                sha256: None,
                delete_token_hash: None,
                thumb_key: None,
                quarantined: false,
                source: "adopted".into(),
                created_at: crate::util::parse_datetime(&o.last_modified).unwrap_or(t),
            })
            .await?;
        }
    }
    if opts.delete_orphans {
        let mut keys: Vec<String> = if opts.adopt_owner.is_some() {
            Vec::new()
        } else {
            rep.orphans.iter().map(|o| o.key.clone()).collect()
        };
        if opts.include_legacy {
            let b = bucket.clone();
            let all = web::block(move || b.list_all()).await??;
            keys.extend(
                all.into_iter()
                    .map(|o| o.key)
                    .filter(|k| legacy_group(k).is_some())
                    .filter(|k| {
                        !opts
                            .ignore_prefixes
                            .iter()
                            .any(|p| k.starts_with(p.as_str()))
                    }),
            );
        }
        for k in keys {
            rep.actions.push(format!("{verb} delete object {k}"));
            if !opts.dry_run {
                let b = bucket.clone();
                web::block(move || b.delete(&k)).await??;
            }
        }
    }
    if opts.fix_thumbs {
        for k in rep.dangling_thumbnails.clone() {
            rep.actions
                .push(format!("{verb} delete dangling thumbnail {k}"));
            if !opts.dry_run {
                let b = bucket.clone();
                web::block(move || b.delete(&k)).await??;
            }
        }
        for f in rep.dangling_local_thumbnails.clone() {
            rep.actions
                .push(format!("{verb} delete dangling local thumbnail {f}"));
            if !opts.dry_run
                && let Err(e) = std::fs::remove_file(thumb_dir.join(&f))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        for name in rep.missing_thumbnails.clone() {
            rep.actions
                .push(format!("{verb} clear missing thumbnail of {name}"));
            if !opts.dry_run {
                db.file_set_thumb(name, None).await?;
            }
        }
    }
    Ok(())
}

/// Human-readable summary for the CLI.
pub fn summary(rep: &Report) -> String {
    let mut s = String::new();
    if rep.projected {
        s.push_str("(projection: as it would look after this import)\n");
    }
    s += &format!(
        "bucket objects: {}\ndb files: {}\nmapped: {}\nmissing objects: {}\nsize mismatches: {}\n\
         orphans: {}\nthumbnails: {} in bucket (dangling {}), {} local (dangling {}); \
         missing {}, files without: {}\n\
         unmapped quarantine objects: {}\n",
        rep.bucket_objects,
        rep.db_files,
        rep.mapped,
        rep.missing.len(),
        rep.size_mismatches.len(),
        rep.orphans.len(),
        rep.thumbnails,
        rep.dangling_thumbnails.len(),
        rep.local_thumbnails,
        rep.dangling_local_thumbnails.len(),
        rep.missing_thumbnails.len(),
        rep.files_without_thumbnail,
        rep.quarantine_unmapped.len(),
    );
    for (p, n) in &rep.ignored {
        s.push_str(&format!(
            "left alone {p}: {n} object(s) (not OGARI's; never reported or touched)\n"
        ));
    }
    for q in rep.quarantine_unmapped.iter().take(20) {
        s.push_str(&format!(
            "  unmapped quarantine: {} ({} bytes)\n",
            q.key, q.size
        ));
    }
    for (p, n) in &rep.legacy {
        s.push_str(&format!(
            "legacy {p}: {n} object(s) (left over from chibisafe v7, safe to clean up)\n"
        ));
    }
    if let Some(v) = &rep.versions
        && (v.noncurrent_versions > 0 || v.delete_markers > 0)
    {
        s.push_str(&format!(
            "WARNING: bucket keeps old versions ({} non-current, {} delete markers in a sample of {}).\n  \
             Deleted files are only hidden. Set the B2 lifecycle rule to \"Keep only the last version\".\n",
            v.noncurrent_versions, v.delete_markers, v.sampled
        ));
    }
    for m in rep.missing.iter().take(20) {
        s.push_str(&format!("  missing: {m}\n"));
    }
    for o in rep.orphans.iter().take(20) {
        s.push_str(&format!("  orphan: {} ({} bytes)\n", o.key, o.size));
    }
    for a in &rep.actions {
        s.push_str(&format!("  {a}\n"));
    }
    s.push_str(if rep.is_clean() {
        "result: clean\n"
    } else {
        "result: problems found\n"
    });
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_groups() {
        let v7 = Some(LEGACY_V7_ULID);
        let th = Some(LEGACY_V7_THUMBS);
        assert_eq!(legacy_group("chibisafe/x/y.png"), Some("chibisafe/"));
        assert_eq!(
            legacy_group("chibisafe-test/a.png"),
            Some("chibisafe-test/")
        );
        for k in [
            "01M9D3YXC5ZRA5DM0V7T2G4R7K/original",
            "01HV6Y2Z8J4K5M6N7P8Q9R0S1T/aB3x9.png",
            "uploads/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/aB3x9.png", // any S3 prefix
            "a/b/01hv6y2z8j4k5m6n7p8q9r0s1t/x.mp4",         // nested, lower case
            "3f2504e0-4f89-11d3-9a0c-0305e82c3301/f.jpg",   // UUID directory
        ] {
            assert_eq!(legacy_group(k), v7, "{k}");
        }
        for k in [
            "thumbnails/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/1.webp",
            "media/thumbnails/01HV6Y2Z8J4K5M6N7P8Q9R0S1T/2.webm",
            "thumbnails/3f2504e0-4f89-11d3-9a0c-0305e82c3301/1.WEBP",
        ] {
            assert_eq!(legacy_group(k), th, "{k}");
        }
        // OGARI's own keys, chibisafe-style names and look-alikes are not legacy
        for k in [
            "04LkBK3EcvJT.zip",
            "thumbs/a.png.jpg",
            "quarantine/abc.png",
            ".well-known/matrix/server",
            "01M9D3YXC5ZRA5DM0V7T2G4R7K",
            "01M9D3YXC5ZRA5DM0V7T2G4R7K/",
            "01M9D3YXC5ZRA5DM0V7T2G4R7KX/original",
            "81M9D3YXC5ZRA5DM0V7T2G4R7K/original",
            "01M9D3YXC5ZRA5DM0V7T2G4R7I/original",
            "3f2504e0-4f89-11d3-9a0c-0305e82c330/f.jpg",
            "thumbnails/notanid/1.webp",
        ] {
            assert_eq!(legacy_group(k), None, "{k}");
        }
    }
}
