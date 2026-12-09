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
- Release workflow: version tags publish multi-arch (amd64, arm64) images to
  `ghcr.io/minoplhy/ogari`.

### Changed
- The Dockerfile builds for the platform it runs on (no `TARGET` build arg).
