// SPDX-License-Identifier: MIT
//! The embedded front end (`web/`).
//!
//! **Pages** are composed once from `web/templates/`: `layout.tmpl` wraps a shell
//! (`shells/app.tmpl` for signed-in pages, `shells/auth.tmpl` for the card pages), which
//! wraps the page body (`pages/<name>.tmpl`). Placeholders are plain `{{NAME}}` strings;
//! there is no template engine. Per request only two are left to fill: the mount path for
//! `<base href>` (HTML-escaped) and the asset version. Every other URL in the front end
//! is relative, so OGARI works under any sub-path.
//!
//! **Static files** (CSS and ES modules) are served at `static/<path>` and at
//! `static/<version>/<path>`. Pages use the versioned form: module imports are relative,
//! so they inherit the version and the whole module tree changes URL together, which lets
//! those responses be cached as immutable.

use std::sync::OnceLock;

use actix_web::HttpResponse;

use crate::util::html_escape;

const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

macro_rules! embed {
    ($($name:literal => $ct:expr),* $(,)?) => {
        /// (path under `static/`, content type, body)
        const STATIC: &[(&str, &str, &str)] = &[
            $(($name, $ct, include_str!(concat!("../../web/", $name)))),*
        ];
    };
}

// Every file under web/js and web/css must be listed (a test checks).
embed! {
    "css/style.css" => CSS,
    "js/boot.js" => JS,
    "js/core/api.js" => JS,
    "js/core/dom.js" => JS,
    "js/core/format.js" => JS,
    "js/core/icons.js" => JS,
    "js/core/prefs.js" => JS,
    "js/core/strip.js" => JS,
    "js/core/types.js" => JS,
    "js/ui/clipboard.js" => JS,
    "js/ui/dialog.js" => JS,
    "js/ui/forms.js" => JS,
    "js/ui/list-view.js" => JS,
    "js/ui/nav.js" => JS,
    "js/ui/pager.js" => JS,
    "js/ui/toast.js" => JS,
    "js/ui/widgets.js" => JS,
    "js/pages/account.js" => JS,
    "js/pages/delete.js" => JS,
    "js/pages/links.js" => JS,
    "js/pages/login.js" => JS,
    "js/pages/password.js" => JS,
    "js/pages/storage.js" => JS,
    "js/pages/users.js" => JS,
    "js/pages/files/grid.js" => JS,
    "js/pages/files/kinds.js" => JS,
    "js/pages/files/main.js" => JS,
    "js/pages/files/selection.js" => JS,
    "js/pages/files/upload.js" => JS,
    "js/pages/files/viewer.js" => JS,
}

macro_rules! tmpl {
    ($path:literal) => {
        include_str!(concat!("../../web/templates/", $path))
    };
}

const LAYOUT: &str = tmpl!("layout.tmpl");
const SHELL_APP: &str = tmpl!("shells/app.tmpl");
const SHELL_AUTH: &str = tmpl!("shells/auth.tmpl");

/// Served on the shortener listener (no stylesheet or script there).
pub const SHORT_INDEX: &str = tmpl!("standalone/short-index.html");
pub const SHORT_404: &str = tmpl!("standalone/short-404.html");

#[derive(Clone, Copy)]
enum Shell {
    /// Header, navigation and the bottom dock.
    App,
    /// A centred card (login, password change, delete link, 404).
    Auth,
}

struct Page {
    /// Route under the mount path, also `<body data-page>`.
    route: &'static str,
    /// Shown as "`<title>` - OGARI".
    title: &'static str,
    shell: Shell,
    /// Entry ES module under `static/js/`, if the page runs script.
    script: Option<&'static str>,
    body: &'static str,
}

/// Panel pages served at `/<route>`.
const PAGES: &[Page] = &[
    Page {
        route: "login",
        title: "Log in",
        shell: Shell::Auth,
        script: Some("pages/login.js"),
        body: tmpl!("pages/login.tmpl"),
    },
    Page {
        route: "password",
        title: "Change password",
        shell: Shell::Auth,
        script: Some("pages/password.js"),
        body: tmpl!("pages/password.tmpl"),
    },
    Page {
        route: "files",
        title: "Files",
        shell: Shell::App,
        script: Some("pages/files/main.js"),
        body: tmpl!("pages/files.tmpl"),
    },
    Page {
        route: "links",
        title: "Links",
        shell: Shell::App,
        script: Some("pages/links.js"),
        body: tmpl!("pages/links.tmpl"),
    },
    Page {
        route: "account",
        title: "Account",
        shell: Shell::App,
        script: Some("pages/account.js"),
        body: tmpl!("pages/account.tmpl"),
    },
    Page {
        route: "users",
        title: "Users",
        shell: Shell::App,
        script: Some("pages/users.js"),
        body: tmpl!("pages/users.tmpl"),
    },
    Page {
        route: "storage",
        title: "Storage",
        shell: Shell::App,
        script: Some("pages/storage.js"),
        body: tmpl!("pages/storage.tmpl"),
    },
];

