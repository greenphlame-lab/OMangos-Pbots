-- The random-bot factory's guild-name pool — candidate names for the guilds the factory founds for
-- random bots. Mirrors the legacy MySQL `ai_playerbot_guild_names` table read by
-- `RandomPlayerbotFactory::CreateRandomGuilds`.
--
-- The table ships empty: its contents are a data seed imported separately. With it empty the factory
-- creates no random guilds (it skips when no name is available) — the correct "no data" behaviour,
-- the same way an unseeded source leaves a feature inert. The guild-creation infrastructure (the
-- registry bridge) is fully wired; only the name seed is pending.
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_guild_names (
    name text NOT NULL PRIMARY KEY
);
