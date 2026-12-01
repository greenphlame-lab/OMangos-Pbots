-- upstream bug: UPSTREAM_BUGS.md (Scourge Invasion minions never fade out).
--
-- The Scourge Invasion shard minions are meant to wink out once they have stood idle for a while:
-- `scourge_invasion.h` documents `SPELL_MINION_DESPAWN_TIMER` (28090, "Triggers 28091 (Despawner,
-- self) every 150 seconds") and `SPELL_MINION_DESPAWN_TIMER_UNCOMMON` (28292, every 10 minutes),
-- `scourge_invasion.cpp` binds `spell_despawner_self` to 28091 (an out-of-combat caster casts
-- `SPELL_SPIRIT_SPAWN_OUT` 17680 on itself), and every one of the six minions' EventAI carries a
-- "Delayed Despawn on Spirit Spawn-out Spellhit" row (`SPELL_HIT` 17680 → `FORCED_DESPAWN` 3000).
-- Nothing in classic-db or the core ever puts 28090 / 28292 on a minion, so the chain never starts
-- and a camp's minions stand for the full hour of their summon.
--
-- vmangos carries the auras on the templates (`creature_template.auras`, migration
-- 20210529122700): 28090 on the common Ghoul Berserker 16141, Spectral Soldier 16298 and Skeletal
-- Shocktrooper 16299, 28292 on the rare Lumbering Horror 14697, Spirit of the Damned 16379 and
-- Bone Witch 16380. The CMaNGOS home for a template's standing auras is
-- `creature_template_addon.auras`, which `Creature::Create` → `LoadCreatureAddon` casts on every
-- spawn and summon of the entry.
--
-- Idempotent: an entry that already has a template addon row is left alone.

INSERT INTO "vanilla"."creature_template_addon" ("entry", "auras")
VALUES
    (16141, '28090'),
    (16298, '28090'),
    (16299, '28090'),
    (14697, '28292'),
    (16379, '28292'),
    (16380, '28292')
ON CONFLICT DO NOTHING;
