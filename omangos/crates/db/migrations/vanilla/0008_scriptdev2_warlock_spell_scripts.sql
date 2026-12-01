-- upstream: classic/sql/scriptdev2/spell.sql (the "-- Warlock" block), carrying the three
-- `spell_scripts` name bindings the imported classic-db snapshot predates. The rest of that
-- block (curse of doom/agony, life tap, devour magic) is already present in the imported data;
-- these seven rows were verified absent against the live `vanilla.spell_scripts` before porting.
--
-- The engine pairs these names to the scripts the `content` crate registers
-- (`ScriptRegistry::pair_spell_script_names`); ids the port also binds natively in code keep
-- their native binding (`or_insert`), so a row here never double-dispatches a script.
--
-- Deliberately NOT ported: a `spell_template` row for 42010 (the Doomguard self-buff
-- `CurseOfDoomEffect::OnSummon` casts). The id exists nowhere in the classic reference —
-- neither `sql/base/dbc/original_data/Spell.sql` (which ends at 29785) nor any
-- `cmangos_fixes` statement creates it — so upstream's cast fails its own template lookup and
-- no-ops, exactly as this port's does. Inventing a row would diverge from the reference.

INSERT INTO "vanilla"."spell_scripts" ("id", "scriptname") VALUES
(1122, 'spell_inferno_warlock_summon'),
(6201, 'spell_create_health_stone_warlock'),
(6202, 'spell_create_health_stone_warlock'),
(5699, 'spell_create_health_stone_warlock'),
(11729, 'spell_create_health_stone_warlock'),
(11730, 'spell_create_health_stone_warlock'),
(18788, 'spell_demonic_sacrifice')
ON CONFLICT ("id") DO NOTHING;
