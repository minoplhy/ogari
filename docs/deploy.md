# Deploying OGARI

## 1. Bucket (Backblaze B2 or any S3-compatible storage)

The examples use B2; any S3-compatible service works the same way.

1. Bucket type **Public** (files are served from `OGARI_PUBLIC_URL` without signing).
2. **B2: Lifecycle settings → Keep only the last version.** Without it, deleting a file only
   hides it: it stays stored (and billed), and old versions remain fetchable by version id.
   `ogari reconcile` warns when it sees hidden versions.
3. Application key restricted to this bucket, read and write. Note:
   - S3 endpoint, e.g. `s3.eu-central-003.backblazeb2.com` → `OGARI_S3_ENDPOINT`
   - region, e.g. `eu-central-003` → `OGARI_S3_REGION`
   - download URL, e.g. `https://f003.backblazeb2.com/file/<bucket>` (for `PUBLIC_URL`)

### CORS rule for direct uploads

With `OGARI_UPLOAD_MODE=direct` (the default) the dashboard uploads straight to the bucket,
so the bucket must accept browser `PUT`s from the dashboard's origin. ShareX and the API
don't need this.

B2 (CLI). This **replaces** the bucket's CORS rules, so include any rules you already have:

```sh
b2 bucket update <bucket> allPublic --cors-rules '[{
  "corsRuleName": "ogari-direct-upload",
  "allowedOrigins": ["https://cbs.example.com"],
  "allowedOperations": ["s3_put"],
  "allowedHeaders": ["content-type", "cache-control", "content-disposition"],
  "exposeHeaders": ["ETag"],
  "maxAgeSeconds": 3600
}]'
```

Other S3 services (`aws s3api put-bucket-cors`, MinIO, R2, …) use the same values:

- **AllowedOrigins:** the scheme and host of `OGARI_BASE_URL`, without a path
- **AllowedMethods:** `PUT`
- **AllowedHeaders:** `content-type`, `cache-control`, `content-disposition`
- **ExposeHeaders:** `ETag` (needed for files above `OGARI_MULTIPART_THRESHOLD_MB`)

OGARI checks this rule at startup and from the admin **Storage** page ("Run check now").
Until it passes, dashboard uploads automatically fall back to going through the server,
and a notice says so. To keep every upload on the server, set `OGARI_UPLOAD_MODE=proxy`.

What direct mode does not change: the server still picks the file name, signs the content
type and exact size into the URL (dangerous types stay `text/plain`), reserves the quota
first, and verifies the object with HEAD before recording it. URLs expire after
`OGARI_DIRECT_URL_TTL_MIN` (default 60). Unfinished uploads are aborted and removed.

## 2. CDN in front of the bucket (optional)

`OGARI_PUBLIC_URL` can be any URL that serves bucket objects by key: a CDN, a caching
proxy, or the bucket's own download URL. OGARI never talks to it, except for the optional
purge hook. Whatever you use, it should:

1. **Map** `PUBLIC_URL/<key>` → the bucket object `<key>` (keys sit at the bucket root, or
   under `OGARI_S3_PREFIX`). chibisafe v6 used the same layout, so old links keep working.
2. **Honour the origin `Cache-Control`.** OGARI sets `public, max-age=31536000, immutable`;
   names are never reused.
3. **Add response headers** so anything opened from that domain stays inert, even if a
   dangerous type slipped through:
   - `X-Content-Type-Options: nosniff`
   - `Content-Security-Policy: sandbox`
4. **Optionally purge on delete**, so deleted files leave the cache at once
   (`OGARI_CDN_PURGE`, below).

Examples (alphabetical, pick one):

- **Bunny:** a pull zone with origin `https://f003.backblazeb2.com/file/<bucket>`. Add the
  two headers with an edge rule ("Set response header"). Purge: `OGARI_CDN_PURGE=bunny`
  plus `OGARI_CDN_PURGE_TOKEN=<account API key>`.
