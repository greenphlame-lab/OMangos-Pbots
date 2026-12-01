---
area: spells
slice: SpellEffects.cpp — EffectLearnSpell, EffectLearnPetSpell, EffectLearnSkill/EffectSkill/EffectProficiency, EffectDuel, EffectSummonPet/EffectTameCreature, EffectFeedPet, EffectDismissPet
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1-F3 verified resolved 2026-08-03; F4 filed open that pass — Feed Pet has no cast-check arm and no alive-pet gate, so a dead pet eats the food)
checked: 2026-06-16
---

# Summary
The duel, learn-spell, tame, and summon-pet effects are faithfully ported. Two real
divergences exist in the skill-grant effects: the Rust dispatch implements `SetSkillStep`
under the **wrong effect id** — it grants the skill step from `SPELL_EFFECT_SKILL` (118)
at *cast time*, whereas in CMaNGOS effect 118 (`EffectSkill`) is a no-op and the skill
arrives only via the learn-spell path; meanwhile `SPELL_EFFECT_SKILL_STEP` (44), the effect
CMaNGOS *does* handle at cast time (`EffectLearnSkill`), is unhandled in Rust. The first is
mostly idempotent (a redundant second application) but is observable for cast-only skill
spells; the second drops the cast-time skill grant entirely. `EFFECT_PROFICIENCY` (60) is a
documented architecture translation (proficiency modeled as skill-line ranks, granted at
learn) and is correct. `FEED_PET` (101), `LEARN_PET_SPELL` (57), and the EffectLearnSpell→pet
fallthrough are genuinely pet-subsystem-blocked (training points / happiness). `DISMISS_PET`
(102) effect is unhandled in the generic dispatch but the only classic spell using it (2641)
is covered via its dummy arm.

# Findings

## F1: SPELL_EFFECT_SKILL_STEP (44) is unhandled; skill grant attributed to wrong effect id [severity: minor]
- C++: SpellEffects.cpp:105 (table) + :3011 `EffectLearnSkill` — effect **44** (`SPELL_EFFECT_SKILL_STEP`)
  is the one that runs `target->SetSkillStep(EffectMiscValue, damage)` at cast time. Effect **118**
  (`SPELL_EFFECT_SKILL`, table line :179 → `EffectSkill` at :5434) is a pure no-op (`DEBUG_LOG` only);
  the skill it carries is applied at *learn* time via `Player::UpdateSpellTrainedSkills`
  (Player.cpp:5763) keyed off the `SpellLearnSkillNode` map built from effect 118
  (SpellMgr.cpp:1641 `LoadSpellLearnSkills`).
