-- The GLOBAL reset instant of each raid map.
--
-- Distinct from `instance.reset_unix`, which is one *copy's* stamp. A raid map resets as a whole:
-- every copy of Molten Core falls at the same wall-clock second, and that second has to survive a
-- restart or the weekly lockout would slide to whichever day the server last came up. Upstream
-- keeps exactly this table (`instance_reset(mapid, resettime)`) behind `m_resetTimeByMapId`.
--
-- Only maps with `instance_template.reset_delay > 0` ever get a row — eight of them in 1.12 content
-- (229, 249, 309, 409, 469, 509, 531, 533). A row for anything else is deleted at startup, as
-- upstream's `LoadResetTimes` does.
--
-- upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `DungeonResetScheduler::LoadResetTimes`
CREATE TABLE IF NOT EXISTS vanilla.instance_reset (
  map        integer PRIMARY KEY,
  reset_unix bigint  NOT NULL
);
