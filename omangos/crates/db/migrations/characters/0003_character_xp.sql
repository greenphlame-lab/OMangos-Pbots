-- Experience points, consumed by the create-block (PLAYER_XP / PLAYER_NEXT_LEVEL_XP) and the coming
-- XP-on-kill slice. Stored alongside level; the per-level requirement lives in the world content
-- (`vanilla.player_xp_for_level`).

ALTER TABLE vanilla.character
    ADD COLUMN xp integer NOT NULL DEFAULT 0;
