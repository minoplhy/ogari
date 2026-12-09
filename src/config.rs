// SPDX-License-Identifier: MIT
//! Configuration from `OGARI_*` environment variables, validated once at startup.
//!
//! All three public URLs may carry a path (`https://xx.com/ogaripanel`), so the whole
//! application is sub-path friendly. URLs handed to clients are always built from these
//! values, never from the request's Host header.

use std::collections::HashMap;
use std::path::PathBuf;

pub use crate::domain::thumb::ThumbStore;
use crate::util::parse_size;

/// A parsed public URL such as `https://xx.com/ogaripanel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl {
    /// Normalized URL without trailing slash.
    pub full: String,
    /// `scheme://host[:port]`.
    pub origin: String,
    /// `host[:port]`, lowercase.
    pub host: String,
    /// Mount path without trailing slash: `""` for the root, else `/a/b`.
    pub path: String,
    pub https: bool,
}

impl PublicUrl {
    pub fn parse(name: &str, raw: &str) -> Result<Self, String> {
        let u = url::Url::parse(raw.trim()).map_err(|e| format!("{name}: invalid URL ({e})"))?;
        let https = match u.scheme() {
            "https" => true,
            "http" => false,
            s => return Err(format!("{name}: scheme must be http or https, got {s}")),
        };
        let host = u
            .host_str()
            .ok_or_else(|| format!("{name}: missing host"))?
            .to_lowercase();
        if u.query().is_some() || u.fragment().is_some() || !u.username().is_empty() {
            return Err(format!(
                "{name}: must not contain a query, fragment or credentials"
            ));
        }
        let host = match u.port() {
            Some(p) => format!("{host}:{p}"),
            None => host,
        };
        let path = u.path().trim_end_matches('/').to_string();
        if path.contains("//") || path.contains("/../") || path.ends_with("/..") {
            return Err(format!("{name}: invalid path"));
        }
        let origin = format!("{}://{host}", u.scheme());
        Ok(Self {
            full: format!("{origin}{path}"),
            origin,
            host,
            path,
            https,
        })
    }

    /// Absolute URL for a path relative to this mount point.
    pub fn join(&self, rel: &str) -> String {
        format!("{}/{}", self.full, rel.trim_start_matches('/'))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectMethod {
    Permanent,
    Temporary,
}

/// How the dashboard uploads files. API clients (`ShareX`, v6 compat) always use `Proxy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadMode {
    /// The browser uploads straight to the bucket with short-lived presigned URLs.
    Direct,
    /// The browser uploads to OGARI, which streams the file on to the bucket.
    Proxy,
}

impl UploadMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Proxy => "proxy",
        }
    }
}

/// Who sets `Content-Security-Policy`. Off by default: a proxy or CDN often sets its own,
/// and browsers enforce every CSP header at once, which breaks features in surprising ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CspMode {
    Off,
    /// OGARI's hardened policy, with the bucket upload origin allowed.
    Builtin,
    /// The operator's own policy string, sent verbatim on panel pages.
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlugStyle {
    Readable,
    Uid,
}

/// S3-compatible storage settings.
#[derive(Debug, Clone)]
pub struct S3Config {
    /// `https://s3.eu-central-003.backblazeb2.com` (no trailing slash).
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
    /// Key prefix: `""` (bucket root, same layout as chibisafe v6) or `dir/`.
    pub prefix: String,
}

/// How to purge the CDN in front of `OGARI_PUBLIC_URL` when files are deleted.
/// OGARI works with any CDN (or none); these are only the purge hooks it can call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdnPurge {
    /// `POST <url>` with `{"urls":[…]}` and an optional bearer token: wire up any CDN.
    Webhook { url: String, token: Option<String> },
    /// Cloudflare zone purge by URL.
    Cloudflare {
        zone: String,
        token: String,
        api_base: String,
    },
    /// Bunny.net purge by URL.
    Bunny { token: String, api_base: String },
}

impl CdnPurge {
    pub fn provider(&self) -> &'static str {
        match self {
            Self::Webhook { .. } => "webhook",
            Self::Cloudflare { .. } => "cloudflare",
            Self::Bunny { .. } => "bunny",
        }
    }
}

