-- The selected ranged ammo, so a hunter's stack survives a relog. upstream: the `ammoId` column
-- `Player::SaveToDB` writes from `PLAYER_AMMO_ID` (Player.cpp:15895) and `Player::LoadFromDB`
-- restores into the same field (Player.cpp:14280). `0` = no ammo selected, matching the field's
-- unset value. IF NOT EXISTS keeps the migration idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS ammo_id integer NOT NULL DEFAULT 0;
