-- The live faction-state flags for a tracked reputation (`FACTION_FLAG_*`): the player-controlled
-- At-War (0x02) and Inactive (0x20) bits plus the DBC default state. NULL/absent means "use the
-- DBC default" (a faction the player has never toggled). upstream: `FactionState::Flags`
-- persisted by `ReputationMgr::SaveToDB`. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character_reputation
  ADD COLUMN IF NOT EXISTS flags smallint;