/// One `OpenID` Connect provider.
#[derive(Debug, Clone)]
pub struct OidcProviderConfig {
    pub id: String,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
}

/// Full runtime configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub base_url: PublicUrl,
    pub short_url: PublicUrl,
    /// CDN base for file links, without trailing slash.
    pub public_url: String,
    pub listen: String,
    /// `None` = merged mode (shortener mounted on the panel port).
    pub short_listen: Option<String>,
    pub workers: usize,
    pub data_dir: PathBuf,
    pub database_url: String,
    pub s3: Option<S3Config>,
    pub name_length: usize,
    pub mixed_case_names: bool,
    pub max_upload_bytes: u64,
    pub multipart_threshold: u64,
    pub part_size: u64,
    /// Default per-user quota in bytes; 0 = unlimited.
    pub default_quota: u64,
    pub trust_proxy: bool,
    pub redirect_method: RedirectMethod,
    pub short_cache_control: String,
    pub short_home: Option<String>,
    pub slug_style: SlugStyle,
    pub slug_length: usize,
    pub cdn_purge: Option<CdnPurge>,
    pub thumbnails: bool,
    pub thumb_storage: ThumbStore,
    pub upload_mode: UploadMode,
    /// Remove EXIF/XMP/IPTC from JPEG, PNG and WebP uploads (orientation and ICC kept).
    pub strip_metadata: bool,
    pub csp: CspMode,
    /// Extra `connect-src` origins for the built-in CSP.
    pub csp_connect_extra: Vec<String>,
    /// Lifetime of presigned upload URLs, in seconds.
    pub direct_url_ttl: u64,
    pub ffmpeg_path: Option<PathBuf>,
    pub thumb_max_alloc: u64,
    pub disable_password_login: bool,
    pub oidc: Vec<OidcProviderConfig>,
    pub reconcile_interval_hours: u64,
    /// Bucket key prefixes reconcile leaves alone (always includes `.well-known/`).
    pub reconcile_ignore: Vec<String>,
    pub admin_password: Option<String>,
    pub session_days: i64,
}

struct Env<'a> {
    get: &'a dyn Fn(&str) -> Option<String>,
}

