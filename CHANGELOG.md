# Changelog

All notable changes are documented here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Security
- **Public files no longer reveal the uploader's file name.** The object's
  `Content-Disposition` used the original name; it now uses the generated name everywhere
  (uploads, direct uploads, quarantine moves, import). Renaming a file is private to the
  dashboard and no longer touches the object. Objects uploaded before this change keep
  their old header until re-uploaded.
- **Photo metadata is stripped** (`OGARI_STRIP_METADATA`, on by default): EXIF, XMP,
  IPTC, comments and PNG text chunks are removed losslessly from JPEG, PNG and WebP,
  keeping only orientation and the ICC profile. Direct uploads are cleaned in the browser
  (`strip.js`, byte-identical to the server). Broken files claiming to be these formats
  are refused (`400 bad_image`).

### Added
- Files and Links pages keep their place in the URL (`?page=&per_page=&q=&all=`): refresh,
  Back/Forward and shared links land on the exact page. Page size is selectable
  (24/48/96/192, remembered per browser), and the pager is numbered with real links and a
  "go to page" box.
- Thumbnails honour EXIF orientation (phone photos are no longer sideways).
- Edit files from the dashboard (and API): rename the download name, regenerate the
  thumbnail, and for admins quarantine or release. Moves are crash-safe.
- `-ffmpeg` image variant (`latest-ffmpeg`, `dev-ffmpeg`, …): thumbnails for video, AVIF,
  HEIC/HEIF and TIFF.
- `ogari thumbs backfill --rebuild` remakes older thumbnails in the new format.
- Paging no longer waits for thumbnails: the old page's image downloads are cancelled,
  the next page's list is requested first, and the following page is prefetched.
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
- Thumbnails are 360×270, cropped to the tile's 4:3 shape, and encoded as progressive
  4:2:0 JPEGs with optimized Huffman tables: noticeably smaller files. Each generation gets
  a fresh key (`thumbs/<name>.t2-<tag>.jpg`), so caches never serve a stale thumbnail.
- **Content-Security-Policy is now opt-in** (`OGARI_CSP=on` or a custom policy): two CSPs
  (OGARI plus a proxy) combine and blocked direct uploads. When on, `connect-src` is taken
  from a real presigned URL.
- The Dockerfile builds for the platform it runs on (no `TARGET` build arg).
- `OGARI_CLOUDFLARE_ZONE_ID` / `OGARI_CLOUDFLARE_API_TOKEN` are replaced by
  `OGARI_CDN_PURGE=cloudflare`, `OGARI_CDN_PURGE_ZONE` and `OGARI_CDN_PURGE_TOKEN`.
- Docs no longer assume a particular CDN.

### Fixed
- OIDC login with a Gitea served under a sub-path: its discovery document uses
  root-relative URLs (`"issuer": "/git/"`). These are now resolved against the issuer's
  own host before the issuer check, instead of failing with "issuer mismatch".

### Security
- `cookie` 0.16 → 0.18.3 (actix-web `cookies-0_18`): RUSTSEC-2026-0594. OGARI never used
  private cookies, so it was not exploitable, but the audit is clean now.
- `rusqlite` 0.37 → 0.43, bundling `libsqlite3-sys` 0.40: RUSTSEC-2026-0459 (SQLite CVE).