- **Cloudflare:** a proxied `CNAME share → f003.backblazeb2.com`, plus:
  - a URL rewrite of the path to `concat("/file/<bucket>", http.request.uri.path)`
  - a cache rule that uses the origin TTL
  - a response-header transform rule for the two headers

  Purge: `OGARI_CDN_PURGE=cloudflare`, `OGARI_CDN_PURGE_ZONE=<zone id>`,
  `OGARI_CDN_PURGE_TOKEN=<token with Cache Purge>`.
- **No CDN:** `OGARI_PUBLIC_URL=https://f003.backblazeb2.com/file/<bucket>`. Simple, but
  the two safety headers can't be added there, so prefer a domain you control.
- **Your own proxy** (nginx shown; Caddy works the same way with `reverse_proxy` plus
  `header`):

  ```nginx
  proxy_cache_path /var/cache/ogari keys_zone=ogari:10m max_size=20g inactive=30d;
  server {
      server_name share.example.com;
      location / {
          proxy_pass https://f003.backblazeb2.com/file/<bucket>/;
          proxy_set_header Host f003.backblazeb2.com;
          proxy_ssl_server_name on;
          proxy_cache ogari;
          proxy_cache_valid 200 30d;
          add_header X-Content-Type-Options nosniff always;
          add_header Content-Security-Policy sandbox always;
      }
  }
  ```

**Any other CDN** can purge through the generic hook. With `OGARI_CDN_PURGE=webhook`, OGARI
sends `POST <OGARI_CDN_PURGE_URL>` with `{"urls": ["https://share.example.com/aB3x.png", …]}`
and `Authorization: Bearer <OGARI_CDN_PURGE_TOKEN>`. A few lines of script can forward that
to any provider's API. Purges are best effort: failures are logged and never block a delete.

### Privacy of public files

- **File names:** the public object's download name is always the generated name
  (`aB3xQ9.png`). The uploader's original file name is kept privately, for the dashboard
  only, and can be changed in the Edit dialog without touching the public file.