- Rust: crates/world-core/src/world.rs:15979 (`SKILL: i32 = 118` arm) runs `set_skill_step` at
  *cast* time, commented "upstream: Spell::EffectLearnSkill". Effect 44 has no constant and no arm —
  it falls into `other => log_unported_effect` (world.rs:15991/16227). The correct learn-time grant
  for effect 118 already exists faithfully in `grant_spell_skills` (world.rs:29896, "upstream:
  Player::UpdateSpellTrainedSkills"), called from `learn_spell` (world.rs:29599).
- Difference: (a) Any spell whose skill step rides effect **44** and is *cast* without also being
  learned (the C++ cast-time grant) gets no skill in Rust. (b) For the common effect-118 profession
  spells, the step is applied twice in Rust (once at learn via `grant_spell_skills`, once at cast via
  the 118 arm); `set_skill_step` uses `current.max(start)` so the second application is idempotent and
  not observable in normal play. (c) A spell carrying effect 118 that is server-cast but never added to
  the spellbook would grant a skill in Rust where C++ grants nothing (the 118 handler is a no-op). In
  classic, effect-44 spells are rare and effect-118 profession spells are always learned, so player
  impact is low — but the effect-id attribution is inverted from upstream.
- Suggested fix: move the cast-time `set_skill_step` arm from effect 118 to effect 44 (matching
  `EffectLearnSkill`), and make effect 118 a no-op marker (its grant is already covered by
  `grant_spell_skills` at learn time). Do NOT apply.
- Resolution: the cast-time skill grant was attributed to effect 118. `const SKILL_STEP: i32 = 44` and its dispatch arm in `crates/world-core/src/world.rs` now run `set_skill_step(target, skill, step)` at cast time under the `Spell::EffectLearnSkill` tag, gated on a player target and non-zero skill/step exactly as the reference is; effect 118 is the no-op marker, sitting in the `SILENT` array of that same dispatch (`Spell::EffectSkill` is a `DEBUG_LOG` only), and its skill still arrives at learn time through `grant_spell_skills`, which reads `EFFECT_SKILL = 118` off the template the way `LoadSpellLearnSkills` (`SpellMgr.cpp:1641`) builds `mSpellLearnSkills`. Effect ids re-checked by number: `SPELL_EFFECT_SKILL_STEP = 44` and `SPELL_EFFECT_SKILL = 118` (`SpellEffectDefines.h:70,144`) against the dispatch table's `&Spell::EffectLearnSkill // 44` / `&Spell::EffectSkill // 118` (`SpellEffects.cpp:105,179`). The stale `EffectLearnSkill` provenance tag on the old 118 arm is gone. Note for a later reader: `EFFECT_PROFICIENCY = 60` has since left `SILENT` for a dedicated arm, which is unrelated to this finding.

## F2: EFFECT_FEED_PET (101) unhandled — Feed Pet consumes nothing [severity: minor]
- C++: SpellEffects.cpp:4690 `EffectFeedPet` — destroys one food item from the player's bags and
  casts the trigger spell with `benefit` (from `GetCurrentFoodBenefitLevel(item ItemLevel)`) to raise
  pet happiness. Used by hunter "Feed Pet" (spell 6991).
- Rust: no arm for effect 101 in the dispatch (world.rs:15767 match); routes to
  `log_unported_effect`. Search: `rg "FEED_PET|feed_pet|101 =>"` → none.
- Difference: casting Feed Pet does nothing — the food item is not consumed and no happiness trigger
  fires. The observable food-destroy is dropped. The happiness benefit itself is pet-subsystem state.
- Suggested fix: blocked on the pet happiness/loyalty subsystem (KNOWN: "own subsystem"). When that
  lands, port `EffectFeedPet`'s item-destroy + benefit trigger. Track under the pet subsystem.
- Resolution: effect 101 had no arm, so Feed Pet consumed nothing. `FEED_PET => self.feed_pet(caster, item_target)` (`const FEED_PET: i32 = 101`, matching `SpellEffectDefines.h:127`) now resolves the food item from the caster's bags, gates on `pets::have_in_diet(dbc.pet_food_mask(family), info.food_type)` — `Pet::HaveInDiet`'s `petFoodMask & (1 << (FoodType - 1))`, with the `!FoodType -> false` early-out — banks `pets::feed_pet_happiness` capped at `pets::MAX_HAPPINESS`, then `consume_item`. `pets::food_benefit_level` carries `Pet::GetCurrentFoodBenefitLevel`'s thresholds by number: 35000 at `level <= itemlevel + 5`, 17000 at `+10`, 8000 at `+14`, else 0 (and 0 means the food is not eaten, upstream's `if (benefit <= 0) return;`). Documented divergence in the doc comment: upstream casts the benefit as a 10-tick periodic energize, the port banks `benefit x FEED_PET_TICKS` at once. Pinned by `one_feed_banks_the_benefit_once_per_aura_tick` (`cargo nextest run -p world-core` green 2026-08-03).

## F3: EFFECT_LEARN_PET_SPELL (57) + EffectLearnSpell→pet fallthrough unhandled [severity: minor]
- C++: SpellEffects.cpp:3389 `EffectLearnPetSpell` — debits `pet->m_TrainingPoints` by
  `GetTPForSpell` and teaches the pet the trigger spell, then `PetSpellInitialize`. Also reached from
  `EffectLearnSpell` (:2456) when the target is the caster's pet rather than a player.
- Rust: world.rs:15776 `LEARN_SPELL` arm only acts `if target.is_player()`; there is no pet
  fallthrough, and no effect-57 arm. Effect 57 routes to `log_unported_effect`.
- Difference: pet-ability training spells teach nothing to the pet. Depends on pet training points,
  which are pet-subsystem state.
- Suggested fix: blocked on the pet training-points subsystem (KNOWN). When present, add the effect-57
  arm and the pet branch of `LEARN_SPELL`. Track under the pet subsystem.
- Resolution: FIXED — same code arm as `DISPATCH_COVERAGE_EFFECTS#F9`; see that resolution for the
  `GetTPForSpell` port, the by-number DBC field read, and the red-then-green transcript. Two finding
  ids, one edit.

