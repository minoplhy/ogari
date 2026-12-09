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

## One port instead of two

`OGARI_SHORT_LISTEN=off` mounts the shortener on the panel port under the `OGARI_SHORT_URL`
path. Requests are matched by Host when the two URLs use different hosts. Startup refuses
a dashboard and shortener that share both host and path.
