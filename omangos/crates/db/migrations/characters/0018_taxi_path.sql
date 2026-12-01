-- An in-progress taxi flight survives a disconnect: the remaining node chain
-- (space-separated taxi node ids, current leg's source first; empty = not flying),
-- like upstream characters.taxi_path. The login restore re-flies the current leg from
-- its source node — the saved position parks there, so upstream's nearest-waypoint
-- resume (Player::LoadFromDB) lands on the same spot at our leg-grain tracking.
ALTER TABLE vanilla.character
  ADD COLUMN taxi_path text NOT NULL DEFAULT '';
