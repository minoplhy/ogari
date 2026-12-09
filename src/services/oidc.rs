// SPDX-License-Identifier: MIT
//! Generic `OpenID` Connect login and account linking (Gitea/Forgejo, GitLab, Google,
//! Authentik, Keycloak, …). Authorization code flow with PKCE (S256) and `state`.
//! The identity is read from the userinfo endpoint over TLS (OIDC Core §3.1.3.7 lets a
//! client that receives tokens directly from the token endpoint rely on TLS), so no
//! JWT library is needed. Identities are keyed by (issuer, sub), never by email, and
//! only identities already linked to an account can log in.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use actix_web::web;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::State;
use crate::config::OidcProviderConfig;
use crate::db::{NewIdentity, OidcState, User};
use crate::error::{AppError, AppResult};
use crate::util::{b64_std, b64url, ct_eq, now, random_token, sha256_hex};

/// The subset of the discovery document OGARI uses.
#[derive(Debug, Clone, Deserialize)]
pub struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: Option<String>,
    #[serde(default)]
    pub token_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    token_type: Option<String>,
}

pub struct OidcRegistry {
    providers: Vec<OidcProviderConfig>,
    cache: RwLock<HashMap<String, Discovery>>,
    agent: ureq::Agent,
}

/// What a successful callback did.
pub enum Outcome {
    Login(User),
    Linked(User),
}

fn fail(code: &'static str, msg: impl Into<String>) -> AppError {
    AppError::bad_request(code, msg)
}

