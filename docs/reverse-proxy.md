# Reverse proxy

OGARI listens on two local ports: **4567** (panel) and **4568** (shortener). Pass paths
**unchanged** (no prefix stripping) and set `OGARI_TRUST_PROXY=true`. Uploads go through
the panel, so allow bodies at least as large as `OGARI_MAX_UPLOAD_MB`.

## Caddy: panel at a domain root, shortener under a path

```caddyfile
cbs.example.com {
	request_body {
		max_size 3GB
	}
	reverse_proxy 127.0.0.1:4567
}

yyy.example.com {
	handle /cd/* {
		reverse_proxy 127.0.0.1:4568
	}
	# … the rest of yyy.example.com
}
```

`.env`: `OGARI_BASE_URL=https://cbs.example.com`, `OGARI_SHORT_URL=https://yyy.example.com/cd`.

## Caddy: panel under a sub-path

```caddyfile
xx.example.com {
	handle /ogaripanel* {
		request_body {
			max_size 3GB
		}
		reverse_proxy 127.0.0.1:4567
	}
}
```

`.env`: `OGARI_BASE_URL=https://xx.example.com/ogaripanel`.

If the panel moves off the old chibisafe domain root, keep old ShareX configs and old
`/<name>` links working by forwarding them:

```caddyfile
cbs.example.com {
	handle /api/upload {
		rewrite * /ogaripanel/api/upload
		reverse_proxy 127.0.0.1:4567
	}
	handle {
		rewrite * /ogaripanel{uri}
		reverse_proxy 127.0.0.1:4567
	}
}
```

## nginx

```nginx
server {
    server_name cbs.example.com;
    listen 443 ssl;
    http2 on;                             # see "HTTP/2" below
    client_max_body_size 3g;
    proxy_request_buffering off;          # stream uploads to OGARI
    location / {
        proxy_pass http://127.0.0.1:4567;  # no trailing slash: path passes unchanged
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_read_timeout 600s;
    }
}

server {
    server_name yyy.example.com;
    location /cd/ {
        proxy_pass http://127.0.0.1:4568;
        proxy_set_header Host $host;
    }
}
```

For a sub-path panel use `location /ogaripanel/ { proxy_pass http://127.0.0.1:4567; … }`.

## HTTP/2

Serve the panel over HTTP/2 or HTTP/3. Over HTTP/1.1 a browser opens only about 6
connections per host, so a page of thumbnails competes with the dashboard's own requests.
The dashboard already cancels the old page's thumbnails and asks for the next page first,
but HTTP/2 removes the limit entirely. Caddy uses HTTP/2 and HTTP/3 by default. In nginx
add `http2 on;` to the `listen … ssl` server.

## Security headers (Content-Security-Policy)

OGARI always sends `X-Content-Type-Options`, `X-Frame-Options: DENY`, `Referrer-Policy`,
`Cross-Origin-Opener-Policy` and `Permissions-Policy`. It does **not** send a
Content-Security-Policy unless you ask for one, because proxies and CDNs often add their
own, and **browsers enforce every CSP header at once**. Two policies quietly combine, and
features break: for example, direct uploads to the bucket fail when one policy doesn't
allow the bucket's origin.

Set CSP in exactly one place:

- **In OGARI:** `OGARI_CSP=on` sends a hardened policy that already allows
  `OGARI_PUBLIC_URL` (images, video) and the bucket's upload origin (`connect-src`). For
  extra upload or API origins, list them in `OGARI_CSP_CONNECT_EXTRA`, space-separated.
  `OGARI_CSP=<policy>` sends your own policy verbatim.
- **In the proxy:** for example, for a panel at `cbs.example.com`, files at
  `share.example.com` and a B2 bucket in `eu-central-003`:

  ```
  default-src 'self'; script-src 'self'; style-src 'self';
  img-src 'self' data: blob: https://share.example.com/;
  media-src 'self' blob: https://share.example.com/;
  connect-src 'self' https://s3.eu-central-003.backblazeb2.com;
  object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'
  ```

  `connect-src` must contain the scheme and host of `OGARI_S3_ENDPOINT`, or with
  `OGARI_S3_PATH_STYLE=false` `https://<bucket>.<endpoint>`. Otherwise dashboard uploads
  fall back to going through the server.

## One port instead of two

`OGARI_SHORT_LISTEN=off` mounts the shortener on the panel port under the `OGARI_SHORT_URL`
path. Requests are matched by Host when the two URLs use different hosts. Startup refuses
a dashboard and shortener that share both host and path.
