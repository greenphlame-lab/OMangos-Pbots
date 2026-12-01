-- Active auras, persisted so buffs survive a relog. Mirrors cmangos `character_aura`, trimmed to
-- what the server models: the spell, who cast it, the rolled per-effect values (the aura's
-- mechanical amounts), and the time left. Slots and modifiers are rebuilt from the spell template
-- on load.
CREATE TABLE vanilla.character_aura (
    character_guid integer NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    spell          integer NOT NULL,
    -- The caster's raw object guid (may be a creature; informational for periodic attribution).
    caster_guid    bigint  NOT NULL,
    -- Rolled value per effect slot (heal/damage per tick, stat amounts).
    rolled1        integer NOT NULL DEFAULT 0,
    rolled2        integer NOT NULL DEFAULT 0,
    rolled3        integer NOT NULL DEFAULT 0,
    -- Milliseconds left when last saved; 0 = permanent.
    remaining_ms   integer NOT NULL DEFAULT 0,
    PRIMARY KEY (character_guid, spell)
);
