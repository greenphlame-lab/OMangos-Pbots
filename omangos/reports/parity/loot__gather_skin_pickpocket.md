---
area: loot
slice: loot__gather_skin_pickpocket — locks/gathering, skinning, pickpocket, gather/skin skill-up curves
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1/F2 verified resolved 2026-08-03; SKILL_HERBALISM=182, SKILL_MINING=186, SKILL_SKINNING=393 and the 0x0100/0x0200 type flags all checked by number. F2 is dormant on this dataset — 0 creature_template rows carry either skin-with flag)
checked: 2026-06-15
---

# Summary
The implemented surface is a faithful port. The gather/skin skill-up curve
(`gather_skill_up`) reproduces `Player::UpdateGatherSkill` + `SkillGainChance`
exactly — gray/green/yellow ladders at red+100/50/25 mapping to 0/250/750‰ with
1000‰ orange, the `red == 1 → 5` edge, multiplier-before-shift order, and the
`>> (value / 75)` mining/skinning halving (config defaults 75, matched). The
skinning reqValue ladder, the pickpocket `10*(a+b)` coin with the same two
`urand` draws, the once-per-life pickpocket gating cleared on respawn, the
once-per-spawn GO skill-up, and all lock-type→skill / lock-key-type / skill-id
constants (LOCKTYPE 1/2/3/19, LOCK_KEY 1/2, skills 182/186/356/393/633) are
byte-faithful. Two real behavioral divergences exist, both narrow and minor:
(F1) the orange-gather/lockpick **failure roll** in `Spell::CheckCast`
(`reqSkillValue > irand(skillValue-25, skillValue+37)` → `SPELL_FAILED_TRY_AGAIN`)
is entirely absent — nodes that should occasionally fail always open; and
(F2) skinning hardcodes `SKILL_SKINNING` instead of `Creature::GetRequiredLootSkill()`,
so creatures with the `SKIN_WITH_HERBALISM`/`SKIN_WITH_MINING` type flags pay a
skinning skill-up rather than a herbalism/mining one (the loot window itself is
unaffected — it always uses `SkinningLootId`). Neither divergence is named in
KNOWN, so both are untracked gaps.

# Findings

## F1: Orange gather / lockpick "Failed attempt" roll is missing [severity: minor]
- C++: `src/game/Spells/Spell.cpp:5499-5509` (`Spell::CheckCast`, OPEN_LOCK arm).
  After `CanOpenLock` passes, a non-strict cast rolls
  `reqSkillValue > irand(skillValue - 25, skillValue + 37)` and returns
  `SPELL_FAILED_TRY_AGAIN` on hit (herbalism/mining cannot fail once skillValue
  is at the config max; lockpicking always can). This is the in-world "Failed
  attempt" you can get gathering an orange node.
- Rust: `crates/world-core/src/world.rs:31295-31350` (`open_lock`). The skill
  gate is a hard `if value < required { return; }`; once `value >= required`
  the node opens deterministically. No `TRY_AGAIN`-equivalent roll exists
  anywhere (searched `crates/world-core`, `crates/wire`: no
  `irand(skillValue-25..+37)`, no try-again/failed-attempt path).
- Difference: a player at exactly the node's required skill (e.g. mining a
  vein at skill == reqSkillValue, below the cap) succeeds 100% of the time in
  the Rust port; upstream they fail roughly half their attempts until skill
  rises. Concrete: required 100, player skill 100, below cap → C++
  `100 > irand(75, 137)` succeeds only when the roll lands in 75..99 (~40%),
  Rust always opens.
- Suggested fix: reproduce the CheckCast roll on the lock/gather cast path
  (not in `open_lock`'s loot step) with the herb/mining max-skill exemption.

Status 2026-08-01: still OPEN — **not fixable from this dispatch's ALLOWED_FILES**. The
roll itself now exists (`lock_skill_check`, crates/world-core/src/world.rs:56471); the
missing piece is the one-branch max-skill exemption
(`bool canFailAtMax = skillId != SKILL_HERBALISM && skillId != SKILL_MINING;` then
`(canFailAtMax || skillValue < sWorld.GetConfigMaxSkillValue())`, Spell.cpp:5502-5506),
which lands in `crates/world-core/src/world.rs`, held by another agent this pass. Nothing
about it belongs in `world/loot_state.rs`. Needs a dispatch that owns world.rs.

**Resolution: FIXED 2026-08-01** (world.rs handed over mid-pass).
- `gather_roll_applies(skill, skill_value, max_skill_value)`
  (`crates/world-core/src/world.rs:63272`) is upstream's `canFailAtMax` clause verbatim:
  `(skill != SKILL_HERBALISM && skill != SKILL_MINING) || skill_value < max_skill_value`.
  Ids checked by NUMBER against the oracle's header, not by name:
  `SKILL_HERBALISM = 182` and `SKILL_MINING = 186`
  (`classic/src/game/Globals/SharedDefines.h:1331` / `:1335`) — which also match
  `dbc::skill_for_lock_type`'s lock-type 2 → 182 and 3 → 186 mapping the caller already used.
- `config_max_skill_value(max_player_level)` (`world.rs:63292`) is
  `World::GetConfigMaxSkillValue()` (`World.h:556`): `lvl > 60 ? 300 + ((lvl - 60) * 75) / 10 :
  lvl * 5` — integer arithmetic preserved, so a level-70 config gives 375 and not 374.
- Wired at `world.rs:58175`: the existing `irand(skillValue-25, skillValue+37)` roll is now
  `gather_roll_applies(...) && required > roll`, keeping upstream's short-circuit order (the
  exemption is evaluated before the roll, so a maxed gatherer consumes no RNG — matching the C++
  `&&`).