impl Env<'_> {
    fn opt(&self, key: &str) -> Option<String> {
        (self.get)(&format!("OGARI_{key}"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }
    fn req(&self, key: &str) -> Result<String, String> {
        self.opt(key)
            .ok_or_else(|| format!("OGARI_{key} is required"))
    }
    fn bool(&self, key: &str, default: bool) -> Result<bool, String> {
        match self.opt(key).map(|v| v.to_ascii_lowercase()) {
            None => Ok(default),
            Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on" | "enable") => Ok(true),
            Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off" | "disable") => Ok(false),
            Some(v) => Err(format!("OGARI_{key}: expected true/false, got {v}")),
        }
    }
    fn num(&self, key: &str, default: u64) -> Result<u64, String> {
        self.opt(key).map_or(Ok(default), |v| {
            v.parse()
                .map_err(|_| format!("OGARI_{key}: expected a number, got {v}"))
        })
    }
}

impl Config {
    /// Load from the process environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(&|k| std::env::var(k).ok())
    }

    /// Load from a map (tests).
    pub fn from_map(map: &HashMap<String, String>) -> Result<Self, String> {
        Self::from_lookup(&|k| map.get(k).cloned())
    }

    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let env = Env { get };
        let base_url = PublicUrl::parse("OGARI_BASE_URL", &env.req("BASE_URL")?)?;
        let short_url = PublicUrl::parse("OGARI_SHORT_URL", &env.req("SHORT_URL")?)?;
        let public_url = PublicUrl::parse("OGARI_PUBLIC_URL", &env.req("PUBLIC_URL")?)?.full;
        if public_url == base_url.full || public_url == short_url.full {
            return Err(
                "OGARI_PUBLIC_URL must differ from OGARI_BASE_URL and OGARI_SHORT_URL".into(),
            );
        }
        if base_url.full == short_url.full {
            return Err("OGARI_BASE_URL and OGARI_SHORT_URL must differ".into());
        }

        let listen = env.opt("LISTEN").unwrap_or_else(|| "0.0.0.0:4567".into());
        let short_listen = match env.opt("SHORT_LISTEN") {
            Some(v) if v.eq_ignore_ascii_case("off") => None,
            Some(v) => Some(v),
            None => Some("0.0.0.0:4568".into()),
        };
        if short_listen.is_none()
            && base_url.host == short_url.host
            && base_url.path == short_url.path
        {
            return Err(
                "merged mode (OGARI_SHORT_LISTEN=off): dashboard and short URL \
                        must not share the same host and path"
                    .into(),
            );
        }
        if short_listen.as_deref() == Some(listen.as_str()) {
            return Err(
                "OGARI_LISTEN and OGARI_SHORT_LISTEN must differ (or set SHORT_LISTEN=off)".into(),
            );
        }

        let data_dir = PathBuf::from(env.opt("DATA_DIR").unwrap_or_else(|| "./data".into()));
        let database_url = env
            .opt("DATABASE_URL")
            .unwrap_or_else(|| format!("sqlite://{}", data_dir.join("ogari.db").display()));

        let s3 = Self::s3_from(&env)?;

        let slug_style = match env
            .opt("SLUG_STYLE")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("readable") => SlugStyle::Readable,
            Some("uid") => SlugStyle::Uid,
            Some(v) => {
                return Err(format!(
                    "OGARI_SLUG_STYLE: expected readable or uid, got {v}"
                ));
            }
        };
        let redirect_method = match env
            .opt("REDIRECT_METHOD")
            .map(|v| v.to_ascii_uppercase())
            .as_deref()
        {
            None | Some("PERMANENT") => RedirectMethod::Permanent,
            Some("TEMPORARY") => RedirectMethod::Temporary,
            Some(v) => return Err(format!("OGARI_REDIRECT_METHOD: unknown value {v}")),
        };
        let default_quota = match env.opt("DEFAULT_QUOTA") {
            None => 0,
            Some(v) if v.eq_ignore_ascii_case("unlimited") => 0,
            Some(v) => {
                parse_size(&v).ok_or_else(|| format!("OGARI_DEFAULT_QUOTA: bad size {v}"))?
            }
        };
        let cdn_purge = Self::cdn_purge_from(&env)?;
        let thumb_storage = match env.opt("THUMB_STORAGE") {
            None => ThumbStore::Local,
            Some(v) => ThumbStore::parse(&v)
                .ok_or_else(|| format!("OGARI_THUMB_STORAGE: expected local or s3, got {v}"))?,
        };
        let upload_mode = match env
            .opt("UPLOAD_MODE")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("direct") => UploadMode::Direct,
            Some("proxy") => UploadMode::Proxy,
            Some(v) => {
                return Err(format!(
                    "OGARI_UPLOAD_MODE: expected direct or proxy, got {v}"
                ));
            }
        };

        let mb = 1024 * 1024;
        let multipart_threshold = env.num("MULTIPART_THRESHOLD_MB", 200)?.max(5) * mb;
        let part_size = env.num("PART_SIZE_MB", 100)?.clamp(5, 5000) * mb;
        let name_length = env.num("NAME_LENGTH", 12)?.clamp(6, 64) as usize;
        let slug_length = env.num("SLUG_LENGTH", 8)?.clamp(4, 64) as usize;

        Ok(Self {
            oidc: Self::oidc_from(&env)?,
            base_url,
            short_url,
            public_url,
            listen,
            short_listen,
            workers: env.num("WORKERS", 2)?.clamp(1, 64) as usize,
            data_dir,
            database_url,
            s3,
            name_length,
            mixed_case_names: env.bool("MIXED_CASE_NAMES", true)?,
            max_upload_bytes: env.num("MAX_UPLOAD_MB", 3000)?.max(1) * mb,
            multipart_threshold,
            part_size,
            default_quota,
            trust_proxy: env.bool("TRUST_PROXY", false)?,
            redirect_method,
            short_cache_control: env
                .opt("SHORT_CACHE_CONTROL")
                .unwrap_or_else(|| "no-cache, private".into()),
            short_home: env.opt("SHORT_HOME"),
            slug_style,
            slug_length,
            cdn_purge,
            thumbnails: env.bool("THUMBNAILS", true)?,
            thumb_storage,
            upload_mode,
            strip_metadata: env.bool("STRIP_METADATA", true)?,
            csp: match env.opt("CSP") {
                None => CspMode::Off,
                Some(v)
                    if matches!(
                        v.to_ascii_lowercase().as_str(),
                        "off" | "false" | "0" | "no"
                    ) =>
                {
                    CspMode::Off
                }
                Some(v)
                    if matches!(v.to_ascii_lowercase().as_str(), "on" | "true" | "1" | "yes") =>
                {
                    CspMode::Builtin
                }
                Some(v) => CspMode::Custom(v),
            },
            csp_connect_extra: env
                .opt("CSP_CONNECT_EXTRA")
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect(),
            direct_url_ttl: env.num("DIRECT_URL_TTL_MIN", 60)?.clamp(5, 24 * 60) * 60,
            ffmpeg_path: env.opt("FFMPEG_PATH").map(PathBuf::from),
            thumb_max_alloc: env.num("THUMB_MAX_ALLOC_MB", 256)?.max(16) * mb,
            disable_password_login: env.bool("DISABLE_PASSWORD_LOGIN", false)?,
            reconcile_interval_hours: env.num("RECONCILE_INTERVAL_HOURS", 0)?,
            reconcile_ignore: {
                let mut v = vec![".well-known/".to_string()];
                for p in env.opt("RECONCILE_IGNORE").unwrap_or_default().split(',') {
                    let p = p.trim().trim_start_matches('/');
                    if !p.is_empty() && !v.iter().any(|x| x == p) {
                        v.push(p.to_string());
                    }
                }
                v
            },
            admin_password: env.opt("ADMIN_PASSWORD"),
            session_days: env.num("SESSION_DAYS", 14)?.clamp(1, 365) as i64,
        })
    }

    fn s3_from(env: &Env<'_>) -> Result<Option<S3Config>, String> {
        let Some(endpoint) = env.opt("S3_ENDPOINT") else {
            return Ok(None);
        };
        let endpoint = if endpoint.contains("://") {
            endpoint
        } else {
            format!("https://{endpoint}")
        };
        let ep = url::Url::parse(&endpoint).map_err(|e| format!("OGARI_S3_ENDPOINT: {e}"))?;
        if ep.host_str().is_none() || !matches!(ep.scheme(), "http" | "https") {
            return Err("OGARI_S3_ENDPOINT: must be http(s)://host[:port]".into());
        }
        let mut prefix = env
            .opt("S3_PREFIX")
            .unwrap_or_default()
            .trim_matches('/')
            .to_string();
        if !prefix.is_empty() {
            prefix.push('/');
        }
        Ok(Some(S3Config {
            endpoint: endpoint.trim_end_matches('/').to_string(),
            region: env.req("S3_REGION")?,
            bucket: env.req("S3_BUCKET")?,
            access_key: env.req("S3_ACCESS_KEY")?,
            secret_key: env.req("S3_SECRET_KEY")?,
            path_style: env.bool("S3_PATH_STYLE", true)?,
            prefix,
        }))
    }

    fn cdn_purge_from(env: &Env<'_>) -> Result<Option<CdnPurge>, String> {
        let kind = env
            .opt("CDN_PURGE")
            .map_or_else(|| "none".into(), |v| v.to_ascii_lowercase());
        let token = env.opt("CDN_PURGE_TOKEN");
        let need_token = || {
            token
                .clone()
                .ok_or_else(|| format!("OGARI_CDN_PURGE={kind} needs OGARI_CDN_PURGE_TOKEN"))
        };
        let api = |default: &str| {
            env.opt("CDN_PURGE_API_BASE")
                .unwrap_or_else(|| default.to_string())
                .trim_end_matches('/')
                .to_string()
        };
        Ok(match kind.as_str() {
            "none" | "off" => None,
            "webhook" => {
                let url = env
                    .opt("CDN_PURGE_URL")
                    .ok_or("OGARI_CDN_PURGE=webhook needs OGARI_CDN_PURGE_URL")?;
                let u = url::Url::parse(&url).map_err(|e| format!("OGARI_CDN_PURGE_URL: {e}"))?;
                let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
                if u.scheme() != "https" && !(u.scheme() == "http" && local) {
                    return Err("OGARI_CDN_PURGE_URL: must use https".into());
                }
                Some(CdnPurge::Webhook { url, token })
            }
            "cloudflare" => Some(CdnPurge::Cloudflare {
                zone: env
                    .opt("CDN_PURGE_ZONE")
                    .ok_or("OGARI_CDN_PURGE=cloudflare needs OGARI_CDN_PURGE_ZONE")?,
                token: need_token()?,
                api_base: api("https://api.cloudflare.com/client/v4"),
            }),
            "bunny" => Some(CdnPurge::Bunny {
                token: need_token()?,
                api_base: api("https://api.bunny.net"),
            }),
            other => {
                return Err(format!(
                    "OGARI_CDN_PURGE: expected none, webhook, cloudflare or bunny, got {other}"
                ));
            }
        })
    }

    fn oidc_from(env: &Env<'_>) -> Result<Vec<OidcProviderConfig>, String> {
        let Some(list) = env.opt("OIDC_PROVIDERS") else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for id in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let id = id.to_ascii_lowercase();
            if !id.chars().all(|c| c.is_ascii_alphanumeric()) || id.len() > 32 {
                return Err(format!(
                    "OGARI_OIDC_PROVIDERS: id {id:?} must be alphanumeric"
                ));
            }
            let key = |k: &str| format!("OIDC_{}_{k}", id.to_ascii_uppercase());
            let issuer = env.req(&key("ISSUER"))?.trim_end_matches('/').to_string();
            let iu =
                url::Url::parse(&issuer).map_err(|e| format!("OGARI_{}: {e}", key("ISSUER")))?;
            let local = matches!(iu.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if iu.scheme() != "https" && !(iu.scheme() == "http" && local) {
                return Err(format!("OGARI_{}: issuer must use https", key("ISSUER")));
            }
            out.push(OidcProviderConfig {
                name: env.opt(&key("NAME")).unwrap_or_else(|| id.clone()),
                client_id: env.req(&key("CLIENT_ID"))?,
                client_secret: env.req(&key("CLIENT_SECRET"))?,
                scopes: env
                    .opt(&key("SCOPES"))
                    .unwrap_or_else(|| "openid profile".into()),
                issuer,
                id,
            });
        }
        Ok(out)
    }

    /// S3 settings, or a clear error for commands that need storage.
    pub fn require_s3(&self) -> Result<&S3Config, String> {
        self.s3.as_ref().ok_or_else(|| {
            "OGARI_S3_ENDPOINT (and the other OGARI_S3_* settings) are required".into()
        })
    }

    /// Public CDN URL for an object key (relative to the prefix).
    pub fn file_url(&self, object_key: &str) -> String {
        format!("{}/{object_key}", self.public_url)
    }

    /// Directory for locally stored thumbnails.
    pub fn thumb_dir(&self) -> PathBuf {
        self.data_dir.join("thumbs")
    }

    /// Temporary directory for upload spooling.
    pub fn tmp_dir(&self) -> PathBuf {
        self.data_dir.join("tmp")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> HashMap<String, String> {
        [
            ("OGARI_BASE_URL", "https://cbs.example/"),
            ("OGARI_SHORT_URL", "https://yyy.example/cd/"),
            ("OGARI_PUBLIC_URL", "https://share.example"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn parses_paths() {
        let c = Config::from_map(&base()).unwrap();
        assert_eq!(c.base_url.path, "");
        assert_eq!(c.base_url.full, "https://cbs.example");
        assert_eq!(c.short_url.path, "/cd");
        assert_eq!(c.short_url.join("abc"), "https://yyy.example/cd/abc");
        assert_eq!(c.short_listen.as_deref(), Some("0.0.0.0:4568"));
        assert!(c.s3.is_none());
        assert_eq!(c.thumb_storage, ThumbStore::Local);
        assert_eq!(c.upload_mode, UploadMode::Direct);
        assert_eq!(c.direct_url_ttl, 3600);
        let mut m = base();
        m.insert("OGARI_THUMB_STORAGE".into(), "s3".into());
        m.insert("OGARI_UPLOAD_MODE".into(), "proxy".into());
        let c = Config::from_map(&m).unwrap();
        assert_eq!(
            (c.thumb_storage, c.upload_mode),
            (ThumbStore::S3, UploadMode::Proxy)
        );
        m.insert("OGARI_UPLOAD_MODE".into(), "ftp".into());
        assert!(Config::from_map(&m).is_err());
    }

    #[test]
    fn merged_mode_rejects_same_path() {
        let mut m = base();
        m.insert("OGARI_SHORT_URL".into(), "https://cbs.example".into());
        assert!(Config::from_map(&m).is_err()); // same as base
        m.insert("OGARI_SHORT_URL".into(), "https://cbs.example/cd".into());
        m.insert("OGARI_SHORT_LISTEN".into(), "off".into());
        assert!(Config::from_map(&m).is_ok());
        m.insert("OGARI_BASE_URL".into(), "https://cbs.example/cd".into());
        m.insert("OGARI_SHORT_URL".into(), "https://cbs.example/cd/".into());
        assert!(Config::from_map(&m).is_err());
    }

    #[test]
    fn rejects_bad_urls() {
        let mut m = base();
        m.insert("OGARI_BASE_URL".into(), "ftp://x".into());
        assert!(Config::from_map(&m).is_err());
        let mut m = base();
        m.insert("OGARI_PUBLIC_URL".into(), "https://cbs.example".into());
        assert!(Config::from_map(&m).is_err());
    }

    #[test]
    fn cdn_purge_providers() {
        let with = |pairs: &[(&str, &str)]| {
            let mut m = base();
            for (k, v) in pairs {
                m.insert((*k).into(), (*v).into());
            }
            Config::from_map(&m)
        };
        assert_eq!(with(&[]).unwrap().cdn_purge, None);
        let e = with(&[("OGARI_CDN_PURGE", "webhook")]).unwrap_err();
        assert!(e.contains("OGARI_CDN_PURGE_URL"), "{e}");
        assert!(
            with(&[
                ("OGARI_CDN_PURGE", "webhook"),
                ("OGARI_CDN_PURGE_URL", "http://cdn.example/p")
            ])
            .is_err(),
            "plain http only for localhost"
        );
        let c = with(&[
            ("OGARI_CDN_PURGE", "webhook"),
            ("OGARI_CDN_PURGE_URL", "http://127.0.0.1:9/p"),
        ])
        .unwrap();
        assert_eq!(c.cdn_purge.unwrap().provider(), "webhook");
        let e = with(&[
            ("OGARI_CDN_PURGE", "cloudflare"),
            ("OGARI_CDN_PURGE_TOKEN", "t"),
        ])
        .unwrap_err();
        assert!(e.contains("OGARI_CDN_PURGE_ZONE"), "{e}");
        let e = with(&[("OGARI_CDN_PURGE", "bunny")]).unwrap_err();
        assert!(e.contains("OGARI_CDN_PURGE_TOKEN"), "{e}");
        assert!(with(&[("OGARI_CDN_PURGE", "akamai")]).is_err());
    }

    #[test]
    fn s3_prefix_normalized() {
        let mut m = base();
        for (k, v) in [
            ("OGARI_S3_ENDPOINT", "s3.eu-central-003.backblazeb2.com"),
            ("OGARI_S3_REGION", "eu-central-003"),
            ("OGARI_S3_BUCKET", "b"),
            ("OGARI_S3_ACCESS_KEY", "k"),
            ("OGARI_S3_SECRET_KEY", "s"),
            ("OGARI_S3_PREFIX", "/up/"),
        ] {
            m.insert(k.into(), v.into());
        }
        let c = Config::from_map(&m).unwrap();
        let s3 = c.s3.unwrap();
        assert_eq!(s3.prefix, "up/");
        assert_eq!(s3.endpoint, "https://s3.eu-central-003.backblazeb2.com");
    }
}
