# Migrating from chibisafe v6 and chhoto-url

Both importers open the source database **read-only**, never modify it, and are safe to
run more than once (existing users, files and slugs are skipped). Stop `ogari serve` first.
The importers take the data-directory lock; pass `--online` only if you know what you're doing.
Each import ends with a bucket ⇄ database consistency report (skip with `--no-reconcile`).
After a `--dry-run` it is a projection: the files the import would record count as mapped,
so the orphans it lists are the real leftovers. Projections are never saved.

Objects under `.well-known/` (and any prefix in `OGARI_RECONCILE_IGNORE`) belong to other
things, such as Matrix delegation. They are listed as "left alone" and never adopted or deleted.
Review the remaining orphans before running `--adopt-orphans` or `--delete-orphans`.

## chibisafe v6

```sh
ogari import v6 /data/database.sqlite --dry-run      # see what would happen
ogari import v6 /data/database.sqlite [options]
```

| Option | Effect |
|---|---|
| `--uploads-dir DIR` | Upload files v6 kept on local disk (`isS3 = 0`) from `DIR/<name>` to the bucket root. |
| `--orphans-to USER` | Owner for files whose v6 user no longer exists (default: the v6 owner). |
| `--fix-content-types` | Rewrite stored HTML/SVG/XML/JS objects to `text/plain` in the bucket (server-side copy). |
| `--delete-quarantined` | Delete `quarantine/<name>` objects instead of importing them. |
| `--skip-verify` | Do not HEAD each S3 object (faster; trusts v6). |
| `--dry-run` | Report only. |

What is carried over:

- **Users:** username, admin (v6 `owner`/`admin` roles), enabled flag, storage quota (`'0'` =
  unlimited).
- **API keys:** stored hashed. **Old ShareX configs keep working** against `/api/upload`.
- **Files:** imported under their v6 names and existing keys. Nothing is copied, and old
  `PUBLIC_URL/<name>` links keep working. Each object is checked in the bucket first.
  Missing ones are listed and not imported.
- **Quarantined files:** imported as admin-only records at `quarantine/<name>`. Those
  objects are still **public** in a public bucket. Review them, or re-run with `--delete-quarantined`.
- Dangling user references (the 15 foreign-key violations) go to `--orphans-to`.

What is **not** carried over (no OGARI equivalent; the report lists the counts): albums
and album memberships, tags, snippets, album share links, invites, bans, statistics, and
v6's own short links.

**Passwords are not imported.** Every new user gets a temporary password, printed once at
the end of the import. At first login they must choose a new one. Until then their API keys
keep working, so ShareX does not break in the meantime.

### Thumbnails

Only the **originals** are imported. Each one is HEAD-checked in the bucket and nothing is
re-uploaded. v6 thumbnails are not carried over. Generate fresh ones from the originals:

```sh
ogari thumbs backfill            # add --dry-run first to see the count
```

They go wherever `OGARI_THUMB_STORAGE` points: `local` (default, `DATA_DIR/thumbs`) or
`s3`. Video and avif need `OGARI_FFMPEG_PATH`. Backfill downloads each image once from the
bucket. On B2 that is normally covered by the free egress allowance.

If old v6 thumbnails sit in the bucket under `thumbs/`, `ogari reconcile` lists them as
dangling and `ogari reconcile --fix-thumbs` deletes them.

## chhoto-url

```sh
ogari import chhoto /data/urls.sqlite --owner alice [--dry-run]
```

- Slugs are kept **exactly** (case-sensitive), together with hit counts.
- Destinations are re-validated. chhoto's URL check was unanchored, so non-http(s)
  destinations such as `javascript:` could exist. Those are skipped and listed.
- Set `OGARI_SHORT_URL` to the old `site_url` (path included) and point the old domain/path
  at OGARI's shortener port. Every old short link then resolves as before.
- chhoto's single API key is not imported; OGARI has a new API with per-user keys
  (`POST /api/links`, or the ShareX "URL shortener" config from the Account page).

## Checking the result

```sh
ogari reconcile                 # read-only report
ogari reconcile --json r.json   # full report as JSON
```

The admin **Storage** page shows the latest report and can run a new check.
