// SPDX-License-Identifier: MIT
//! Optional Cloudflare cache purge, so deleted files stop being served by the CDN.

use std::time::Duration;

/// Cloudflare zone + API token (needs Zone → Cache Purge).
pub struct Cdn {
    zone_id: String,
    token: String,
    agent: ureq::Agent,
    api_base: String,
}

impl Cdn {
    pub fn new(zone_id: String, token: String) -> Self {
        Self::with_api_base(
            zone_id,
            token,
            "https://api.cloudflare.com/client/v4".into(),
        )
    }

    /// Custom API base (tests).
    pub fn with_api_base(zone_id: String, token: String, api_base: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        Self {
            zone_id,
            token,
            agent,
            api_base,
        }
    }

    /// Purge the given URLs. Best effort: failures are logged, never fatal.
    pub fn purge(&self, urls: &[String]) {
        for chunk in urls.chunks(30) {
            let url = format!("{}/zones/{}/purge_cache", self.api_base, self.zone_id);
            let res = self
                .agent
                .post(&url)
                .set("authorization", &format!("Bearer {}", self.token))
                .set("content-type", "application/json")
                .send_string(&serde_json::json!({ "files": chunk }).to_string());
            match res {
                Ok(_) => log::info!("purged {} URL(s) from Cloudflare", chunk.len()),
                Err(e) => log::warn!("Cloudflare purge failed: {e}"),
            }
        }
    }
}
