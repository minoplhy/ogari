# OGARI

A small self-hosted **file host** and **URL shortener** in one Rust binary.

- **Files** go into an S3-compatible bucket (Backblaze B2 or any other) and are served
  **straight from your public URL**: any CDN in front of the bucket, or the bucket itself,
  under permanent links. Downloads never touch the server, and by default dashboard
  uploads don't either: the browser uploads straight to the bucket with short-lived
  signed URLs.
- **Short links** run on their own listener with a tiny surface: `/{slug}` → redirect,
  counting hits and nothing else (no IPs, no cookies, no tracking).
- **Dashboard** with drag-and-drop/paste uploads, thumbnails (stored locally or in the
  bucket), search, bulk delete, link
  management, API keys, ShareX configs, per-user quotas and an admin storage-health page.
- **Migrates** chibisafe v6 (users, API keys, files, quotas) and chhoto-url (slugs and hit
  counts), so old file links, old ShareX configs and old short links keep working.

Single static binary, SQLite, vanilla JS/CSS front end with no inline scripts (so a
strict CSP works: opt-in with `OGARI_CSP=on`), works under any sub-path
(`https://xx.com/ogaripanel`). An `-ffmpeg` image variant adds video, AVIF and HEIC
thumbnails.

## How it fits together

```
 ShareX / API ─────► panel  :4567  (BASE_URL)   ── upload ──► bucket ──► CDN (any, optional) ──► PUBLIC_URL/<name>
 dashboard ────────► panel: signed URL ─────────── upload ──┘   (direct mode; falls back to the panel)
                       └ dashboard, API, v6 /api/upload, delete links, thumbnails, legacy /<name> → 301
 visitors ─────────► short  :4568  (SHORT_URL)  ── 308 ──► destination
```

The panel and the shortener are separate actix apps on separate ports. The shortener has
no session, auth or upload code at all. Set `OGARI_SHORT_LISTEN=off` to serve both from one port.

## Quick start (Docker)

```sh
cp .env.example .env          # fill in URLs and B2 credentials
mkdir data && sudo chown 1000:1000 data
docker compose up -d          # published image; self-build: add -f compose.yaml -f compose.build.yaml --build
docker compose logs ogari     # shows the temporary admin password if OGARI_ADMIN_PASSWORD is empty
```

Then point your reverse proxy at `127.0.0.1:4567` (panel) and `127.0.0.1:4568` (shortener),
see [docs/reverse-proxy.md](docs/reverse-proxy.md). Allow large request bodies
(nginx `client_max_body_size 3g;`).

## Quick start (binary)

```sh
cargo build --release          # on small machines: cargo build --release -j 1
set -a; . ./.env; set +a
./target/release/ogari serve
```

## Commands

| Command | What it does |
|---|---|
| `ogari serve` | Run both listeners. |
| `ogari user add <name> [--admin]` | Create a user; prints a temporary password (must be changed at first login). |
| `ogari user reset <name>` | New temporary password. |
| `ogari user quota <name> <10G\|unlimited\|default>` | Set a quota. |
| `ogari user enable\|disable <name>`, `ogari user list` | Manage accounts. |
| `ogari import v6 <database.sqlite> …` | Import chibisafe v6. See [docs/migration.md](docs/migration.md). |
| `ogari import chhoto <urls.sqlite> --owner <user>` | Import chhoto-url links. |
| `ogari reconcile [--mark-missing] [--adopt-orphans --owner U] [--fix-thumbs] …` | Check that every bucket object maps to a record and vice versa; optional repairs. |
| `ogari thumbs backfill [--user U]` | Generate thumbnails for imported files. |
| `ogari db migrate` | Apply database migrations (also done by `serve`). |
| `ogari healthcheck` | Exit 0 if the local panel answers (used by the Docker healthcheck). |

## Configuration

Everything is configured with `OGARI_*` environment variables. [.env.example](.env.example)
lists them all with defaults. The important ones:

| Variable | Meaning |
|---|---|
| `OGARI_BASE_URL` | Dashboard/API URL. May include a path. |
| `OGARI_SHORT_URL` | Short-link URL. May include a path (`https://yyy.com/cd`). |
| `OGARI_PUBLIC_URL` | CDN URL that serves the bucket. |
| `OGARI_LISTEN` / `OGARI_SHORT_LISTEN` | `0.0.0.0:4567` / `0.0.0.0:4568`; `SHORT_LISTEN=off` merges them. |
| `OGARI_S3_*` | Endpoint, region, bucket, keys, `PREFIX` (empty = bucket root, like v6). |
| `OGARI_DEFAULT_QUOTA` | `0` (unlimited) or e.g. `10G`. |
| `OGARI_OIDC_*` | Optional single sign-on, see [docs/oidc.md](docs/oidc.md). |

## Security notes

- Passwords: argon2id. API keys: random 238-bit tokens stored as SHA-256.
- Sessions: random token in an `HttpOnly`, `SameSite=Lax`, `Secure` (`__Host-`/`__Secure-`)
  cookie scoped to the mount path; state-changing requests need a CSRF header **and** a
  matching `Origin`. Login and OIDC callbacks are rate limited per IP and per user.
- Public files reveal nothing about the uploader: the download name is the generated name
  (the original file name stays private in the dashboard), and photo metadata (EXIF, XMP,
  IPTC: GPS, device serials, timestamps, author) is stripped losslessly from JPEG, PNG and
  WebP, keeping only orientation and colour profile (`OGARI_STRIP_METADATA`). Direct
  uploads are cleaned in the browser with byte-identical results.
- Uploaded HTML/SVG/XML/JS/CSS is stored as `text/plain`, so nothing can execute from your
  public domain. Also add the response headers from [docs/deploy.md](docs/deploy.md) on
  whatever serves `PUBLIC_URL`.
- Direct uploads: the server picks the name, signs the content type and exact size into
  the URL, reserves quota first and checks the object (HEAD) before recording it.
- Deletes: the object and thumbnail are removed first, then the record; the CDN cache is
  purged when a purge hook is configured (generic webhook, or built-in providers). An intent log makes interrupted uploads/deletes recover on restart.
- B2 keeps old file versions by default; set the lifecycle rule **Keep only the last version**.

## Documentation

- [docs/deploy.md](docs/deploy.md): bucket, CORS, CDN (any), `.env`, cutover checklist
- [docs/migration.md](docs/migration.md): chibisafe v6 and chhoto-url imports
- [docs/reverse-proxy.md](docs/reverse-proxy.md): Caddy and nginx, root and sub-path
- [docs/oidc.md](docs/oidc.md): single sign-on (Gitea/Forgejo, GitLab, Authentik, …)
- [docs/api.md](docs/api.md): HTTP API and ShareX

## Development

```sh
nice cargo build -j 1
nice cargo clippy -j 1 --all-targets
nice cargo test -j 1
```

Tests include AWS SigV4 reference vectors, a backend-agnostic database conformance suite,
and end-to-end tests that run the real server against an in-process mock S3 and mock
OpenID provider.

Code layout: `src/domain` (pure rules) ← `src/db`, `src/storage` ← `src/services` ←
`src/http`, `src/cli`. SQL lives only in `src/db`; the database is designed so PostgreSQL
and MariaDB backends can be added later (see `src/db/mod.rs`).

## License

MIT. Written from scratch; no code, styles or word lists are taken from other projects.
