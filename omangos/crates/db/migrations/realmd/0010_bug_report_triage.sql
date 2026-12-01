-- Triage columns for in-game bug reports (the custom BugReport addon path).
--
-- The native CMSG_BUG report (migration 0007) stores only the client's free text + a suggestion flag.
-- The custom addon reports a typed category and the world server staples on a rich, server-authoritative
-- context snapshot (character, map/zone/coords, current target, quest log, ...) which lands in `metadata`
-- as jsonb so a maintainer can query it (`metadata->>'map_id'`, `metadata->'target'->>'entry'`, ...).
-- Triage state (`status` + free-text `dev_notes`) is edited from the staff-only portal page.
--
-- All four columns carry defaults so the existing native-CMSG_BUG INSERT (which names neither) keeps
-- working unchanged: those rows get an empty `metadata`, `status = 'new'`, and no notes.
ALTER TABLE support.bug_report
    ADD COLUMN metadata   jsonb  NOT NULL DEFAULT '{}'::jsonb,
    -- new | in_progress | resolved | wont_fix | duplicate  (free text, validated in the portal layer).
    ADD COLUMN status     text   NOT NULL DEFAULT 'new',
    ADD COLUMN dev_notes  text   NOT NULL DEFAULT '',
    -- Unix seconds of the last triage edit (status/notes); 0 = never touched since filing.
    ADD COLUMN updated_at bigint NOT NULL DEFAULT 0;

-- The triage list filters by state and orders by recency.
CREATE INDEX bug_report_status_idx ON support.bug_report (status, reported_at DESC);
