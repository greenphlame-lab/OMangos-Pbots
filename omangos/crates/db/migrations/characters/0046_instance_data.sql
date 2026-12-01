-- Saved-raid boss progress. The instance script's encounter-state slots, serialized as a
-- space-separated decimal string, so a persistent raid copy (Onyxia, Molten Core, Blackwing Lair,
-- AQ20/AQ40, Zul'Gurub, Naxxramas) keeps its downed bosses and opened doors across a server restart
-- until its reset. Soft 5-man dungeons never write here — their scripts declare no persistent state,
-- so the column stays NULL for them. upstream: the `instance.data` column (`InstanceData::Save` /
-- `InstanceData::Load`). IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.instance ADD COLUMN IF NOT EXISTS data text;
