-- The highest PvP rank ever reached (PLAYER_FIELD_BYTES byte 3). Distinct from the current rank,
-- which the weekly maintenance / a dishonorable kill can lower below the peak — the highest only
-- ever climbs. Persisted so it survives a relog; reconciled (raised, never lowered) on login and
-- whenever the current rank exceeds it. upstream: `Player` `m_highest_rank` saved by `SaveToDB`.
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS highest_honor_rank smallint NOT NULL DEFAULT 0;
