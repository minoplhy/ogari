// SPDX-License-Identifier: MIT
//! Passwords (argon2id), sessions, API keys and the forced-password-change rule.

use std::sync::OnceLock;

use actix_web::web;
use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};

use super::State;
use crate::config::Config;
use crate::db::{Db, NewUser, User};
use crate::error::{AppError, AppResult};
use crate::util::{now, random_alnum, random_bytes, random_token, sha256_hex};

pub const MIN_PASSWORD: usize = 10;
pub const MAX_PASSWORD: usize = 1024;

fn argon2() -> AppResult<Argon2<'static>> {
    // OWASP baseline: m=19 MiB, t=2, p=1.
    let params = Params::new(19 * 1024, 2, 1, None).map_err(AppError::internal)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hash a password (CPU-heavy: call from a blocking context).
pub fn hash_password(password: &str) -> AppResult<String> {
    let salt = SaltString::encode_b64(&random_bytes::<16>()).map_err(AppError::internal)?;
    Ok(argon2()?
        .hash_password(password.as_bytes(), &salt)
        .map_err(AppError::internal)?
        .to_string())
}

/// Verify a password against a stored PHC string (CPU-heavy).
pub fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

/// A fixed hash to verify against when the user does not exist, so response time does
/// not reveal which usernames exist.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password("ogari-dummy-password").unwrap_or_default())
}

pub fn validate_new_password(pw: &str) -> AppResult<()> {
    let n = pw.chars().count();
    if n < MIN_PASSWORD {
        return Err(AppError::bad_request(
            "weak_password",
            format!("password must be at least {MIN_PASSWORD} characters"),
        ));
    }
    if pw.len() > MAX_PASSWORD {
        return Err(AppError::bad_request(
            "weak_password",
            "password is too long",
        ));
    }
    Ok(())
}

/// Random temporary password shown once to an admin or importer.
pub fn temp_password() -> String {
    random_alnum(16, true)
}

/// A new API key value (`og_` + 40 random alphanumerics ≈ 238 bits).
pub fn new_api_key_value() -> String {
    format!("og_{}", random_alnum(40, true))
}

/// API keys are stored as SHA-256 hex (they are high-entropy, so no slow hash needed).
pub fn hash_key(key: &str) -> String {
    sha256_hex(key.as_bytes())
}

pub fn validate_username(name: &str) -> AppResult<()> {
    let ok = (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if ok {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "bad_username",
            "username: 1-64 of a-z, 0-9, _ - .",
        ))
    }
}

/// Create a key for a user and return the plaintext value (shown once).
pub async fn issue_api_key(db: &Db, user_id: i64, label: &str) -> AppResult<String> {
    let label: String = label.trim().chars().take(100).collect();
    let label = if label.is_empty() {
        "API key".to_string()
    } else {
        label
    };
    let key = new_api_key_value();
    db.api_key_create(user_id, hash_key(&key), label).await?;
    Ok(key)
}

/// Resolve an API key to an enabled user, recording its last use.
pub async fn user_for_api_key(db: &Db, key: &str) -> AppResult<Option<User>> {
    let key = key.trim();
    if key.is_empty() || key.len() > 256 {
        return Ok(None);
    }
    match db.api_key_lookup(hash_key(key)).await? {
        Some((id, user)) if user.enabled => {
            db.api_key_touch(id, now()).await?;
            Ok(Some(user))
        }
        _ => Ok(None),
    }
}

/// Check a username/password pair with rate limiting and constant-ish timing.
pub async fn login_password(
    state: &State,
    username: &str,
    password: &str,
    ip: &str,
) -> AppResult<User> {
    if state.cfg.disable_password_login {
        return Err(AppError::forbidden(
            "password_login_disabled",
            "password login is disabled; use single sign-on",
        ));
    }
    let ip_key = format!("login-ip:{ip}");
    let user_key = format!("login-user:{}", username.to_lowercase());
    if !state.limiter.allowed(&[&ip_key, &user_key]) {
        return Err(AppError::rate_limited());
    }
    let user = state.db.user_by_name(username.to_string()).await?;
    let hash = user.as_ref().and_then(|u| u.password_hash.clone());
    let pw = password.to_string();
    let ok = web::block(move || {
        if let Some(h) = hash {
            verify_password(&h, &pw)
        } else {
            let _ = verify_password(dummy_hash(), &pw);
            false
        }
    })
    .await?;
    match user {
        Some(u) if ok && u.enabled => {
            state.limiter.reset(&user_key);
            Ok(u)
        }
        Some(u) if ok && !u.enabled => Err(AppError::forbidden(
            "account_disabled",
            "this account is disabled",
        )),
        _ => {
            state.limiter.fail(&[&ip_key, &user_key]);
            Err(AppError::unauthorized("wrong username or password"))
        }
    }
}

