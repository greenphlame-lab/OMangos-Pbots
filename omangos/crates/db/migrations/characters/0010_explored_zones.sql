-- The 64-word explored-areas bitmask (PLAYER_EXPLORED_ZONES), little-endian u32 words.
ALTER TABLE vanilla.character
    ADD COLUMN explored_zones bytea NOT NULL DEFAULT ''::bytea;