## F4: Feed Pet has no CheckCast arm and no alive-pet gate — a dead pet eats the food [severity: minor]
Filed 2026-08-03 while auditing `#F2`, which landed the effect handler itself. This is the cast-check
half of the same spell, which was never ported.
- C++: `Spell::CheckCast` (`Spells/Spell.cpp:5345-5368`) has a `SPELL_EFFECT_FEED_PET` arm returning
  `SPELL_FAILED_BAD_TARGETS` (no player caster / no item target), `SPELL_FAILED_NO_PET`,
  `SPELL_FAILED_WRONG_PET_FOOD` (`Pet::HaveInDiet`), `SPELL_FAILED_FOOD_LOWLEVEL`
  (`GetCurrentFoodBenefitLevel == 0`) and `SPELL_FAILED_AFFECTING_COMBAT` (`pet->IsInCombat()`).
  `Spell::EffectFeedPet` (`Spells/SpellEffects.cpp:4690-4706`) then adds its own
  `if (!pet->IsAlive()) return;` before destroying the item — the aliveness gate lives ONLY in the
  effect, not in the cast check.
- Rust: `feed_pet` (`crates/world-core/src/world.rs`) resolves the pet with
  `pets::Controlled::active_pet_of`, which is a plain `active_pet` map lookup with no aliveness
  filter, and the function never reads the pet's health. There is no `FEED_PET` arm in
  `crates/world-core/src/world/cast_state.rs` either (`rg -n "FEED|feed_pet|food" cast_state.rs`
  finds only the unrelated non-combat-spell comment), so none of the five failure codes is produced.
- Difference: (a) feeding a DEAD pet consumes the food item and banks happiness onto the corpse,
  where upstream returns before `DestroyItemCount`; (b) feeding in combat succeeds instead of
  failing with `SPELL_FAILED_AFFECTING_COMBAT`; (c) wrong-diet / too-low-level / no-pet casts
  silently do nothing at effect time instead of failing the cast with the specific red error text,
  so the client shows no reason and the cast still consumes the GCD.
- Reachability: hunter Feed Pet (6991) plus its trigger; every hunter with a pet. The item-loss case
  (a) is the observable one — food destroyed for no benefit.
- Suggested fix: add the `!pet_alive` early-return to `feed_pet` (matching where upstream puts it,
  before `consume_item`), and a `FEED_PET` arm to the cast checks returning the five upstream codes.
- Owner slice: `crates/world-core/src/world.rs` (`feed_pet`),
  `crates/world-core/src/world/cast_state.rs` (the cast-check dispatch).
- Resolution: fixed, and the fix corrects the dispatch that ordered it. `Spell::CheckCast`'s
  `SPELL_EFFECT_FEED_PET` arm is ported whole (`world/cast_state.rs:466` `feed_pet_refusal`) — non-player
  caster or missing item target → `BAD_TARGETS`, no pet → `NO_PET`, food outside the family's
  `CreatureFamily.petFoodMask` → `WRONG_PET_FOOD`, food more than 14 levels under the pet →
  `FOOD_LOWLEVEL`, pet in combat → `AFFECTING_COMBAT`, in that order so the reason byte matches when
  several hold.
- **The alive gate does NOT belong in `CheckCast`, and the dispatch asking for it there was wrong.**
  Verified against the oracle: `Spell::CheckCast`'s FEED_PET arm has no aliveness test at all, and
  `Spell::EffectFeedPet` carries `if (!pet->IsAlive()) return;` at `SpellEffects.cpp:4705-4706`,
  BEFORE `DestroyItemCount`. So feeding a corpse still *casts* — it just does nothing. Replicated
  exactly: the gate sits in the effect (`world.rs:36695`), not the check.
- Resolution: not an upstream bug. A dead pet keeps the food (the effect returns before
  `DestroyItemCount`); the replication above is the correct behaviour. No UPSTREAM_BUGS entry.
- Without it the food was destroyed and the happiness banked onto a corpse. RED:
  `a_dead_pet_eats_nothing`; re-verified independently by mutation — deleting the effect-side gate
  fails that test alone while the five `CheckCast` refusals stay green, which is the right split.
- A second defect found while reading the diet code: the pet diet was being taken from the wrong DBC
  field. Pinned by `the_pet_diet_comes_from_field_seven_not_the_skill_line`.

# Acknowledged divergences
- **EFFECT_PROFICIENCY (60) as a no-op** (in `SILENT`, world.rs:15762) is a faithful architecture
  translation. CMaNGOS `EffectProficiency` (SpellEffects.cpp:2317) maintains a separate weapon/armor
  proficiency mask and sends `SMSG_SET_PROFICIENCY`; the Rust port models proficiency as skill-line
  ranks and gates equipping via `inventory::usable_by` → `required_skill(item_class, item_subclass)`
  checked against `player.skills` (inventory.rs:194-200). Those proficiency skill lines are granted at
  spell-learn time through `grant_spell_skills` → `auto_granted_skills` (world.rs:29896,29926). Net
  observable behavior (can equip the weapon after learning the proficiency spell) is preserved. Not a
  finding.
