# HTTP API

All paths are relative to `OGARI_BASE_URL` (e.g. `https://cbs.example.com/api/files`).

**Authentication.** Use either:
- `x-api-key: og_…` (or `Authorization: Bearer og_…`). Create keys on the Account page.
- The browser session cookie. Every non-GET request then also needs `x-csrf-token`, taken
  from `GET /api/me`.

**Errors** are `{"error": {"code": "snake_case", "message": "…"}}`. Lists are
`{"items": […], "page": 1, "per_page": 50, "total": 123}`. Times are unix seconds.

## Files

| Method & path | Notes |
|---|---|
| `POST /api/files` | multipart, field `file`. Returns `{url, name, deletionUrl, thumbnailUrl, size, type, original}`. |
| `GET /api/files?page&per_page&q&all=1` | Your files (`all=1`: everyone's, admins only). |
| `DELETE /api/files/{name}` | Owner or admin. |
| `POST /api/files/delete` | `{"names": [...]}` (max 500) → `{deleted, failed}`. |
| `PATCH /api/files/{name}` | `{"original": "new name.png"}`: rename the **private** display name (dashboard and API only). The public file and its link keep the generated name. |
| `POST /api/files/{name}/thumbnail` | Regenerate the thumbnail → `202 {queued, thumbnailUrl}`. `400 not_thumbnailable` if the type needs ffmpeg. |
| `POST /api/files/{name}/quarantine` | Admins only: move the file to `quarantine/<name>`, hidden from its owner and from old links. |
| `POST /api/files/{name}/unquarantine` | Admins only: move it back. |
| `GET <base>/delete/{token}` | Confirmation page. `POST` the same URL to delete; no login needed. |

Errors: `413 too_large` (over `OGARI_MAX_UPLOAD_MB`), `403 quota_exceeded`.

`thumbnailUrl` points at `<base>/thumbs/<name>.jpg` (local thumbnails, served by the panel)
or at `PUBLIC_URL/thumbs/<name>.jpg` (bucket thumbnails).

### Direct uploads (dashboard)

These endpoints are used by the dashboard when `OGARI_UPLOAD_MODE=direct`. They need a
browser session and CSRF; API keys get `403 session_required`. Use `POST /api/files`
from scripts.

| Method & path | Notes |
|---|---|
| `POST /api/files/direct` | `{"name", "size", "type"?}` → `{id, name, url?, headers, multipart?, expiresAt}`. Quota is reserved now. `409 direct_disabled` in proxy mode. |
| `PUT <url>` (to the bucket) | Small files: send exactly `headers` and a body of exactly `size` bytes. |
| `POST /api/files/direct/{id}/parts` | `{"parts": [n, …]}` (max 50) → `{urls: [{n, url}]}`, for multipart uploads. `multipart` = `{partSize, parts, urls}` holds the first batch. |
| `POST /api/files/direct/{id}/complete` | `{}`, or `{"parts": [{"n", "etag"}, …]}` for multipart. The object is checked (HEAD: size and type) and recorded. Returns the same as `POST /api/files`. Errors: `upload_incomplete`, `upload_mismatch`. |
| `DELETE /api/files/direct/{id}` | Cancel; the object or multipart upload is removed. |

### chibisafe v6 compatibility

`POST /api/upload` with `x-api-key` and a multipart file returns
`{name, uuid, url, identifier, publicUrl, thumb, deletionUrl, …}`, so old ShareX configs
keep working. v6's chunked and "network storage" upload modes (used only by the old v6
website) return `400 unsupported_v6_mode`.

## Links

| Method & path | Notes |
|---|---|
| `POST /api/links` | `{"url": "https://…", "slug": "optional"}` → `{slug, url, shortUrl, hits, …}`. |
| `GET /api/links?page&per_page&q&all=1` | |
| `PATCH /api/links/{slug}` | `{"url": "https://…"}` |
| `DELETE /api/links/{slug}` | |

Custom slugs: `a-z 0-9 - _`, 1–64 characters. Destinations must be absolute `http(s)` URLs,
at most 2048 characters. Redirects come from the shortener: `<OGARI_SHORT_URL>/{slug}` → 308
(or 307 with `OGARI_REDIRECT_METHOD=TEMPORARY`).

## Account

`GET /api/me` · `POST /api/me/password {current, new}` · `GET/POST /api/me/keys` ·
`DELETE /api/me/keys/{id}` · `POST /api/me/sharex {"kind": "files"|"links"}` (returns a
ShareX config with a new key) · `GET /api/me/identities` · `DELETE /api/me/identities/{id}`.

## Admin

`GET /api/admin/users` · `POST /api/admin/users {username, isAdmin, quota}` (returns
`tempPassword`) · `PATCH /api/admin/users/{id} {isAdmin?, enabled?, quota?}`. For `quota`:
`null` = default, `0` = unlimited, n = bytes. Also `POST /api/admin/users/{id}/reset` ·
`GET /api/admin/storage` · `POST /api/admin/storage/check`.

## Health

`GET /api/health` → `{"status": "ok", "version": "…", "db": "sqlite"}` (no auth, does not touch storage).

## ShareX

Account → **Download file uploader (.sxcu)** or **URL shortener (.sxcu)**. Each download
creates its own API key, which you can revoke on the same page.
