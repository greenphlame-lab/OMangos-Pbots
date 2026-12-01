-- Cross-expansion in-game /bug and /suggestion reports (CMSG_BUG).
--
-- This lives in the SHARED realmd database (REALMD_MIGRATIONS, shared across expansions) rather than a
-- per-expansion characters DB, so a vanilla, TBC, or WotLK world server all write their player reports
-- to one place a maintainer can triage. It is deliberately expansion-agnostic: no FKs to a vanilla-only
-- table, and it records the reporting realm (`realm_id`) and the game client build (`client_build`) so a
-- report can be attributed to the realm and client it came from. It supersedes the per-expansion
-- `vanilla.bug_report` (dropped in the characters migration of the same change).
--
-- The client sends a `suggestion` flag (0 = bug, non-zero = suggestion), a free-text `content`, and a
-- `report_type` category string; we add account + character provenance, the realm + client build, the
-- character name, and a timestamp the upstream `bugreport` table omits.
-- upstream: `WorldSession::HandleBugOpcode` (the `bugreport` INSERT).
CREATE SCHEMA IF NOT EXISTS support;

CREATE TABLE support.bug_report (
    id             integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- The realm the report was filed on (the world server's RealmID).
    realm_id       integer NOT NULL,
    -- The game client build the reporter connected with (e.g. 5875 for 1.12.1).
    client_build   integer NOT NULL,
    account_id     integer NOT NULL,
    character_guid integer NOT NULL,
    character_name text    NOT NULL DEFAULT '',
    suggestion     boolean NOT NULL,
    report_type    text    NOT NULL DEFAULT '',
    content        text    NOT NULL DEFAULT '',
    reported_at    bigint  NOT NULL DEFAULT 0
);