fn endpoint_ok(u: &str) -> bool {
    url::Url::parse(u).is_ok_and(|p| {
        p.scheme() == "https"
            || (p.scheme() == "http"
                && matches!(p.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    })
}

/// Resolve a root-relative URL ("/path", never "//host") against `base`'s origin;
/// anything else is returned unchanged.
fn absolutize(base: &url::Url, u: &str) -> String {
    if u.starts_with('/')
        && !u.starts_with("//")
        && let Ok(abs) = base.join(u)
    {
        return abs.to_string();
    }
    u.to_string()
}

impl OidcRegistry {
    pub fn new(providers: Vec<OidcProviderConfig>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(15))
            .redirects(0)
            .user_agent(concat!("ogari/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            providers,
            cache: RwLock::new(HashMap::new()),
            agent,
        }
    }

    /// (id, display name) of every configured provider.
    pub fn list(&self) -> Vec<(String, String)> {
        self.providers
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect()
    }

    pub fn provider(&self, id: &str) -> Option<&OidcProviderConfig> {
        self.providers.iter().find(|p| p.id == id)
    }

    fn fetch_discovery(&self, p: &OidcProviderConfig) -> Result<Discovery, String> {
        let url = format!("{}/.well-known/openid-configuration", p.issuer);
        let body = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| format!("discovery {url}: {e}"))?
            .into_string()
            .map_err(|e| e.to_string())?;
        let mut d: Discovery =
            serde_json::from_str(&body).map_err(|e| format!("discovery JSON: {e}"))?;
        // Some Gitea versions behind a sub-path publish root-relative URLs ("/git/"),
        // which the spec forbids. Resolve those against the host the document was
        // fetched from (over TLS); the issuer check below still has to pass.
        let base = url::Url::parse(&url).map_err(|e| e.to_string())?;
        d.issuer = absolutize(&base, &d.issuer);
        d.authorization_endpoint = absolutize(&base, &d.authorization_endpoint);
        d.token_endpoint = absolutize(&base, &d.token_endpoint);
        d.userinfo_endpoint = d.userinfo_endpoint.map(|u| absolutize(&base, &u));
        if d.issuer.trim_end_matches('/') != p.issuer {
            return Err(format!(
                "issuer mismatch: configured {} but provider says {}",
                p.issuer, d.issuer
            ));
        }
        for e in [
            Some(&d.authorization_endpoint),
            Some(&d.token_endpoint),
            d.userinfo_endpoint.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if !endpoint_ok(e) {
                return Err(format!("insecure endpoint in discovery: {e}"));
            }
        }
        if d.userinfo_endpoint.is_none() {
            return Err("provider has no userinfo endpoint".into());
        }
        Ok(d)
    }

    /// Cached discovery, fetched on first use (and retried after failures).
    pub async fn discovery(
        self: &Arc<Self>,
        id: &str,
    ) -> AppResult<(OidcProviderConfig, Discovery)> {
        let p = self
            .provider(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("unknown login provider"))?;
        if let Some(d) = self
            .cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
        {
            return Ok((p, d.clone()));
        }
        let me = self.clone();
        let p2 = p.clone();
        let d = web::block(move || me.fetch_discovery(&p2))
            .await?
            .map_err(|e| {
                log::error!("OIDC provider {id}: {e}");
                AppError::new(
                    actix_web::http::StatusCode::BAD_GATEWAY,
                    "provider_unavailable",
                    "login provider is unavailable",
                )
            })?;
        self.cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_string(), d.clone());
        Ok((p, d))
    }

    /// Warm the discovery cache at startup (failures are logged and retried lazily).
    pub async fn warm(self: &Arc<Self>) {
        for (id, _) in self.list() {
            if let Err(e) = self.discovery(&id).await {
                log::warn!("OIDC provider {id} not reachable yet: {e}");
            }
        }
    }

    fn exchange(
        &self,
        p: &OidcProviderConfig,
        d: &Discovery,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<String, String> {
        let use_post = !d.token_endpoint_auth_methods_supported.is_empty()
            && !d
                .token_endpoint_auth_methods_supported
                .iter()
                .any(|m| m == "client_secret_basic")
            && d.token_endpoint_auth_methods_supported
                .iter()
                .any(|m| m == "client_secret_post");
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_verifier", verifier);
        let mut req = self
            .agent
            .post(&d.token_endpoint)
            .set("content-type", "application/x-www-form-urlencoded")
            .set("accept", "application/json");
        if use_post {
            form.append_pair("client_id", &p.client_id)
                .append_pair("client_secret", &p.client_secret);
        } else {
            // RFC 6749 §2.3.1: form-encode id and secret before Basic encoding.
            let enc =
                |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
            let basic =
                b64_std(format!("{}:{}", enc(&p.client_id), enc(&p.client_secret)).as_bytes());
            req = req.set("authorization", &format!("Basic {basic}"));
        }
        let body = req
            .send_string(&form.finish())
            .map_err(|e| format!("token endpoint: {e}"))?
            .into_string()
            .map_err(|e| e.to_string())?;
        let t: TokenResponse =
            serde_json::from_str(&body).map_err(|e| format!("token JSON: {e}"))?;
        if t.token_type
            .as_deref()
            .is_some_and(|tt| !tt.eq_ignore_ascii_case("bearer"))
        {
            return Err("token endpoint returned a non-bearer token".into());
        }
        Ok(t.access_token)
    }

    fn userinfo(&self, d: &Discovery, access_token: &str) -> Result<(String, String), String> {
        let endpoint = d
            .userinfo_endpoint
            .as_deref()
            .ok_or("no userinfo endpoint")?;
        let body = self
            .agent
            .get(endpoint)
            .set("authorization", &format!("Bearer {access_token}"))
            .set("accept", "application/json")
            .call()
            .map_err(|e| format!("userinfo: {e}"))?
            .into_string()
            .map_err(|e| e.to_string())?;
        let v: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("userinfo JSON: {e}"))?;
        let sub = match &v["sub"] {
            serde_json::Value::String(s) if !s.is_empty() && s.len() <= 255 => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => return Err("userinfo has no valid `sub`".into()),
        };
        let display = ["preferred_username", "name", "email"]
            .iter()
            .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
            .unwrap_or(&sub)
            .chars()
            .take(255)
            .collect();
        Ok((sub, display))
    }
}

/// The callback URL registered at the provider.
pub fn redirect_uri(state: &State, provider: &str) -> String {
    state
        .cfg
        .base_url
        .join(&format!("auth/{provider}/callback"))
}

