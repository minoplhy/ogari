# Deploying OGARI

## 1. Backblaze B2

1. Bucket type **Public**.
2. **Lifecycle settings → Keep only the last version.** Without it, deleting a file only
   hides it: it stays stored (and billed), and old versions remain fetchable by version id.
   `ogari reconcile` warns when it sees hidden versions.
3. Application key restricted to this bucket, read and write. Note:
   - S3 endpoint, e.g. `s3.eu-central-003.backblazeb2.com` → `OGARI_S3_ENDPOINT`
   - region, e.g. `eu-central-003` → `OGARI_S3_REGION`
   - download host, e.g. `f003.backblazeb2.com` (for the CDN below)

No bucket CORS is needed: browsers upload to OGARI, never straight to B2.

## 2. Cloudflare (CDN for `OGARI_PUBLIC_URL`)

Skip what you already have from chibisafe v6 (`S3PublicUrl`); file keys are unchanged.

- DNS: `CNAME share → f003.backblazeb2.com`, proxied.
- Transform Rule → Rewrite URL → path: `concat("/file/<bucket>", http.request.uri.path)`.
- Cache Rule: eligible for cache, edge TTL from the origin `Cache-Control`
  (OGARI sets `public, max-age=31536000, immutable`).
- **Transform Rule → Modify response header** on the CDN host. These headers make
  anything opened from the CDN inert even if a dangerous type slipped through:
  - `X-Content-Type-Options: nosniff`
  - `Content-Security-Policy: sandbox`
- Optional: API token with **Zone → Cache Purge** → `OGARI_CLOUDFLARE_ZONE_ID` and
  `OGARI_CLOUDFLARE_API_TOKEN`, so deleted files disappear from the cache at once.

## 3. `.env`

Copy `.env.example`. The three URLs must differ:

- `OGARI_BASE_URL`: keep the **old chibisafe v6 domain** (e.g. `https://cbs.example.com`) so
  old ShareX configs (`/api/upload`) and old `https://cbs.example.com/<name>` links keep working.
- `OGARI_SHORT_URL`: exactly the **old chhoto-url `site_url`**, path included.
- `OGARI_PUBLIC_URL`: the CDN domain (the old v6 `S3PublicUrl`).
- `OGARI_S3_PREFIX` empty (bucket root, same as v6). `OGARI_TRUST_PROXY=true` behind a proxy.

## 4. Start

```sh
mkdir data && sudo chown 1000:1000 data
docker compose pull                              # or: docker compose build  (from source)
docker compose up -d
docker compose logs ogari | grep -i password    # temporary admin password, if generated
```

Both ports are published on `127.0.0.1` only. Configure the proxy:
[reverse-proxy.md](reverse-proxy.md).

### Images

`ghcr.io/minoplhy/ogari`, multi-arch (`linux/amd64`, `linux/arm64`), static binary in a
`scratch` image. Each version tag produces:

| Git tag | Image tags |
|---|---|
| `v1.2.3` | `1.2.3`, `1.2`, `1`, `latest` |
| `v1.2.3-rc.1` | `1.2.3-rc.1` only (pre-releases never move `latest`) |

Pin `X.Y` in production and update deliberately.

**Releasing (maintainers):** `git tag v0.1.0 && git push origin v0.1.0`. The Release workflow
runs the full CI first, then builds natively on amd64 and arm64 runners and publishes one
manifest. After the very first push the GHCR package is **private**: make it public under
the repository's *Packages → ogari → Package settings* if anyone should pull it without
logging in.

## 5. Cutover checklist

1. Stop chibisafe v7 and chhoto-url (so nothing changes during the import).
2. Copy the v6 `database.sqlite` and the chhoto `urls.sqlite` into `./data/`.
3. `docker compose stop`
4. `docker compose run --rm ogari import v6 /data/database.sqlite --dry-run`
5. `docker compose run --rm ogari import v6 /data/database.sqlite --fix-content-types`
   (save the printed temporary passwords and hand them out)
6. `docker compose run --rm ogari import chhoto /data/urls.sqlite --owner <user>`
7. `docker compose run --rm ogari thumbs backfill`
8. `docker compose start`, then switch the proxies of the old domains to OGARI.
9. Check the admin **Storage** page (or `ogari reconcile`).
10. Later: remove the chibisafe v7 copies with
    `ogari reconcile --delete-orphans --include-legacy --yes-delete --dry-run` (then without
    `--dry-run`), and retire the patched v7 `s3Storage.ts` mount.

Uploads made in chibisafe v7 **after** the v6→v7 migration are not imported. Re-upload them
or keep v7 read-only until they are no longer needed.
