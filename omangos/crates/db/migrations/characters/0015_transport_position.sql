-- The rider's deck: which big transport the character was aboard at save time, plus the
-- deck-local offset — upstream's characters.transguid + trans_x/y/z/o (Player::SaveToDB).
-- 0 = not aboard. The world position columns hold the last computed world coordinates;
-- the login restore recomputes them from the route's current position.
ALTER TABLE vanilla.character
  ADD COLUMN aboard_transport   integer NOT NULL DEFAULT 0,
  ADD COLUMN aboard_x           real    NOT NULL DEFAULT 0,
  ADD COLUMN aboard_y           real    NOT NULL DEFAULT 0,
  ADD COLUMN aboard_z           real    NOT NULL DEFAULT 0,
  ADD COLUMN aboard_orientation real    NOT NULL DEFAULT 0;
