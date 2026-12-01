-- The dead player's guild id, snapshotted onto the corpse so observers see the guild name on the
-- body's tooltip (CORPSE_FIELD_GUILD rides the corpse create block). upstream:
-- Player::CreateCorpse (`SetUInt32Value(CORPSE_FIELD_GUILD, GetGuildId())`) and the guild join in
-- Corpse::LoadFromDB's query.
ALTER TABLE vanilla.corpse
  ADD COLUMN guild_id integer NOT NULL DEFAULT 0;
