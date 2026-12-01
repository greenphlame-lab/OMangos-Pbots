-- Earned reputation per faction (relative to the Faction.dbc race/class base, like the
-- reference's ReputationMgr storage).
CREATE TABLE vanilla.character_reputation (
    character_guid integer  NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    faction        integer  NOT NULL,
    standing       integer  NOT NULL,
    PRIMARY KEY (character_guid, faction)
);
