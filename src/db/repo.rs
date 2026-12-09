// SPDX-License-Identifier: MIT
//! The repository surface: one async method per operation, dispatched to the backend.
//! Signatures take owned values so calls can move onto the blocking pool.

use super::model::{
    ApiKey, DbError, DbResult, FileQuery, FileRec, Identity, Link, LinkQuery, NewFile, NewIdentity,
    NewLink, NewUser, ObjectRow, OidcState, Page, PendingOp, Session, ThumbStore, User, UserStats,
};
#[cfg(feature = "sqlite")]
use super::sqlite::SqliteDb;

/// Handle to the configured database backend. Cheap to clone.
#[derive(Clone)]
pub enum Db {
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteDb),
}

#[cfg(feature = "sqlite")]
async fn blocking<T, F>(f: F) -> DbResult<T>
where
    F: FnOnce() -> DbResult<T> + Send + 'static,
    T: Send + 'static,
{
    actix_web::web::block(f)
        .await
        .map_err(|e| DbError::Other(format!("blocking pool: {e}")))?
}

macro_rules! repository {
    ($( $(#[$meta:meta])* fn $name:ident($($arg:ident : $ty:ty),*) -> $ret:ty; )*) => {
        impl Db {
            $(
                $(#[$meta])*
                pub async fn $name(&self $(, $arg: $ty)*) -> DbResult<$ret> {
                    match self {
                        #[cfg(feature = "sqlite")]
                        Db::Sqlite(s) => {
                            let s = s.clone();
                            blocking(move || s.$name($($arg),*)).await
                        }
                    }
                }
            )*
        }
    };
}

repository! {
    /// Apply pending migrations; returns the schema version.
    fn migrate() -> u32;

    fn user_create(u: NewUser) -> i64;
    fn user_by_id(id: i64) -> Option<User>;
    /// Case-insensitive lookup.
    fn user_by_name(username: String) -> Option<User>;
    fn user_list() -> Vec<UserStats>;
    fn user_count() -> i64;
    fn user_first_admin() -> Option<User>;
    fn user_update_password(id: i64, hash: Option<String>, must_change: bool) -> ();
    fn user_update_flags(id: i64, is_admin: Option<bool>, enabled: Option<bool>) -> ();
    fn user_update_quota(id: i64, quota: Option<i64>) -> ();
    fn user_used_bytes(id: i64) -> i64;

    fn api_key_create(user_id: i64, key_hash: String, label: String) -> i64;
    /// Returns the key id and its (enabled or not) owner.
    fn api_key_lookup(key_hash: String) -> Option<(i64, User)>;
    fn api_key_touch(id: i64, now: i64) -> ();
    fn api_keys_for_user(user_id: i64) -> Vec<ApiKey>;
    fn api_key_delete(user_id: i64, id: i64) -> bool;

    fn session_create(token_hash: String, user_id: i64, csrf: String, created: i64, expires: i64) -> ();
    fn session_get(token_hash: String, now: i64) -> Option<Session>;
    fn session_delete(token_hash: String) -> ();
    fn sessions_delete_for_user(user_id: i64, keep: Option<String>) -> ();
    /// Remove expired sessions and OIDC states.
    fn sessions_purge(now: i64) -> u64;

    fn identity_create(i: NewIdentity) -> i64;
    fn identity_find(issuer: String, subject: String) -> Option<(Identity, User)>;
    fn identities_for_user(user_id: i64) -> Vec<Identity>;
    fn identity_delete(user_id: i64, id: i64) -> bool;
    fn identity_touch(id: i64, now: i64) -> ();

    fn oidc_state_put(state_hash: String, s: OidcState) -> ();
    /// Single use: the row is deleted whether or not it is still valid.
    fn oidc_state_take(state_hash: String, now: i64) -> Option<OidcState>;

    fn file_insert(f: NewFile) -> i64;
    fn file_by_name(name: String) -> Option<FileRec>;
    fn file_by_delete_token(hash: String) -> Option<FileRec>;
    fn file_list(q: FileQuery) -> Page<FileRec>;
    fn file_delete(name: String) -> bool;
    /// Set (or clear, with `None`) a file's thumbnail key and where it is stored.
    fn file_set_thumb(name: String, thumb: Option<(String, ThumbStore)>) -> bool;
    fn file_set_status(name: String, status: String, now: i64) -> bool;
    fn file_set_content_type(name: String, content_type: String) -> bool;
    fn file_set_original(name: String, original: String) -> bool;
    /// Move a file's record between `<name>` and `quarantine/<name>`.
    fn file_set_quarantine(name: String, object_key: String, quarantined: bool) -> bool;
    fn file_objects() -> Vec<ObjectRow>;
    /// Files without a thumbnail; with `include_existing`, every thumbnailable
    /// candidate (not quarantined, object present).
    fn files_for_thumbs(user_id: Option<i64>, include_existing: bool) -> Vec<FileRec>;

    fn link_insert(l: NewLink) -> i64;
    fn link_by_slug(slug: String) -> Option<Link>;
    fn link_list(q: LinkQuery) -> Page<Link>;
    fn link_update_url(slug: String, url: String, now: i64) -> bool;
    fn link_delete(slug: String) -> bool;
    /// Count a hit and return the destination.
    fn link_hit(slug: String) -> Option<String>;

    fn pending_add(kind: String, object_key: String, extra_key: Option<String>) -> i64;
    fn pending_set_extra(id: i64, extra_key: Option<String>) -> ();
    fn pending_remove(id: i64) -> ();
    fn pending_all() -> Vec<PendingOp>;

    fn meta_get(k: String) -> Option<String>;
    fn meta_set(k: String, v: String) -> ();
}
