-- SPDX-License-Identifier: MIT
-- OGARI schema v1 (SQLite). Portable conventions so the Postgres/MariaDB DDL is a direct
-- translation: BIGINT ids and unix-second times, 0/1 small-int booleans, explicit
-- VARCHAR lengths on indexed strings, case-sensitive names/slugs (SQLite BINARY collation;
-- MariaDB will need utf8mb4_bin), case-insensitive usernames via username_lower.

CREATE TABLE users (
    id                   INTEGER PRIMARY KEY,
    username             VARCHAR(64)  NOT NULL,
    username_lower       VARCHAR(64)  NOT NULL UNIQUE,
    password_hash        VARCHAR(255),
    must_change_password SMALLINT     NOT NULL DEFAULT 0,
    is_admin             SMALLINT     NOT NULL DEFAULT 0,
    enabled              SMALLINT     NOT NULL DEFAULT 1,
    quota_bytes          BIGINT,
    v6_uuid              VARCHAR(64),
    created_at           BIGINT       NOT NULL
);

CREATE TABLE api_keys (
    id           INTEGER PRIMARY KEY,
    user_id      BIGINT       NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key_hash     VARCHAR(64)  NOT NULL UNIQUE,
    label        VARCHAR(100) NOT NULL,
    created_at   BIGINT       NOT NULL,
    last_used_at BIGINT
);
CREATE INDEX api_keys_user ON api_keys(user_id);

CREATE TABLE sessions (
    token_hash VARCHAR(64) PRIMARY KEY,
    user_id    BIGINT      NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf_token VARCHAR(64) NOT NULL,
    created_at BIGINT      NOT NULL,
    expires_at BIGINT      NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);
CREATE INDEX sessions_expiry ON sessions(expires_at);

CREATE TABLE identities (
    id            INTEGER PRIMARY KEY,
    user_id       BIGINT       NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider      VARCHAR(64)  NOT NULL,
    issuer        VARCHAR(255) NOT NULL,
    subject       VARCHAR(255) NOT NULL,
    display_name  VARCHAR(255) NOT NULL,
    created_at    BIGINT       NOT NULL,
    last_login_at BIGINT,
    UNIQUE (issuer, subject)
);
CREATE INDEX identities_user ON identities(user_id);

CREATE TABLE oidc_states (
    state_hash    VARCHAR(64)  PRIMARY KEY,
    provider      VARCHAR(64)  NOT NULL,
    mode          VARCHAR(8)   NOT NULL,
    user_id       BIGINT,
    pkce_verifier VARCHAR(128) NOT NULL,
    expires_at    BIGINT       NOT NULL
);

CREATE TABLE files (
    id                INTEGER PRIMARY KEY,
    name              VARCHAR(255) NOT NULL UNIQUE,
    object_key        VARCHAR(512) NOT NULL UNIQUE,
    user_id           BIGINT       NOT NULL REFERENCES users(id),
    original          VARCHAR(255) NOT NULL,
    content_type      VARCHAR(255) NOT NULL,
    size              BIGINT       NOT NULL,
    sha256            VARCHAR(64),
    delete_token_hash VARCHAR(64)  UNIQUE,
    thumb_key         VARCHAR(512),
    quarantined       SMALLINT     NOT NULL DEFAULT 0,
    source            VARCHAR(16)  NOT NULL,
    status            VARCHAR(16)  NOT NULL DEFAULT 'ok',
    created_at        BIGINT       NOT NULL,
    last_verified_at  BIGINT
);
CREATE INDEX files_user ON files(user_id, id);

CREATE TABLE links (
    id         INTEGER PRIMARY KEY,
    slug       VARCHAR(128) NOT NULL UNIQUE,
    url        TEXT         NOT NULL,
    user_id    BIGINT       NOT NULL REFERENCES users(id),
    hits       BIGINT       NOT NULL DEFAULT 0,
    created_at BIGINT       NOT NULL,
    updated_at BIGINT       NOT NULL,
    source     VARCHAR(16)  NOT NULL
);
CREATE INDEX links_user ON links(user_id, id);

-- Intent log: an upload/delete in progress. Replayed or rolled back on startup so the
-- bucket and the database never drift apart after a crash. Also reserves object keys.
CREATE TABLE pending_ops (
    id         INTEGER PRIMARY KEY,
    kind       VARCHAR(16)  NOT NULL,
    object_key VARCHAR(512) NOT NULL UNIQUE,
    extra_key  VARCHAR(512),
    created_at BIGINT       NOT NULL
);

CREATE TABLE meta (
    k VARCHAR(64) PRIMARY KEY,
    v TEXT        NOT NULL
);
