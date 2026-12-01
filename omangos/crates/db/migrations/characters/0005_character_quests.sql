-- Per-character quest state. One row per quest the character has taken (log) or finished
-- (rewarded). Mirrors cmangos `character_queststatus`, trimmed to what the server models:
-- explored/timed quests carry no extra state yet.
CREATE TABLE vanilla.character_quest (
    character_guid integer  NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    quest          integer  NOT NULL,
    -- cmangos QuestStatus: 1 complete, 3 incomplete, 5 failed.
    status         smallint NOT NULL,
    -- Turned in: the quest leaves the log but stays as history (prerequisites, no re-take).
    rewarded       boolean  NOT NULL DEFAULT false,
    -- Kill/cast credit per objective slot (item credit is derived from the bags).
    mob_count1     smallint NOT NULL DEFAULT 0,
    mob_count2     smallint NOT NULL DEFAULT 0,
    mob_count3     smallint NOT NULL DEFAULT 0,
    mob_count4     smallint NOT NULL DEFAULT 0,
    PRIMARY KEY (character_guid, quest)
);