- The exemption keys off the SKILL, so it covers both the ore/herb node case and any other lock
  whose lock-type resolves to 182/186. Lockpicking (633) and fishing (356) are untouched and still
  roll at any value, which is what upstream does.
- Test: `world.rs:63368 a_maxed_gatherer_never_rolls_the_orange_failure`.

Fail-first transcript — `gather_roll_applies` written returning `true` unconditionally, which is
what the call site did:
```
thread 'world::tests::a_maxed_gatherer_never_rolls_the_orange_failure'
panicked at crates/world-core/src/world.rs:63382:9:
assertion failed: !gather_roll_applies(HERBALISM, 300, max)
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1132 skipped
```
GREEN — after restoring the `canFailAtMax` clause:
```
        PASS [   0.002s] (1/1) world-core world::tests::a_maxed_gatherer_never_rolls_the_orange_failure
```
Whole crate: `1120 tests run: 1120 passed, 14 skipped`; clippy `-D warnings` clean.

Suspected upstream bug: none.
- Resolution: the orange gather/lockpick failure roll and its max-skill exemption are both live. `gather_roll_applies` (`crates/world-core/src/world.rs:70412`) is upstream's `canFailAtMax` clause verbatim — `(skill != SKILL_HERBALISM && skill != SKILL_MINING) || skill_value < max_skill_value` — with the ids checked BY NUMBER: `SKILL_HERBALISM = 182` (`classic/src/game/Globals/SharedDefines.h:1331`) and `SKILL_MINING = 186` (`:1335`). `config_max_skill_value` (`world.rs:70442`) is `World::GetConfigMaxSkillValue` (`classic/src/game/World/World.h:555-559`), `lvl > 60 ? 300 + ((lvl - 60) * 75) / 10 : lvl * 5`, in integer arithmetic. Wired at `world.rs:64489` as `gather_roll_applies(skill, value, max_skill_value) && required > rand::rng().random_range(value.saturating_sub(25)..=value + 37)`, preserving the `&&` order of `Spell::CheckCast` (`classic/src/game/Spells/Spell.cpp:5500-5508`) so a maxed gatherer consumes no RNG. Lockpicking and fishing still roll at any value, as upstream does. Pinned by `a_maxed_gatherer_never_rolls_the_orange_failure` (`cargo nextest run -p world-core -E 'test(/a_maxed_gatherer_never_rolls_the_orange_failure/)'` green 2026-08-03).

## F2: Skinning always uses SKILL_SKINNING; herb/mining-skinnable creatures mis-credited [severity: minor]
- C++: `src/game/Spells/SpellEffects.cpp:4989` + `src/game/Entities/Creature.h:189-197`.
  `EffectSkinning` takes `skill = creature->GetCreatureInfo()->GetRequiredLootSkill()`,
  which returns `SKILL_HERBALISM` for `SKIN_WITH_HERBALISM`, `SKILL_MINING` for
  `SKIN_WITH_MINING`, else `SKILL_SKINNING`, and passes that skill to
  `UpdateGatherSkill` (line 5011).
- Rust: `crates/world-core/src/world.rs:31381-31432` (`skin_creature`) hardcodes
  `SKINNING_SKILL = 393` for the skill-up. No `SKIN_WITH_HERBALISM` /
  `SKIN_WITH_MINING` creature type-flag plumbing exists in the port
  (searched `crates/world-core`, `crates/dbc`, `crates/entities`: no matches).
- Difference: skinning a mineable/herbable corpse (e.g. an ore-yielding
  elemental flagged `SKIN_WITH_MINING`) grants a skinning skill point and is
  gated by skinning skill, where upstream it grants/gates mining. The loot
  window is identical (both roll `skinning_loot_template` via `SkinningLootId`),
  so only the skill credited diverges.
