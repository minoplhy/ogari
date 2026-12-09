# Changelog

All notable changes are documented here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- File host: uploads through the server into S3/B2, permanent CDN links, delete links,
  quotas with in-flight reservations, thumbnails (built-in images, optional ffmpeg).
- URL shortener on its own listener, readable or UID slugs, hit counter only.
- Dashboard (files, links, account, users, storage health), ShareX configs for files and links.
- chibisafe v6 compatible `POST /api/upload`; legacy `<base>/<name>` redirects to the CDN.
- Importers: `ogari import v6` (users, API keys, files, quotas) and `ogari import chhoto`.
- `ogari reconcile`: bucket ⇄ database consistency report with opt-in repairs.
- Generic OpenID Connect login (linked identities only), optional password-login switch.
- Sub-path support for both the panel and the shortener.
- GitHub CI (rustfmt, clippy, tests, MSRV 1.89, cargo audit, Docker build check) and
  Dependabot for crates, actions and the base image.
- Docker workflow: multi-arch (amd64, arm64) images on `ghcr.io/minoplhy/ogari`, `dev` and
  `sha-…` for every push to `master`, semver tags and `latest` for releases.
- `compose.yaml` runs the published image (`OGARI_TAG`); `compose.build.yaml` layers a
  self-build on top.
- Direct dashboard uploads (`OGARI_UPLOAD_MODE=direct`, default): the browser uploads
  straight to the bucket with presigned URLs, including multipart for big files. It falls
  back to the server automatically when the bucket has no CORS rule. Name, content type and
  size are signed by the server; quota is reserved first; objects are verified before they
  are recorded; abandoned uploads are aborted.
- Thumbnail storage choice `OGARI_THUMB_STORAGE=local|s3` (default `local`, served by the
  panel at `<base>/thumbs/`), and `ogari thumbs relocate --to local|s3`. Reconcile checks
  local thumbnails too.
- CDN-neutral cache purge: `OGARI_CDN_PURGE=none|webhook|cloudflare|bunny`.

### Changed
- The Dockerfile builds for the platform it runs on (no `TARGET` build arg).
- `OGARI_CLOUDFLARE_ZONE_ID` / `OGARI_CLOUDFLARE_API_TOKEN` are replaced by
  `OGARI_CDN_PURGE=cloudflare`, `OGARI_CDN_PURGE_ZONE` and `OGARI_CDN_PURGE_TOKEN`.
- Docs no longer assume a particular CDN.

### Security
- `cookie` 0.16 → 0.18.3 (actix-web `cookies-0_18`): RUSTSEC-2026-0594. OGARI never used
  private cookies, so it was not exploitable, but the audit is clean now.
- `rusqlite` 0.37 → 0.43, bundling `libsqlite3-sys` 0.40: RUSTSEC-2026-0459 (SQLite CVE).
