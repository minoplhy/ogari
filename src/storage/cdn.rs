// SPDX-License-Identifier: MIT
//! Optional CDN cache purge, so deleted files stop being served from `OGARI_PUBLIC_URL`.
//!
//! OGARI does not depend on any particular CDN. A generic webhook lets any CDN or script
//! do the purge; a couple of providers with a simple purge-by-URL API are built in.

use std::time::Duration;

use crate::config::CdnPurge;

/// A configured purge hook.
pub struct Purger {
    how: CdnPurge,
    agent: ureq::Agent,
}

impl Purger {
    pub fn new(how: CdnPurge) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        Self { how, agent }
    }

    pub fn provider(&self) -> &'static str {
        self.how.provider()
    }

    /// Purge the given public URLs. Best effort: failures are logged, never fatal.
    pub fn purge(&self, urls: &[String]) {
        if urls.is_empty() {
            return;
        }
        let res = match &self.how {
            CdnPurge::Webhook { url, token } => self.webhook(url, token.as_deref(), urls),
            CdnPurge::Cloudflare {
                zone,
                token,
                api_base,
            } => self.cloudflare(api_base, zone, token, urls),
            CdnPurge::Bunny { token, api_base } => self.bunny(api_base, token, urls),
        };
        match res {
            Ok(()) => log::info!("CDN purge ({}): {} URL(s)", self.provider(), urls.len()),
            Err(e) => log::warn!("CDN purge ({}) failed: {e}", self.provider()),
        }
    }

    fn webhook(&self, url: &str, token: Option<&str>, urls: &[String]) -> Result<(), String> {
        let mut req = self.agent.post(url).set("content-type", "application/json");
        if let Some(t) = token {
            req = req.set("authorization", &format!("Bearer {t}"));
        }
        req.send_string(&serde_json::json!({ "urls": urls }).to_string())
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn cloudflare(
        &self,
        api_base: &str,
        zone: &str,
        token: &str,
        urls: &[String],
    ) -> Result<(), String> {
        // The API accepts at most 30 URLs per call.
        for chunk in urls.chunks(30) {
            self.agent
                .post(&format!("{api_base}/zones/{zone}/purge_cache"))
                .set("authorization", &format!("Bearer {token}"))
                .set("content-type", "application/json")
                .send_string(&serde_json::json!({ "files": chunk }).to_string())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn bunny(&self, api_base: &str, token: &str, urls: &[String]) -> Result<(), String> {
        for u in urls {
            self.agent
                .post(&format!("{api_base}/purge"))
                .query("url", u)
                .set("accesskey", token)
                .call()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