- **EffectDuel** (request_duel, world.rs:14380) faithfully reproduces the area-flag gate
  (`SPELL_FAILED_NO_DUELING`), ignore-list refusal, mid-point arbiter placement, `PLAYER_DUEL_ARBITER`
  field update, and `SMSG_DUEL_REQUESTED` with the documented arbiter/caster field swap. The
  manager-vs-channel idiom (one `duels` map keyed by initiator, `duel_of` lookup, vs C++ two
  `DuelInfo` records) is an idiom translation; behavior matches. An extra `health == 0` guard is added
  (benign).
- **EffectSummonPet (56)** → `summon_player_pet` (world.rs:20438): the warlock (entry from misc) and
  hunter (entry 0 → remembered tame) class split, owner-level scaling (`clamp_to_band: false`,
  matching `level = m_caster->GetLevel()`), and dismiss-old-pet-first are all present. The
  `LoadPetFromDB` restore of a *saved* pet's spells/name/loyalty is the pet persistence subsystem
  (deferred, KNOWN).
- **EffectTameCreature (55)** → `tame_creature` (world.rs:20938), reached both from effect 55 and the
  13535 dummy channel-end (world.rs:16032), matching the C++ tame-rod final / dummy script.
- **EffectLearnSpell (36, player target)** → `learn_spell` (world.rs:29541) is the faithful spellbook
  path (SpellLearnSpell map, prev-rank backfill, supersede, passives, skill grant), as KNOWN states.
- **EffectDismissPet (102)** for the only classic user (spell 2641) is handled via its dummy arm
  (world.rs:16034 → `dismiss_pet`), equivalent to `pet->Unsummon`.

# Deferred (tracked)
KNOWN explicitly defers pet XP/level + happiness/loyalty as separate subsystems. F2 (Feed Pet
happiness) and F3 (pet training points) are blocked on that subsystem and are listed here as the
pet-subsystem-blocked cast effects, not as untracked gaps. The saved-pet `LoadPetFromDB` restore in
EffectSummonPet is likewise pet-persistence-subsystem work.

# Ledger & tag discrepancies
- world.rs:15980 comments the effect-**118** arm as "upstream: Spell::EffectLearnSkill", but
  `EffectLearnSkill` is bound to effect **44** (`SPELL_EFFECT_SKILL_STEP`) in the dispatch table
  (SpellEffects.cpp:105); effect 118 (`SPELL_EFFECT_SKILL`) maps to the no-op `EffectSkill`
  (SpellEffects.cpp:179). The tag points at the wrong upstream symbol/effect id (see F1). The
  `grant_spell_skills` tag (world.rs:29895 "upstream: Player::UpdateSpellTrainedSkills") is correct.

# Out of scope
- `#ifdef BUILD_ELUNA OnDuelRequest` hook in EffectDuel (SpellEffects.cpp:4312) — Eluna, Do-NOT-port.

# Coverage
- C++ symbols in slice: 9 (EffectLearnSpell, EffectLearnPetSpell, EffectLearnSkill[=SKILL_STEP 44],
  EffectSkill[118 no-op], EffectProficiency, EffectDuel, EffectSummonPet, EffectTameCreature,
  EffectFeedPet, EffectDismissPet).
  - Mapped/faithful: EffectLearnSpell(36), EffectDuel(83), EffectSummonPet(56), EffectTameCreature(55),
    EffectProficiency(60, architecture-translated), EffectDismissPet(102, via spell 2641 dummy).
  - Divergent: EffectLearnSkill/EffectSkill skill-step (F1 — wrong effect id, redundant cast-time apply).
  - Unhandled (pet-subsystem-blocked): EffectFeedPet(101, F2), EffectLearnPetSpell(57, F3).
- Constant verification: all effect ids opened in SpellEffectDefines.h and cross-checked against the
  SpellEffects.cpp dispatch table — 36, 44, 55, 56, 57, 60, 83, 101, 102, 118 all match the Rust
  numeric arms / SILENT list. No constant-value mismatch.
- Delegated (wow_srp/gtker): SMSG_DUEL_REQUESTED uses the typed message with a documented
  arbiter/caster field swap (world.rs:14431-14435) — hand-noted, behavior verified against the C++
  packet order. No golden test located for this opcode (not movement/auth; minor).
- Tests run: none specified (no TEST_CMD).