/// Start a session; returns (cookie token, csrf token). Only the token hash is stored.
pub async fn create_session(state: &State, user_id: i64) -> AppResult<(String, String)> {
    let token = random_token();
    let csrf = random_token();
    let t = now();
    state
        .db
        .session_create(
            sha256_hex(token.as_bytes()),
            user_id,
            csrf.clone(),
            t,
            t + state.cfg.session_days * 86_400,
        )
        .await?;
    Ok((token, csrf))
}

/// Set a new password (validated), clear the forced-change flag and end other sessions.
pub async fn change_password(
    db: &Db,
    user_id: i64,
    new_password: &str,
    keep_session: Option<String>,
) -> AppResult<()> {
    validate_new_password(new_password)?;
    let pw = new_password.to_string();
    let hash = web::block(move || hash_password(&pw)).await??;
    db.user_update_password(user_id, Some(hash), false).await?;
    db.sessions_delete_for_user(user_id, keep_session.map(|t| sha256_hex(t.as_bytes())))
        .await?;
    Ok(())
}

/// Reset to a random temporary password that must be changed at next login.
pub async fn reset_password(db: &Db, user_id: i64) -> AppResult<String> {
    let temp = temp_password();
    let t2 = temp.clone();
    let hash = web::block(move || hash_password(&t2)).await??;
    db.user_update_password(user_id, Some(hash), true).await?;
    db.sessions_delete_for_user(user_id, None).await?;
    Ok(temp)
}

/// Create a user with a temporary password; returns (id, temporary password).
pub async fn create_user(
    db: &Db,
    username: &str,
    is_admin: bool,
    quota: Option<i64>,
) -> AppResult<(i64, String)> {
    validate_username(username)?;
    let temp = temp_password();
    let t2 = temp.clone();
    let hash = web::block(move || hash_password(&t2)).await??;
    let id = db
        .user_create(NewUser {
            username: username.to_string(),
            password_hash: Some(hash),
            must_change_password: true,
            is_admin,
            enabled: true,
            quota_bytes: quota,
            v6_uuid: None,
        })
        .await
        .map_err(|e| match e {
            crate::db::DbError::Conflict => {
                AppError::conflict("username_taken", "username already exists")
            }
            other => other.into(),
        })?;
    Ok((id, temp))
}

/// On first start, create `admin`. Returns the generated password when one was made.
pub async fn ensure_initial_admin(db: &Db, cfg: &Config) -> AppResult<Option<String>> {
    if db.user_count().await? > 0 {
        return Ok(None);
    }
    let (password, generated) = match &cfg.admin_password {
        Some(p) => (p.clone(), false),
        None => (temp_password(), true),
    };
    let p2 = password.clone();
    let hash = web::block(move || hash_password(&p2)).await??;
    db.user_create(NewUser {
        username: "admin".into(),
        password_hash: Some(hash),
        must_change_password: generated,
        is_admin: true,
        enabled: true,
        quota_bytes: Some(0),
        v6_uuid: None,
    })
    .await?;
    Ok(generated.then_some(password))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2_roundtrip() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password(&h, "correct horse battery"));
        assert!(!verify_password(&h, "wrong"));
        assert!(
            !verify_password("$2a$10$notargon", "x"),
            "foreign hashes never verify"
        );
    }

    #[test]
    fn keys_and_names() {
        let k = new_api_key_value();
        assert!(k.starts_with("og_") && k.len() == 43);
        assert_eq!(hash_key("abc").len(), 64);
        assert!(validate_username("alice.b-c_1").is_ok());
        assert!(validate_username("a b").is_err());
        assert!(validate_new_password("short").is_err());
        assert!(validate_new_password("long enough pw").is_ok());
    }
}
