-- Spell 15971 Demoralizing Roar (the NPC rank) becomes SPELL_ATTR_EX_AURA_UNIQUE.
--
-- upstream: classic/sql/base/dbc/cmangos_fixes/Spell.sql (95f416324)
-- `UPDATE spell_template SET AttributesEx=AttributesEx|0x00000800 WHERE Id IN(15971); -- Demoralizing
-- Roar` under "doesnt stack multiple times".
--
-- 15971 carries no spell family, so without the unique attribute two creatures' roars stack on one
-- target as separate holders. SPELL_ATTR_EX_AURA_UNIQUE (0x800) makes a second caster's roar replace
-- the first.
--
-- WHY POST-LOAD. classic-db ships `spell_template` without the mangos-server `cmangos_fixes`, and a
-- migration's UPDATE would be discarded by the import's TRUNCATE (see 0001's header).
--
-- Idempotent: OR-ing a bit in twice leaves it set.

UPDATE "vanilla"."spell_template" SET "attributesex" = "attributesex" | 2048 WHERE "id" = 15971;
