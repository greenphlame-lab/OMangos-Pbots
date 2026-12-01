-- Realm (authentication) database — shared across all expansions.
--
-- All objects live in the `realm` schema (not `public`). This schema is hand-authored for Postgres
-- (the realm DB is ours, not classic-db content): it uses descriptive names and `bytea` for binary
-- secrets rather than mirroring cmangos's abbreviated, hex-string columns. SRP6 values are stored
-- little-endian (matching the wire and the `auth` crate).

CREATE SCHEMA IF NOT EXISTS realm;

-- An account that can log in to the realm server.
CREATE TABLE realm.account (
    id                 integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username           text        NOT NULL,
    -- SRP6 secrets (little-endian bytes): salt `s` and verifier `v = g^x mod N`.
    salt               bytea       NOT NULL,
    password_verifier  bytea       NOT NULL,
    -- Last negotiated SRP6 session key `K` (40 bytes), used to seed the world handshake.
    session_key        bytea,
    email              text,
    security_level     smallint    NOT NULL DEFAULT 0,
    expansion          smallint    NOT NULL DEFAULT 0,
    locked             boolean     NOT NULL DEFAULT false,
    failed_logins      integer     NOT NULL DEFAULT 0,
    last_ip            inet,
    last_login         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);

-- Account names are matched case-insensitively (the client upper-cases them before SRP6).
CREATE UNIQUE INDEX account_username_lower_key ON realm.account (lower(username));

-- A world server that registered itself as a realm in the realm list.
CREATE TABLE realm.list (
    id                      integer    GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                    text       NOT NULL UNIQUE,
    -- Host or IP and port the client connects to for the world server.
    address                 text       NOT NULL,
    port                    integer    NOT NULL,
    realm_type              smallint   NOT NULL DEFAULT 0,
    flags                   smallint   NOT NULL DEFAULT 0,
    timezone                smallint   NOT NULL DEFAULT 0,
    allowed_security_level  smallint   NOT NULL DEFAULT 0,
    population              real       NOT NULL DEFAULT 0,
    -- Client builds this realm serves. Usually one (5875 = vanilla 1.12.1), but a realm may accept
    -- several — e.g. a modern game client reaching this server through a vanilla-era proxy.
    client_builds           integer[]  NOT NULL DEFAULT '{5875}'
);

-- Number of characters an account has on a given realm (shown in the realm list).
CREATE TABLE realm.character_count (
    account_id       integer  NOT NULL REFERENCES realm.account (id) ON DELETE CASCADE,
    realm_id         integer  NOT NULL REFERENCES realm.list (id) ON DELETE CASCADE,
    character_count  smallint NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, realm_id)
);