/// The public delete-link page (`/delete/{token}`).
const DELETE: Page = Page {
    route: "delete",
    title: "Delete file",
    shell: Shell::Auth,
    script: Some("pages/delete.js"),
    body: tmpl!("pages/delete.tmpl"),
};

/// Kept free of script on purpose.
const NOT_FOUND: Page = Page {
    route: "404",
    title: "Not found",
    shell: Shell::Auth,
    script: None,
    body: tmpl!("pages/404.tmpl"),
};

/// layout ← shell ← body. `{{BASE}}` and `{{VERSION}}` stay for [`render`].
fn compose(p: &Page) -> String {
    let shell = match p.shell {
        Shell::App => SHELL_APP,
        Shell::Auth => SHELL_AUTH,
    };
    let script = p
        .script
        .map(|s| {
            format!("  <script type=\"module\" src=\"static/{{{{VERSION}}}}/js/{s}\"></script>")
        })
        .unwrap_or_default();
    // Fill the layout's own slots before inserting content, so page text can never be
    // mistaken for a placeholder.
    LAYOUT
        .replace("{{TITLE}}", p.title)
        .replace("{{PAGE}}", p.route)
        .replace("{{SCRIPT}}", &script)
        .replace(
            "{{SHELL}}",
            shell
                .trim_end()
                .replace("{{CONTENT}}", p.body.trim_end())
                .as_str(),
        )
}

struct Composed {
    pages: Vec<(&'static str, String)>,
    delete: String,
    not_found: String,
}

fn composed() -> &'static Composed {
    static C: OnceLock<Composed> = OnceLock::new();
    C.get_or_init(|| Composed {
        pages: PAGES.iter().map(|p| (p.route, compose(p))).collect(),
        delete: compose(&DELETE),
        not_found: compose(&NOT_FOUND),
    })
}

/// Panel pages as (route, template), for routing.
pub fn pages() -> impl Iterator<Item = (&'static str, &'static str)> {
    composed().pages.iter().map(|(r, t)| (*r, t.as_str()))
}

pub fn delete_page() -> &'static str {
    &composed().delete
}

pub fn not_found_page() -> &'static str {
    &composed().not_found
}

/// Cache-busting key: a hash of every embedded asset, so any change to CSS/JS gets new
/// URLs (`static/<version>/…`).
pub fn asset_version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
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

