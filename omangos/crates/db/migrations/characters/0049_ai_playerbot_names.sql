-- The random-bot factory's character-name pool. Each row is a candidate name plus the
-- `NameRaceAndGender` index it belongs to (`type`), matching the legacy MySQL `ai_playerbot_names`
-- table. The factory draws free (not-yet-taken) names from here when minting random-bot characters;
-- a name is "taken" when a character with it already exists. upstream: the `ai_playerbot_names`
-- table read by `RandomPlayerbotFactory::CreateRandomBots`.
--
-- The table ships empty: its contents are a large data seed imported separately (like the
-- classic-db world data). With it empty the factory falls back to expanding existing character
-- names, exactly as the legacy "name database not updated" path does.
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_names (
    name  text     NOT NULL,
    -- `NameRaceAndGender` index (0 = generic male, 1 = generic female, then per race/gender).
    type  smallint NOT NULL,
    PRIMARY KEY (name, type)
);

CREATE INDEX IF NOT EXISTS ai_playerbot_names_type_idx ON vanilla.ai_playerbot_names (type);
