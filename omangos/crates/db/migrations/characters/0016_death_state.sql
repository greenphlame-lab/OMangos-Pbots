-- Death survives a relog: the current vitals (NULL = pre-migration row, treated as full),
-- and where the corpse lies (NULL corpse_map = no corpse). The ghost flag rides the
-- existing player_flags column. upstream: characters.health/power* (Player::SaveToDB) and
-- the corpse table — we regenerate the corpse's cosmetic fields from the character and
-- store only its location.
ALTER TABLE vanilla.character
  ADD COLUMN health     integer,
  ADD COLUMN power      integer,
  ADD COLUMN corpse_map integer,
  ADD COLUMN corpse_x   real,
  ADD COLUMN corpse_y   real,
  ADD COLUMN corpse_z   real;
