-- The instance id the character was last in. A player who logs out inside a dungeon or raid must
-- log back into the same instance (subject to binding), so the id has to survive the session; it
-- was never persisted, so a relog inside an instance dumped the player into a fresh copy at their
-- stale coordinates. 0 = the continent (no instance). upstream: the `instance` column on the
-- character row (Player::GetInstanceId, saved by SaveToDB and resolved on LoadFromDB).
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS instance integer NOT NULL DEFAULT 0;
