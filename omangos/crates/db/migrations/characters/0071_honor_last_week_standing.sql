-- The character's team-standing position in the PREVIOUS week's honor maintenance run
-- (PLAYER_FIELD_LAST_WEEK_RANK, the "Last Week Standing" shown on the inspect honor sheet). 1-based,
-- 0 when the character did not reach MinHonorKills and so was absent from last week's standing list.
-- Upstream recomputes this live from the in-memory standing list; this port has no cross-week
-- in-memory standing list, so the weekly maintenance persists each character's `1 + rank index` here
-- and the inspect handler reads it back. upstream: `Player::UpdateHonor` ->
-- `ObjectMgr::GetHonorStandingPositionByGUID` feeding `PLAYER_FIELD_LAST_WEEK_RANK`.
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS last_week_standing integer NOT NULL DEFAULT 0;