- **Photo metadata:** with `OGARI_STRIP_METADATA=true` (the default), EXIF, XMP, IPTC,
  comments and PNG text chunks are removed from JPEG, PNG and WebP uploads. This is
  lossless: the pixels are untouched. Orientation (so photos aren't sideways) and the ICC
  colour profile are kept. Dashboard direct uploads are cleaned in the browser, with
  output byte-identical to the server's. A file that claims to be one of these formats but
  can't be parsed is refused, never stored as-is.
- **Not stripped:** GIF, HEIC/HEIF, AVIF, TIFF and video are stored as uploaded.
- **Files uploaded before this change** keep their metadata and their original-name
  `Content-Disposition` until they are re-uploaded. No automatic rewrite is done.

### Thumbnails

Thumbnails are 360×270 progressive JPEGs, cropped to the dashboard tile's 4:3 shape. Each
one gets a fresh key (`thumbs/<name>.t2-<tag>.jpg`), so a regenerated thumbnail is a new
URL and long-lived caches never show a stale one.

- **Where:** `OGARI_THUMB_STORAGE=local` (the default) keeps them in `DATA_DIR/thumbs`,
  served by the panel at `<BASE_URL>/thumbs/…`, so include `./data` in your backups. With
  `s3` they go to the bucket and are served from `PUBLIC_URL`. To switch later, run
  `ogari thumbs relocate --to local|s3` and change the variable. Each file remembers where
  its thumbnail lives.
- **Which types:** the default image thumbnails JPEG, PNG, GIF, WebP and BMP. **Video,
  AVIF, HEIC/HEIF and TIFF need the `-ffmpeg` image** (or `OGARI_FFMPEG_PATH` pointing at an
  ffmpeg binary). After switching, run `ogari thumbs backfill` to fill in the ones that
  were missing.
- **Older thumbnails** (made before 0.2 at `thumbs/<name>.jpg`) keep working.
  `ogari thumbs backfill --rebuild` remakes them in the lighter format and deletes the old
  copies. It's safe to run again.
- **Per file:** the dashboard's **Edit** dialog can regenerate one thumbnail, rename the
  download name, and (for admins) quarantine or release a file.

## 3. `.env`

Copy `.env.example`. The three URLs must differ:

- `OGARI_BASE_URL`: keep the **old chibisafe v6 domain** (e.g. `https://cbs.example.com`) so
  old ShareX configs (`/api/upload`) and old `https://cbs.example.com/<name>` links keep working.
- `OGARI_SHORT_URL`: exactly the **old chhoto-url `site_url`**, path included.
- `OGARI_PUBLIC_URL`: the CDN domain (the old v6 `S3PublicUrl`).
- `OGARI_S3_PREFIX` empty (bucket root, same as v6). `OGARI_TRUST_PROXY=true` behind a proxy.

## 4. Start

Published image (`compose.yaml`; pick the tag with `OGARI_TAG` in `.env`).

The container runs as uid:gid `1000:1000`, and `./data` must be writable by it. Create the
folder before the first start, because Docker would otherwise create it as root and OGARI
stops with "Permission denied". Use either `sudo chown 1000:1000 data` (below) or, without
sudo, `OGARI_UID=$(id -u)` and `OGARI_GID=$(id -g)` in `.env` so it runs as you.

```sh
mkdir data && sudo chown 1000:1000 data
docker compose pull
docker compose up -d
docker compose logs ogari | grep -i password    # temporary admin password, if generated
```

Or build it yourself from this checkout (`compose.build.yaml` layers a local build over
`compose.yaml`; the result is tagged `ogari:local`):

```sh
docker compose -f compose.yaml -f compose.build.yaml up -d --build
```

With a self-built image, use the same `-f compose.yaml -f compose.build.yaml` for the
`docker compose run …` commands below.

Both ports are published on `127.0.0.1` only. Configure the proxy:
[reverse-proxy.md](reverse-proxy.md).

### Images

`ghcr.io/minoplhy/ogari`, multi-arch (`linux/amd64`, `linux/arm64`), in two variants:

- **default:** a static binary in an empty `scratch` image (smallest, nothing else inside)
- **`-ffmpeg`:** the same binary on Alpine with ffmpeg, which adds thumbnails for video,
  AVIF, HEIC/HEIF and TIFF

| Trigger | Image tags (each also with `-ffmpeg`) |
|---|---|
| push to `master` | `dev`, `sha-<short commit>` |
| git tag `v1.2.3` | `1.2.3`, `1.2`, `1`, `latest` |
| git tag `v1.2.3-rc.1` | `1.2.3-rc.1` only (pre-releases never move `latest`) |

Choose one in `.env`, e.g. `OGARI_TAG=latest-ffmpeg`. To build it yourself, uncomment
`target: ffmpeg` in `compose.build.yaml`.

Pin `X.Y` in production and update deliberately. `dev` follows `master` and can break.

**Releasing (maintainers):** `git tag v0.1.0 && git push origin v0.1.0`. The Docker workflow
(`.github/workflows/docker.yml`, also run for every push to `master`) runs the full CI first, then builds natively on amd64 and arm64 runners and publishes one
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
7. `docker compose run --rm ogari thumbs backfill` (thumbnails are made from the imported
   originals into `OGARI_THUMB_STORAGE`)
8. `docker compose start`, then switch the proxies of the old domains to OGARI.
9. Check the admin **Storage** page (or `ogari reconcile`).
10. Later: remove the chibisafe v7 copies with
    `ogari reconcile --delete-orphans --include-legacy --yes-delete --dry-run` (then without
    `--dry-run`), and retire the patched v7 `s3Storage.ts` mount.

Uploads made in chibisafe v7 **after** the v6→v7 migration are not imported. Re-upload them
or keep v7 read-only until they are no longer needed.
