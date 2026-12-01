-- Ban / lock enforcement tables for the realm (authentication) server.
--
-- upstream: classic/src/realmd/AuthSocket.cpp (ip_banned / account_banned checks) and
-- classic/source/sql/base/realmd.sql (`ip_banned`, `account_banned`).
--
-- Faithful to cmangos's two ban tables, translated to Postgres idioms: `timestamptz` instead of the
-- upstream unix-epoch `bigint` columns, `inet` for the banned address, and a generated identity key.
--
-- The oracle's "active permanent vs temporary" rule is encoded in the timestamps: a row with
-- `expires_at = banned_at` is a *permanent* ban; a row with `expires_at > now()` is an active
-- *temporary* ban. A temporary ban whose `expires_at` is in the past is no longer in force.

-- Banned client IP addresses. A match → AUTH_LOGON_FAILED_FAIL_NOACCESS (0x0D) at the challenge.
CREATE TABLE realm.ip_banned (
    ip          inet        NOT NULL,
    banned_at   timestamptz NOT NULL DEFAULT now(),
    -- `expires_at = banned_at` marks a permanent ban; otherwise the ban lifts at `expires_at`.
    expires_at  timestamptz NOT NULL,
    banned_by   text        NOT NULL DEFAULT '[Console]',
    reason      text        NOT NULL DEFAULT 'no reason',
    PRIMARY KEY (ip, banned_at)
);

-- Banned accounts. A permanent match → AUTH_LOGON_FAILED_BANNED (0x03); a temporary one →
-- AUTH_LOGON_FAILED_SUSPENDED (0x0C), matching the oracle (AuthSocket.cpp:459-473).
CREATE TABLE realm.account_banned (
    id           integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id   integer     NOT NULL REFERENCES realm.account (id) ON DELETE CASCADE,
    banned_at    timestamptz NOT NULL DEFAULT now(),
    -- `expires_at = banned_at` marks a permanent ban; otherwise the ban lifts at `expires_at`.
    expires_at   timestamptz NOT NULL,
    banned_by    text        NOT NULL,
    unbanned_at  timestamptz,
    unbanned_by  text,
    reason       text        NOT NULL,
    active       boolean     NOT NULL DEFAULT true
);

CREATE INDEX account_banned_account_id_idx ON realm.account_banned (account_id);

-- The IP an account is locked to (cmangos `account.lockedIp`). Enforced only when `realm.account.locked`
-- is true: a logon from any other address → AUTH_LOGON_FAILED_SUSPENDED (0x0C) (AuthSocket.cpp:429-441).
ALTER TABLE realm.account ADD COLUMN locked_ip inet;
