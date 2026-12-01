-- Carried money in copper. cmangos `characters.characters.money` (uint32); bigint leaves headroom
-- for the unsigned range.
ALTER TABLE vanilla.character
    ADD COLUMN money bigint NOT NULL DEFAULT 0;
