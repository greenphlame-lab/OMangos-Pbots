-- Per-character starting outfit, applied at character creation from `vanilla.playercreateinfo_*`.
--
-- These hand-authored character tables live alongside the world content in the `vanilla` schema (see
-- 0001). They hold the spellbook, action bar, skills, and carried items a character owns. Item refs
-- (durability, enchants, random properties, charges) are intentionally absent for now — only identity,
-- owner, stack count, and placement are modelled.

-- Known spells (the spellbook). One row per learned spell.
CREATE TABLE vanilla.character_spell (
    character_guid integer NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    spell          integer NOT NULL,
    active         boolean NOT NULL DEFAULT true,
    PRIMARY KEY (character_guid, spell)
);

-- Action-bar buttons. `action` is a spell/item/macro id; `type` distinguishes them (cmangos ACTION_BUTTON_*).
CREATE TABLE vanilla.character_action (
    character_guid integer  NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    button         smallint NOT NULL,
    action         integer  NOT NULL,
    type           smallint NOT NULL,
    PRIMARY KEY (character_guid, button)
);

-- Known skills, with current and maximum rank.
CREATE TABLE vanilla.character_skill (
    character_guid integer  NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    skill          smallint NOT NULL,
    value          smallint NOT NULL,
    max            smallint NOT NULL,
    PRIMARY KEY (character_guid, skill)
);

-- An item the character owns. `item_guid` is the low part of the item `ObjectGuid`.
CREATE TABLE vanilla.item_instance (
    item_guid   integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner_guid  integer NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    entry       integer NOT NULL,
    stack_count integer NOT NULL DEFAULT 1
);

CREATE INDEX item_instance_owner_idx ON vanilla.item_instance (owner_guid);

-- Where each owned item sits: `bag` 255 is the built-in slots (equipment, bag slots, backpack); other
-- values are an equipped container's slot. `slot` is the cmangos inventory slot index.
CREATE TABLE vanilla.character_inventory (
    owner_guid integer  NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    bag        smallint NOT NULL DEFAULT 255,
    slot       smallint NOT NULL,
    item_guid  integer  NOT NULL UNIQUE REFERENCES vanilla.item_instance (item_guid) ON DELETE CASCADE,
    PRIMARY KEY (owner_guid, bag, slot)
);