- Suggested fix: carry the creature type-flags and resolve the loot skill the
  way `GetRequiredLootSkill` does before calling `gather_skill_up`.
- Resolution: skinning no longer hardcodes the skinning skill. `crates/world-core/src/world.rs:64602-64623` declares `const SKIN_WITH_HERBALISM: u32 = 0x0100;` / `const SKIN_WITH_MINING: u32 = 0x0200;` and picks `let loot_skill = if creature.type_flags & SKIN_WITH_HERBALISM != 0 { HERBALISM_SKILL } else if creature.type_flags & SKIN_WITH_MINING != 0 { MINING_SKILL } else { SKINNING_SKILL };`, which is `CreatureInfo::GetRequiredLootSkill` (`classic/src/game/Entities/Creature.h:189-197`). Every constant checked BY NUMBER: the two flags against `CreatureTypeFlags` (`classic/src/game/Entities/CreatureDefines.h:292-293`, `SKIN_WITH_HERBALISM = 0x00000100`, `SKIN_WITH_MINING = 0x00000200`) and the three skills against `SharedDefines.h:1331/1335/1378` (182/186/393). `type_flags` is loaded at `crates/world-core/src/entities/creature_stats.rs:1084`. Dormant on this dataset and measured so 2026-08-03: `select count(*) filter (where creaturetypeflags&256<>0), count(*) filter (where creaturetypeflags&512<>0) from creature_template` is 0 / 0 over the whole table (907 rows carry `skinninglootid <> 0`), so no classic creature is both skinnable and herb/mining-flagged — the fix is correct but currently unexercised, which orders priority and does not reopen the finding.

# Acknowledged divergences
- Pickpocket "once per life, limited" — KNOWN names this. C++
  (`SpellEffects.cpp:2686-2700`) has a `CanRestockPickpocketLoot` refill path;
  the Rust does once-per-life via the `pickpocketed` set, cleared on respawn
  (`world.rs:11389`). Documented limitation, not a finding.
- Singleton `LootStore`/`sWorld.getConfig` → owned `loot_store` + inlined
  config defaults (RATE_DROP_MONEY 1.0, skill-chance 100/75/25/0, steps 75):
  idiom translation, values verified against `World.cpp:633-643`.
- `Loot::CreateLoot` → `roll_pickpocket`/`roll_skinning`/`roll_gameobject`:
  the 16-item cap and reference expansion live in the shared `process`/`Loot`
  path (out of this slice); coin formulas verified equal.

# Deferred (tracked)
None in scope. Fishing is explicitly routed to the M4.t slice (shipped) and is
not part of this audit.

# Ledger & tag discrepancies
- The skill-up doc comment at `world.rs:31435` claims "skinning and mining
  halve per 75 points" and the code honors it, but the same handler is the one
  that hardcodes the skinning skill (F2) — the comment correctly describes the
  curve while the surrounding code mis-attributes the skill for herb/mining
  skinnables. Doc is accurate; behavior is the gap.
- No tag is wrong: `EffectPickPocket`, `EffectSkinning`, `EffectOpenLock`,
  `Loot::CreateLoot (LOOT_PICKPOCKETING/SKINNING)`, `UpdateGatherSkill`,
  `GameObject::IsInSkillupList`, `UNIT_FLAG_SKINNABLE`/`UNIT_FIELD_FLAGS` all
  resolve to the cited upstream symbols, and every constant
  (UNIT_FLAG_SKINNABLE = 0x0400_0000, UNIT_FIELD_FLAGS = 46, SKILL ids,
  LOCKTYPE/LOCK_KEY ids) was opened in CPP_ROOT and matches.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in the slice).

# Coverage
- C++ symbols in slice: `UpdateGatherSkill`, `SkillGainChance`, `UpdateSkillPro`,
  `EffectPickPocket`, `EffectSkinning`, `EffectOpenLock`, `CanOpenLock`,
  `SkillByLockType`, `GetRequiredLootSkill`, `Loot::CreateLoot`
  (LOOT_PICKPOCKETING/SKINNING), `Creature::SetLootStatus` (SKINNABLE) — 11;
  mapped via tags: 11; missing tag: none. Behavioral gaps: F1 (gather-fail
  roll), F2 (loot-skill resolution).
- Delegated (wow_srp/gtker): none — these are hand-rolled handlers and
  hand-rolled DBC accessors (`lock_ways`, `skill_for_lock_type`). All constants
  verified against CPP_ROOT directly.
- Tests run: `cargo nextest run -p world-core` → 298 passed, 8 skipped. No
  dedicated test covers the gather/skin skill-up ladder, the mining/skinning
  per-75 halving, or the pickpocket coin formula; adding one would pin F1/F2.