fn is_version_segment(s: &str) -> bool {
    s.len() == 12
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A static asset by path (`css/style.css`, or `<version>/css/style.css`), if embedded.
///
/// The current version is cached as immutable. Another version (a page loaded before an
/// upgrade) still gets the current file, but uncached, so it never sticks around.
pub fn static_response(path: &str) -> Option<HttpResponse> {
    let (path, cache) = match path.split_once('/') {
        Some((v, rest)) if v == asset_version() => (rest, "public, max-age=31536000, immutable"),
        Some((v, rest)) if is_version_segment(v) => (rest, "no-cache"),
        _ => (path, "public, max-age=86400"),
    };
    STATIC
        .iter()
        .find(|(n, _, _)| *n == path)
        .map(|(_, ct, body)| {
            HttpResponse::Ok()
                .content_type(*ct)
                .insert_header(("Cache-Control", cache))
                .body(*body)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_pages() -> Vec<(&'static str, String)> {
        let mut v: Vec<(&str, String)> = PAGES.iter().map(|p| (p.route, compose(p))).collect();
        v.push(("delete", compose(&DELETE)));
        v.push(("404", compose(&NOT_FOUND)));
        v
    }

    /// The front end must stay sub-path friendly and CSP-clean: no root-relative URLs
    /// anywhere, no inline script or style.
    #[test]
    fn no_root_relative_urls() {
        let mut all: Vec<(String, String)> = STATIC
            .iter()
            .map(|(n, _, b)| ((*n).to_string(), (*b).to_string()))
            .collect();
        all.extend(all_pages().into_iter().map(|(n, b)| (n.to_string(), b)));
        for (name, body) in all {
            for pat in [
                "src=\"/",
                "href=\"/",
                "action=\"/",
                "fetch('/",
                "fetch(\"/",
                "fetch(`/",
                "url(/",
                "from '/",
                "from \"/",
                "import('/",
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
    fn pages_are_fully_composed() {
        for (name, html) in all_pages() {
            let rest = html.replace("{{BASE}}", "").replace("{{VERSION}}", "");
            assert!(!rest.contains("{{"), "{name} has an unfilled placeholder");
            assert_eq!(html.matches("<main").count(), 1, "{name}: one <main>");
            assert_eq!(html.matches("<h1").count(), 1, "{name}: one <h1>");
            assert!(html.contains(" - OGARI</title>"), "{name}: title format");
            assert!(
                html.contains(&format!("data-page=\"{name}\"")),
                "{name}: data-page"
            );
        }
        assert!(
            !compose(&NOT_FOUND).contains("<script"),
            "404 stays script-free"
        );
    }

    /// Separators are drawn by CSS (`.inline-list`), never hard-coded.
    #[test]
    fn no_middle_dot() {
        let templates = [
            LAYOUT,
            SHELL_APP,
            SHELL_AUTH,
            SHORT_INDEX,
            SHORT_404,
            DELETE.body,
            NOT_FOUND.body,
        ];
        for body in templates.iter().chain(PAGES.iter().map(|p| &p.body)) {
            assert!(!body.contains('·'), "a template contains '·'");
        }
        for (name, _, body) in STATIC {
            assert!(!body.contains('·'), "{name} contains '·'");
        }
    }

    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }

    /// A new module that is not listed in `embed!` would 404 in production.
    #[test]
    fn every_web_file_is_embedded() {
        let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        let mut files = Vec::new();
        walk(&web.join("js"), &mut files);
        walk(&web.join("css"), &mut files);
        for f in files {
            if !f.extension().is_some_and(|e| e == "js" || e == "css") {
                continue;
            }
            let rel = f
                .strip_prefix(&web)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            assert!(
                STATIC.iter().any(|(n, _, _)| *n == rel),
                "{rel} is not in embed!"
            );
        }
    }

    /// Resolve `spec` relative to the module `from` (both under `static/`).
    fn resolve(from: &str, spec: &str) -> String {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        for seg in spec.split('/') {
            match seg {
                "." => {}
                ".." => {
                    parts.pop();
                }
                s => parts.push(s),
            }
        }
        parts.join("/")
    }

    #[test]
    fn module_imports_resolve() {
        let is_js = |n: &str| {
            std::path::Path::new(n)
                .extension()
                .is_some_and(|e| e == "js")
        };
        for (name, _, body) in STATIC.iter().filter(|(n, _, _)| is_js(n)) {
            for chunk in body.split("from '").skip(1) {
                let spec = chunk.split('\'').next().unwrap();
                assert!(
                    spec.starts_with("./") || spec.starts_with("../"),
                    "{name}: bare import {spec}"
                );
                let target = resolve(name, spec);
                assert!(
                    STATIC.iter().any(|(n, _, _)| *n == target),
                    "{name}: import {spec} -> {target} is not embedded"
                );
            }
        }
        for p in PAGES.iter().chain([&DELETE]) {
            let entry = format!("js/{}", p.script.unwrap());
            assert!(
                STATIC.iter().any(|(n, _, _)| *n == entry),
                "{}: entry {entry} is not embedded",
                p.route
            );
        }
    }

    fn cache_control(r: &HttpResponse) -> String {
        r.headers()
            .get("Cache-Control")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn versioned_static_paths() {
        let current = static_response(&format!("{}/js/boot.js", asset_version())).unwrap();
        assert!(cache_control(&current).contains("immutable"));
        let plain = static_response("js/boot.js").unwrap();
        assert_eq!(cache_control(&plain), "public, max-age=86400");
        let old = static_response("0123456789ab/js/boot.js").unwrap();
        assert_eq!(cache_control(&old), "no-cache");
        assert!(static_response("js/missing.js").is_none());
        assert!(static_response("not-a-version/js/boot.js").is_none());
    }

    #[test]
    fn base_is_escaped() {
        let out = render("<base href=\"{{BASE}}\">", "/a\"b");
        assert_eq!(out, "<base href=\"/a&quot;b/\">");
    }
}
