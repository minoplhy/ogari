// SPDX-License-Identifier: MIT
//! Client IP for rate limiting. Forwarded headers are only trusted when
//! `OGARI_TRUST_PROXY=true`; then the right-most `X-Forwarded-For` entry (the one our
//! own proxy appended) is used, since left-most entries are client-controlled.

use actix_web::HttpRequest;

pub fn client_ip(req: &HttpRequest, trust_proxy: bool) -> String {
    if trust_proxy {
        if let Some(ip) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').map(str::trim).find(|s| !s.is_empty()))
        {
            return ip.to_string();
        }
        if let Some(ip) = req.headers().get("x-real-ip").and_then(|v| v.to_str().ok()) {
            return ip.trim().to_string();
        }
    }
    req.peer_addr()
        .map_or_else(|| "unknown".into(), |a| a.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    #[test]
    fn forwarded_only_when_trusted() {
        let req = TestRequest::default()
            .peer_addr("10.0.0.1:5000".parse().unwrap())
            .insert_header(("x-forwarded-for", "6.6.6.6, 1.2.3.4"))
            .to_http_request();
        assert_eq!(client_ip(&req, false), "10.0.0.1");
        assert_eq!(client_ip(&req, true), "1.2.3.4");
    }
}
