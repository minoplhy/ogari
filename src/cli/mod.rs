// SPDX-License-Identifier: MIT
//! Command-line interface (std-only argument parsing).

mod commands;
pub mod serve;

use std::collections::HashMap;
use std::fs::File;

use crate::config::Config;
use crate::db::Db;

const USAGE: &str = "OGARI — file host + URL shortener

usage: ogari <command> [options]

commands:
  serve                              run the panel and shortener listeners
  db migrate                         apply database migrations
  user add <name> [--admin]          create a user (prints a temporary password)
  user reset <name>                  issue a new temporary password
  user quota <name> <size|unlimited|default>
  user enable <name> | user disable <name>
  user list
  import v6 <database.sqlite> [--uploads-dir DIR] [--orphans-to USER]
            [--fix-content-types] [--delete-quarantined] [--skip-verify]
            [--dry-run] [--online] [--no-reconcile]
  import chhoto <urls.sqlite> --owner USER [--dry-run] [--online] [--no-reconcile]
  reconcile [--json FILE] [--mark-missing] [--adopt-orphans --owner USER]
            [--delete-orphans --yes-delete] [--include-legacy] [--fix-thumbs]
            [--dry-run] [--online]
  thumbs backfill [--user USER] [--rebuild] [--dry-run]
                  (--rebuild also remakes thumbnails of an older format)
  thumbs relocate --to local|s3 [--dry-run]
  healthcheck                        exit 0 if the local panel answers /api/health
  version

configuration comes from OGARI_* environment variables (see .env.example).
";

/// Parsed arguments: positionals plus `--flag [value]` options.
pub(crate) struct Args {
    pub positional: Vec<String>,
    pub flags: HashMap<String, Option<String>>,
}

impl Args {
    pub fn parse(
        args: &[String],
        value_flags: &[&str],
        bool_flags: &[&str],
    ) -> Result<Self, String> {
        let mut positional = Vec::new();
        let mut flags = HashMap::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--") {
                if value_flags.contains(&name) {
                    let v = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
                    flags.insert(name.to_string(), Some(v.clone()));
                } else if bool_flags.contains(&name) {
                    flags.insert(name.to_string(), None);
                } else {
                    return Err(format!("unknown option --{name}"));
                }
            } else {
                positional.push(a.clone());
            }
        }
        Ok(Self { positional, flags })
    }
    pub fn has(&self, f: &str) -> bool {
        self.flags.contains_key(f)
    }
    pub fn value(&self, f: &str) -> Option<&str> {
        self.flags.get(f).and_then(|v| v.as_deref())
    }
}

pub(crate) fn load_config() -> Result<Config, String> {
    Config::from_env()
}

pub(crate) async fn open_db(cfg: &Config) -> Result<Db, String> {
    check_data_dir(cfg)?;
    let db = Db::open(&cfg.database_url)?;
    db.migrate()
        .await
        .map_err(|e| format!("migration failed: {e}"))?;
    Ok(db)
}

/// Make sure the data directory exists and is writable, with an actionable error if not.
pub(crate) fn check_data_dir(cfg: &Config) -> Result<(), String> {
    let dir = &cfg.data_dir;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("create {}: {e}{}", dir.display(), permission_hint(&e, dir)))?;
    let probe = dir.join(".ogari-write-test");
    File::create(&probe).map_err(|e| {
        format!(
            "write to {}: {e}{}",
            dir.display(),
            permission_hint(&e, dir)
        )
    })?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

/// Exclusive lock on the data directory so `serve` and offline maintenance commands
/// never write at the same time.
pub(crate) fn lock_data_dir(cfg: &Config) -> Result<File, String> {
    std::fs::create_dir_all(&cfg.data_dir).map_err(|e| {
        format!(
            "create {}: {e}{}",
            cfg.data_dir.display(),
            permission_hint(&e, &cfg.data_dir)
        )
    })?;
    let path = cfg.data_dir.join("ogari.lock");
    let f = File::create(&path).map_err(|e| {
        format!(
            "open {}: {e}{}",
            path.display(),
            permission_hint(&e, &cfg.data_dir)
        )
    })?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "{} is locked: is `ogari serve` running? Stop it first (or pass --online where supported)",
            cfg.data_dir.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("lock {}: {e}", path.display())),
    }
}

/// Our own uid/gid, from `/proc/self/status` (no libc needed; present in containers).
fn own_ids() -> Option<(u32, u32)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|v| v.parse().ok())
    };
    Some((field("Uid:")?, field("Gid:")?))
}

/// For "permission denied" on the data directory: say who we run as, who owns the
/// directory, and how to fix it (the usual cause is Docker creating `./data` as root).
fn permission_hint(e: &std::io::Error, dir: &std::path::Path) -> String {
    if e.kind() != std::io::ErrorKind::PermissionDenied {
        return String::new();
    }
    let (uid, gid) = own_ids().unwrap_or((1000, 1000));
    #[cfg(unix)]
    let owner = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(dir).ok().map(|m| (m.uid(), m.gid()))
    };
    #[cfg(not(unix))]
    let owner: Option<(u32, u32)> = None;
    match owner {
        // We own it, so it is the mode that's wrong.
        Some((o, _)) if o == uid => format!(
            "\n  OGARI runs as uid {uid}, which owns {}, but the folder is not writable.\n  \
             Fix on the host: `chmod u+rwx` on the folder mounted there.",
            dir.display()
        ),
        _ => format!(
            "\n  OGARI runs as uid {uid} (gid {gid}){} and cannot write there.\n  \
             Fix on the host: `sudo chown -R {uid}:{gid} ./data` (the folder mounted at {}),\n  \
             or run OGARI as the folder's owner: set OGARI_UID/OGARI_GID in .env (see compose.yaml).",
            owner.map_or_else(String::new, |(o, g)| format!(
                ", but {} belongs to uid {o} (gid {g})",
                dir.display()
            )),
            dir.display()
        ),
    }
}

/// Entry point; returns the process exit code.
pub async fn run(args: Vec<String>) -> i32 {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let cmd = args.first().map(String::as_str);
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let res = match cmd {
        None | Some("help" | "-h" | "--help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some("version" | "--version" | "-V") => {
            println!("ogari {}", crate::VERSION);
            Ok(())
        }
        Some("serve") => serve::run().await,
        Some("db") => commands::db(rest).await,
        Some("user") => commands::user(rest).await,
        Some("import") => commands::import(rest).await,
        Some("reconcile") => commands::reconcile(rest).await,
        Some("thumbs") => commands::thumbs(rest).await,
        Some("healthcheck") => commands::healthcheck(),
        Some(other) => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flags() {
        let a: Vec<String> = ["v6", "db.sqlite", "--owner", "bob", "--dry-run"]
            .iter()
            .map(ToString::to_string)
            .collect();
        let p = Args::parse(&a, &["owner"], &["dry-run"]).unwrap();
        assert_eq!(p.positional, vec!["v6", "db.sqlite"]);
        assert_eq!(p.value("owner"), Some("bob"));
        assert!(p.has("dry-run"));
        assert!(Args::parse(&a, &[], &[]).is_err());
    }
}
