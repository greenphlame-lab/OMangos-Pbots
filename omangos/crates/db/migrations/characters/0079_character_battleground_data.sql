-- Where a character stood when they were ported into a battleground, so the exit portal returns
-- them there after a relog rather than to their home bind.
--
-- `Player::SetBattleGroundEntryPoint` records the pre-queue position and marks the BG data dirty;
-- `Player::_SaveBGData` (Player.cpp:19973) writes it to `character_battleground_data` and
-- `_LoadBGData` (:14111) reads it back, so `TeleportToBGEntryPoint` — the destination of
-- `Player::LeaveBattleground` — survives a session. This port kept the entry point in memory only
-- (`Player::bg_entry_point`), so a participant who logged out inside a held match and walked the
-- exit portal after relogging fell through to the home-bind fallback.
--
-- Columns: upstream's row is (guid, instance_id, team, join_x, join_y, join_z, join_o, join_map).
-- `instance_id` and `team` are NOT carried here — this port already persists the battleground copy
-- on `vanilla.character.instance` (migration 0073) and derives the battleground team from the
-- player's faction, so both would be second, never-read spellings of state that already has one.
-- `join_zone` IS carried, because this port's `Position` includes the zone and the in-memory entry
-- point stores it; dropping it would land a relogged player at zone 0.
--
-- Purely additive: a new table with no rows, so it is safe to re-run (CREATE TABLE IF NOT EXISTS)
-- and safe to roll back to a build that does not read it.
--
-- upstream: classic/sql/base/characters.sql `character_battleground_data` +
-- classic/src/game/Entities/Player.cpp `Player::_SaveBGData` / `Player::_LoadBGData`
CREATE TABLE IF NOT EXISTS vanilla.character_battleground_data (
    character_guid integer NOT NULL,
    join_map       integer NOT NULL,
    join_zone      integer NOT NULL DEFAULT 0,
    join_x         real    NOT NULL,
    join_y         real    NOT NULL,
    join_z         real    NOT NULL,
    join_o         real    NOT NULL DEFAULT 0,
    PRIMARY KEY (character_guid)
);
