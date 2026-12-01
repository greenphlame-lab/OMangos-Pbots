-- Completed-encounter bitmask for a saved raid. Each boss encounter (from instance_encounters /
-- instance_dungeon_encounters) owns a bit; killing its credit creature sets the bit, and
-- CONDITION_COMPLETED_ENCOUNTER reads it. Persisted per instance so the progress survives a restart
-- alongside instance.data. Soft 5-man dungeons keep their mask only in memory (no row). upstream:
-- the `instance.encountersMask` column (`DungeonPersistentState::GetCompletedEncountersMask`).
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.instance ADD COLUMN IF NOT EXISTS encounters_mask integer NOT NULL DEFAULT 0;
