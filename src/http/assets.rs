// SPDX-License-Identifier: MIT
//! The embedded front end (`web/`). Pages get exactly two substitutions: the mount
//! path for `<base href>` (HTML-escaped) and the version for cache busting. Every other
//! URL in the front end is relative, so OGARI works under any sub-path.

use actix_web::HttpResponse;

use crate::util::html_escape;

macro_rules! embed {
    ($($name:literal => $ct:literal),* $(,)?) => {
        /// (path under `static/`, content type, body)
        const STATIC: &[(&str, &str, &str)] = &[
            $(($name, $ct, include_str!(concat!("../../web/", $name)))),*
        ];
    };
}

embed! {
    "css/style.css" => "text/css; charset=utf-8",
    "js/app.js" => "text/javascript; charset=utf-8",
    "js/login.js" => "text/javascript; charset=utf-8",
    "js/password.js" => "text/javascript; charset=utf-8",
    "js/files.js" => "text/javascript; charset=utf-8",
    "js/strip.js" => "text/javascript; charset=utf-8",
    "js/links.js" => "text/javascript; charset=utf-8",
    "js/account.js" => "text/javascript; charset=utf-8",
    "js/users.js" => "text/javascript; charset=utf-8",
    "js/storage.js" => "text/javascript; charset=utf-8",
    "js/delete.js" => "text/javascript; charset=utf-8",
}

/// Panel pages: (route name, template).
pub const PAGES: &[(&str, &str)] = &[
    ("login", include_str!("../../web/html/login.html")),
    ("password", include_str!("../../web/html/password.html")),
    ("files", include_str!("../../web/html/files.html")),
    ("links", include_str!("../../web/html/links.html")),
    ("account", include_str!("../../web/html/account.html")),
    ("users", include_str!("../../web/html/users.html")),
    ("storage", include_str!("../../web/html/storage.html")),
];

pub const DELETE_PAGE: &str = include_str!("../../web/html/delete.html");
pub const NOT_FOUND_PAGE: &str = include_str!("../../web/html/404.html");
pub const SHORT_INDEX: &str = include_str!("../../web/html/short-index.html");
pub const SHORT_404: &str = include_str!("../../web/html/short-404.html");

/// Cache-busting key: a hash of every embedded asset, so any change to CSS/JS reaches
/// browsers immediately even though assets are cached for a day.
pub fn asset_version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        let mut all = String::new();
        for (_, _, body) in STATIC {
            all.push_str(body);
        }
        crate::util::sha256_hex(all.as_bytes())[..12].to_string()
    })
}

/// Fill in `{{BASE}}` (mount path with trailing slash) and `{{VERSION}}` (asset hash).
pub fn render(template: &str, base_path: &str) -> String {
    template
        .replace("{{BASE}}", &html_escape(&format!("{base_path}/")))
        .replace("{{VERSION}}", asset_version())
}

pub fn html(status: actix_web::http::StatusCode, body: String) -> HttpResponse {
    HttpResponse::build(status)
        .content_type("text/html; charset=utf-8")
        .insert_header(("Cache-Control", "no-cache"))
        .body(body)
}

/// A static asset by path, if embedded.
pub fn static_response(path: &str) -> Option<HttpResponse> {
    STATIC
        .iter()
        .find(|(n, _, _)| *n == path)
        .map(|(_, ct, body)| {
            HttpResponse::Ok()
                .content_type(*ct)
                .insert_header(("Cache-Control", "public, max-age=86400"))
                .body(*body)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The front end must stay sub-path friendly: no root-relative URLs anywhere.
    #[test]
    fn no_root_relative_urls() {
        let mut all: Vec<(&str, &str)> = STATIC.iter().map(|(n, _, b)| (*n, *b)).collect();
        all.extend(PAGES.iter().copied());
        all.extend([("delete", DELETE_PAGE), ("404", NOT_FOUND_PAGE)]);
        for (name, body) in all {
            for pat in [
                "src=\"/",
                "href=\"/",
                "action=\"/",
                "fetch('/",
                "fetch(\"/",
                "fetch(`/",
                "url(/",
            ] {
                assert!(!body.contains(pat), "{name} contains root-relative `{pat}`");
            }
            assert!(
                !body.contains("<script>") && !body.contains("onclick="),
                "{name} has inline script"
            );
            assert!(!body.contains("style=\""), "{name} has an inline style");
        }
    }

    #[test]
    fn base_is_escaped() {
        let out = render("<base href=\"{{BASE}}\">", "/a\"b");
        assert_eq!(out, "<base href=\"/a&quot;b/\">");
    }
}
