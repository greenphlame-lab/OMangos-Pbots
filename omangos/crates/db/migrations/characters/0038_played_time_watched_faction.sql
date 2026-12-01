-- Persisted played-time totals and the watched-faction pin, so they survive a relog. upstream:
-- `characters.totaltime` / `leveltime` (the /played command) and `characters.watchedFaction`
-- (PLAYER_FIELD_WATCHED_FACTION_INDEX). IF NOT EXISTS keeps the migration idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS total_played   integer NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS level_played   integer NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS watched_faction integer NOT NULL DEFAULT -1;
