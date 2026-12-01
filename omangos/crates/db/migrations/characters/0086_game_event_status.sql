-- Which game events were running when the world process last stopped.
--
-- The table exists to answer exactly one question at boot: is this event *resuming*, or is it
-- *starting*? Both look identical to the clock — the window is open either way — but they are not
-- the same event to a player's mailbox. Upstream's `ApplyNewEvent(event_id, resume)` posts the
-- event's `game_event_mail` letters only `if (!resume)`, so an event that was already running
-- before a restart must not re-post them, while one whose window opened *while the server was down*
-- must post them exactly as if the operator had been watching.
--
-- Without the table every boot has to guess, and the only safe guess is "everything is a resume":
-- letters are never duplicated, but an event that genuinely began during downtime silently mails
-- nobody, for good — the next check sees it already active and never flips it again.
--
-- One row per running event, no payload: presence *is* the state. Upstream clears the table at boot
-- right after reading it and rebuilds it from the events it then applies, so a row can never
-- outlive the process that wrote it; `GameEventMgr::ApplyNewEvent` inserts and
-- `GameEventMgr::UnApplyEvent` deletes.
--
-- `smallint` matches the `uint16` event id upstream reads here, and is the same width the
-- `game_event` rows are keyed by.
--
-- upstream: classic/src/game/GameEvents/GameEventMgr.cpp `GameEventMgr::Initialize`
-- (`SELECT event FROM game_event_status`, then `_TRUNCATE_`), `GameEventMgr::ApplyNewEvent`
-- (`INSERT INTO game_event_status (event) VALUES (%u)`) and `GameEventMgr::UnApplyEvent`
-- (`DELETE FROM game_event_status WHERE event = %u`); table shape from
-- classic/sql/base/characters.sql
CREATE TABLE IF NOT EXISTS vanilla.game_event_status (
    event smallint NOT NULL PRIMARY KEY
);
