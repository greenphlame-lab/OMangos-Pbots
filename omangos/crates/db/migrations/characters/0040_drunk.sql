-- Inebriation level (`m_drunk`): drinking raises it by 256 per point (cap 0xFFFF); the client renders
-- the blur/slur from the low word of `PLAYER_BYTES_3`, it sobers a level every 10s in-world, and ~15
-- minutes offline sobers it fully on load. upstream: `characters.drunk`. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS drunk integer NOT NULL DEFAULT 0;
