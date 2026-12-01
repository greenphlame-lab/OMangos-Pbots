-- In-game /bug and /suggestion reports (CMSG_BUG). The client sends a `suggestion` flag (0 = bug,
-- non-zero = suggestion), a free-text `content`, and a `report_type` category string. We keep the
-- account + character provenance and a timestamp the upstream `bugreport` table omits, so reports can
-- be triaged later. upstream: `WorldSession::HandleBugOpcode` (the `bugreport` INSERT).
CREATE TABLE IF NOT EXISTS vanilla.bug_report (
    id           integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id   integer NOT NULL,
    character_guid integer NOT NULL,
    suggestion   boolean NOT NULL DEFAULT false,
    report_type  text    NOT NULL DEFAULT '',
    content      text    NOT NULL DEFAULT '',
    reported_at  bigint  NOT NULL DEFAULT 0
);