/// Start a login or link flow. Returns (provider authorization URL, state token for
/// the browser cookie).
pub async fn begin(
    state: &State,
    provider: &str,
    link_user: Option<i64>,
) -> AppResult<(String, String)> {
    let (p, d) = state.oidc.discovery(provider).await?;
    let st = random_token();
    let verifier = format!("{}{}", random_token(), random_token()); // 86 chars, RFC 7636 range
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    state
        .db
        .oidc_state_put(
            sha256_hex(st.as_bytes()),
            OidcState {
                provider: p.id.clone(),
                mode: if link_user.is_some() { "link" } else { "login" }.into(),
                user_id: link_user,
                pkce_verifier: verifier,
                expires_at: now() + 600,
            },
        )
        .await?;
    let mut u = url::Url::parse(&d.authorization_endpoint).map_err(AppError::internal)?;
    u.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &p.client_id)
        .append_pair("redirect_uri", &redirect_uri(state, &p.id))
        .append_pair("scope", &p.scopes)
        .append_pair("state", &st)
        .append_pair("nonce", &random_token())
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok((u.into(), st))
}

/// Complete the flow. `cookie_state` is the browser-bound copy of `state`;
/// `session_user` is the currently logged-in user (required for linking).
pub async fn finish(
    state: &State,
    provider: &str,
    code: &str,
    query_state: &str,
    cookie_state: Option<&str>,
    session_user: Option<&User>,
) -> AppResult<Outcome> {
    let Some(cookie_state) = cookie_state.filter(|c| !c.is_empty()) else {
        return Err(fail("invalid_state", "login session expired, try again"));
    };
    if query_state.is_empty() || !ct_eq(query_state.as_bytes(), cookie_state.as_bytes()) {
        return Err(fail("invalid_state", "login state mismatch, try again"));
    }
    let row = state
        .db
        .oidc_state_take(sha256_hex(query_state.as_bytes()), now())
        .await?
        .ok_or_else(|| fail("invalid_state", "login session expired, try again"))?;
    if row.provider != provider {
        return Err(fail("invalid_state", "login state mismatch, try again"));
    }
    if code.is_empty() || code.len() > 2048 {
        return Err(fail("invalid_code", "missing authorization code"));
    }
    let (p, d) = state.oidc.discovery(provider).await?;
    let reg = state.oidc.clone();
    let (code, verifier, ru) = (
        code.to_string(),
        row.pkce_verifier.clone(),
        redirect_uri(state, provider),
    );
    let d2 = d.clone();
    let (sub, display) = web::block(move || {
        let token = reg.exchange(&p, &d2, &code, &verifier, &ru)?;
        reg.userinfo(&d2, &token)
    })
    .await?
    .map_err(|e| {
        log::warn!("OIDC {provider} callback failed: {e}");
        fail("provider_error", "the login provider rejected the request")
    })?;
    let issuer = d.issuer.trim_end_matches('/').to_string();
    let existing = state.db.identity_find(issuer.clone(), sub.clone()).await?;

    if row.mode == "link" {
        let user = session_user
            .filter(|u| Some(u.id) == row.user_id)
            .ok_or_else(|| fail("not_logged_in", "log in again before linking an account"))?;
        return match existing {
            Some((_, owner)) if owner.id != user.id => Err(AppError::conflict(
                "already_linked",
                "that account is linked to another user",
            )),
            Some(_) => Ok(Outcome::Linked(user.clone())),
            None => {
                state
                    .db
                    .identity_create(NewIdentity {
                        user_id: user.id,
                        provider: provider.to_string(),
                        issuer,
                        subject: sub,
                        display_name: display,
                    })
                    .await?;
                log::info!("user {} linked a {provider} identity", user.username);
                Ok(Outcome::Linked(user.clone()))
            }
        };
    }

    let (ident, user) = existing.ok_or_else(|| {
        AppError::forbidden("not_linked", "this account is not linked to an OGARI user")
    })?;
    if !user.enabled {
        return Err(AppError::forbidden(
            "account_disabled",
            "this account is disabled",
        ));
    }
    state.db.identity_touch(ident.id, now()).await?;
    Ok(Outcome::Login(user))
}

/// Refuse to remove a user's last usable way to log in.
pub async fn can_unlink(state: &State, user: &User) -> AppResult<bool> {
    let ids = state.db.identities_for_user(user.id).await?;
    let password_usable = user.password_hash.is_some() && !state.cfg.disable_password_login;
    Ok(password_usable || ids.len() > 1)
}
