---
area: spells (non-damage spell effects)
slice: SpellEffects.cpp non-damage/heal/weapon handlers — EffectSummon*/Summon, EffectTeleportUnits, EffectDispel, EffectInterruptCast, EffectAddComboPoints, EffectInstaKill, EffectCreateItem, EffectLearnSpell, EffectApplyAura wiring, EffectScriptEffect, EffectOpenLock, EffectSendEvent, EffectKnockBack
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F5 all resolved; F1/F2/F3 re-verified against today's source and the oracle 2026-08-03)
checked: 2026-06-14
rechecked: 2026-08-03 (ledger-evidence audit)
---

# Summary
The implemented effect surface (`World::apply_world_effects`, `dummy_effect`, `script_effect`,
`dispel`, the summon/totem/guardian/pet pipeline, learn-spell, create-item, open-lock/gather,
send-event, combo points) is faithful for the level-≤12 / scripted spells the port targets. The
constants in `apply_world_effects` were re-checked against `SpellEffectDefines.h` and the dispatch
table; all of the numeric arms verified (5/24/33/36/38/53/54/56/61/64/68/87-90/95) point at the
right effect. Two real divergences stand out: (F1) the **`SKILL`/learn-skill arm is mis-tagged and
implements the wrong upstream handler** — effect 118 (`EFFECT_SKILL`) is a no-op on cast in
upstream, the real skill-teaching handler is effect 44 (`SKILL_STEP`/`EffectLearnSkill`) which is
unported; and (F2) **`EffectDispel` ignores the dispel-type mask**, removing the wrong debuff when a
≤12 cure spell faces multiple negative auras. The remaining items (KnockBack/Summon-28/InstaKill
unported, interrupt-school-lockout deferred, create-item stack clamp, dispel count/log) are
lower-severity or dormant.

# Findings

## F1: SKILL effect arm implements/cites the wrong handler; SKILL_STEP (44) is unported [severity: minor]
- C++: `SpellEffects.cpp:5434` (`EffectSkill`, effect **118**) is a pure `DEBUG_LOG` no-op on cast.
  The actual skill-teaching handler is `SpellEffects.cpp:3011` (`EffectLearnSkill`, effect **44 =
  SPELL_EFFECT_SKILL_STEP`, see `SpellEffectDefines.h:70`), which calls `SetSkillStep(skillid,
  damage)`. Trained skills are normally granted at *learn* time from the `SpellLearnSkill` map,
  which `SpellMgr::LoadSpellLearnSkills` (`SpellMgr.cpp:1641`) builds from `SPELL_EFFECT_SKILL`
  (118) — never from effect 44 on cast.
- Rust: `crates/world-core/src/world.rs:12846` (`const SKILL: i32 = 118`) and the arm at
  `world.rs:13013-13023`, tagged `// upstream: Spell::EffectLearnSkill`. On *cast* of an
  effect-118 spell it calls `set_skill_step`. The learn-time path `grant_spell_skills`
  (`world.rs:23201`) already, correctly, reads effect 118 to build skills — so the cast-time arm is
  redundant for learned profession spells and *over-acts* relative to upstream (which does nothing
  on effect-118 cast). Conversely effect 44 (`SKILL_STEP`) is in neither the SILENT nor handled
  lists, so it falls to `log_unported_effect(44)` and any pure effect-44 skill-step spell teaches
  nothing.
- Difference: the provenance tag claims `EffectLearnSkill` (effect 44) but the constant is 118
  (`EffectSkill`, a no-op); behavior diverges only for a hypothetical effect-118 spell *cast*
  (Rust grants a skill, upstream does not) or a pure effect-44 spell (Rust grants nothing, upstream
  teaches the step). For the ≤12 profession set, skills arrive through the learn path, so this is
  not observed in practice — it is primarily a tag/semantics defect.
- Suggested fix: drop the cast-time `SKILL=118 -> set_skill_step` arm (effect 118 is a no-op on
  cast; keep the learn-time `grant_spell_skills`), and if any in-scope effect-44 spell exists, add a
  `SKILL_STEP=44 -> set_skill_step` arm tagged `EffectLearnSkill`. Correct the provenance tag.
- Reachable by ≤12/scripted content? Dormant in practice (skills granted at learn time); tag defect.
- Resolution: both halves are addressed and the tag is correct. The over-acting cast-time arm is gone — `rg "const SKILL: i32"` over `crates/` returns nothing — and `apply_world_effects` (`crates/world-core/src/world.rs`) now declares `const SKILL_STEP: i32 = 44;` documented as "`SPELL_EFFECT_SKILL_STEP` (44) — the cast-time skill grant (`EffectLearnSkill`). Effect 118 (`SPELL_EFFECT_SKILL`) is a no-op whose skill is granted at learn time instead", with a `SKILL_STEP =>` arm that calls `self.set_skill_step(target, skill, step)` behind a `target.is_player()` / non-zero skill+step guard and the tag `upstream: Spell::EffectLearnSkill (effect 44)`. Ids verified by number against `SpellEffectDefines.h`: `SPELL_EFFECT_SKILL_STEP = 44` (:70) and `SPELL_EFFECT_SKILL = 118` (:144); the oracle's `Spell::EffectLearnSkill` is player-gated, drops a negative `damage`, and calls `SetSkillStep(skillid, step)` — same shape. Effect 118 now sits in the silenced list, matching `Spell::EffectSkill`'s pure `DEBUG_LOG`, while `grant_spell_skills` (`crates/world-core/src/world.rs`, `const EFFECT_SKILL: i32 = 118`) still reads 118 at LEARN time exactly as `SpellMgr::LoadSpellLearnSkills` does.

## F2: EffectDispel ignores the dispel-type mask (removes the wrong debuff) [severity: minor]
- C++: `SpellEffects.cpp:2470` `EffectDispel` builds `dispelMask = GetDispellMask(DispelType(
  EffectMiscValue))` and only collects holders where `IsDispellableByMask(dispelMask,...)` — i.e.
  the aura's `Dispel` field must match the spell's dispel type (Cure Poison removes only poison,
  Cure Disease only disease, Dispel Magic only magic). It then random-selects from the matching
  list, decrements stacks, and sends `SMSG_SPELLDISPELLOG` (`EvaluateResultLists`, line 2580).
- Rust: `crates/world-core/src/world.rs:13238` `dispel()` discards `dispel_type` entirely
  (`let _ = dispel_type;`), filters auras by polarity only (`is_positive() == hostile_to_target`),
  and removes the first `count` in iteration order. `SpellTemplate.dispel` (the type) is available
  on each candidate's source spell (`auras.rs:609`) but unused.
- Difference: a target carrying e.g. a curse debuff *and* a poison debuff, hit by Cure Poison
  (misc = DISPEL_POISON), can have the curse removed instead of the poison — wrong observable
  outcome for the player. Reachable at ≤12 (Cure Disease level 8, druid/shaman/paladin/priest cure
  lines are all low-level). No `SMSG_SPELLDISPELLOG` is sent (cosmetic combat-log gap).
- Suggested fix: in `dispel`, build the dispel mask from `dispel_type` and filter candidates by
  matching `template.dispel` before taking `count`; optionally emit the dispel-log packet.
- Reachable by ≤12/scripted content? Yes, reachable at ≤12 when multiple debuffs of different
  dispel families coexist.
- Resolution: the dispel mask is honoured. `MapState::dispel_mask` (`crates/world-core/src/world.rs`) is `if dispel_type == DISPEL_ALL { DISPEL_ALL_MASK } else { 1u32 << dispel_type.min(31) }` — byte-for-byte `SpellMgr.h`'s `GetDispellMask`, with the constants checked by number against `SharedDefines.h:405-418`: `DISPEL_MAGIC = 1`, `DISPEL_CURSE = 2`, `DISPEL_DISEASE = 3`, `DISPEL_POISON = 4`, `DISPEL_ALL = 7`, `#define DISPEL_ALL_MASK ((1<<1)|(1<<2)|(1<<3)|(1<<4))`. `MapState::dispel` now takes `dispel_type` (the `let _ = dispel_type;` is gone), rejects any holder whose own `spell.dispel` bit is outside the mask, and only then applies the polarity gate — which is itself restricted to `DISPEL_MAGIC` with the charm exception, reproducing `SpellAuraHolder::IsDispellableByMask`'s `if (positive == caster->CanAssistSpell(...)) if (positive || !IsCharm()) return false;` (SpellAuras.cpp:5810-5825). Selection is uniform-random via `pick_dispels`, the count comes from `spells::effect_count(...)` at the DISPEL arm instead of a hardcoded 1, and the previously absent `SMSG_SPELLDISPELLOG` is broadcast (`upstream: Spell::EvaluateResultLists`). Cure Poison can no longer strip a curse. Pinned by `dispel_mask_is_one_type_or_the_whole_set`, `dispel_mask_selects_only_its_bit`, `dispel_mask_zero_selects_any_dispellable_type` (`cargo nextest run -p world-core -E 'test(/dispel_mask/)'` green 2026-08-03).

## F3: EffectInterruptCast applies no school lockout [severity: minor]
- C++: `SpellEffects.cpp:3594` `EffectInterruptCast` calls `LockOutSpells(school,
  GetSpellDuration(m_spellInfo))` in addition to `InterruptSpell`, locking the victim's school for
  the spell's duration (Kick/Pummel/Counterspell silence window).
- Rust: `crates/world-core/src/world.rs:12895-12901` removes the entry from `pending_casts` only;
  the comment notes the school lockout "waits on creature cast histories."
- Difference: an interrupted victim can immediately recast a same-school spell; upstream blocks the
  school for the lockout duration. At ≤12 this affects player Kick/Pummel vs casting creatures.
- Suggested fix: on interrupt, record a per-target school-lockout-until and gate casts/aura on it.
- Reachable by ≤12/scripted content? Reachable (Kick lvl 8, Pummel lvl 1 warriors); effect is the
  silence window, not the interrupt itself, which works.
- Resolution: the school lockout is ported. The `INTERRUPT_CAST` arm of `apply_world_effects` (`crates/world-core/src/world.rs`, `const INTERRUPT_CAST: i32 = 68` == `SpellEffectDefines.h:94`) now reads the interrupted spell's school out of the removed pending cast and calls `self.lock_out_school(target, 1 << interrupted_school, self.sim.dbc.spell_duration_ms(spell.duration_index))`, tagged `upstream: Spell::EffectInterruptCast -> LockOutSpells(school, GetSpellDuration)` — the oracle's handler is `unitTarget->LockOutSpells(GetSpellSchoolMask(curSpellInfo), GetSpellDuration(m_spellInfo));` with the mask taken from the INTERRUPTED spell and the duration from the interrupting one, which is what the port does. `MapState::lock_out_school` writes `sim.school_lockout[(unit, school)] = now + duration` for every bit up to `MAX_SPELL_SCHOOL = 7` (`SharedDefines.h:170`), tagged `upstream: WorldObject::LockOutSpells`, and the gate is consulted before every cast — `school_locked_out(caster, spell.school, now)` in `crates/world-core/src/world/cast_state.rs`, in `MapState::ai_spell_ready` (behind `SPELL_PREVENTION_TYPE_SILENCE`, upstream's `WorldObject::IsSpellReady`) and in `crates/world-core/src/world/pet_ops.rs`. The lockout fires only when a cast was actually interrupted, and the "waits on creature cast histories" comment is gone. Not ported and recorded rather than glossed: upstream also appends a `SPELL_EFFECT_INTERRUPT_CAST` entry to `m_spellLog` (the `SMSG_SPELLLOGEXECUTE` line); the port logs to `tracing` only.

## F4: EffectCreateItem count is not clamped to the item stack maximum [severity: minor]
- C++: `SpellEffects.cpp:1975-1980` `DoCreateItem` sets `num_to_add = max(damage,1)` then clamps
  `if (num_to_add > pProto->Stackable) num_to_add = pProto->Stackable`.
- Rust: `crates/world-core/src/world.rs:12867-12887` (CREATE_ITEM arm) uses
  `effect_count(...).max(1)` and calls `give_item(target, entry, count)` with no stack clamp.
- Difference: a create-item effect whose rolled count exceeds the item's max stack would create the
  full count rather than capping at `Stackable`. For ≤12 conjure (water/food, count well within
  stack) this never triggers.
- Suggested fix: clamp `count` to the item prototype's `stackable` before `give_item`.
- Reachable by ≤12/scripted content? Dormant for the conjure set (counts within stack limits).
- Resolution: FIXED — `Spell::DoCreateItem` (`SpellEffects.cpp:1975-1980`) computes
  `num_to_add = max(damage, 1)` and then caps it at `pProto->Stackable` BEFORE `CanStoreNewItem`, so
  the surplus is never created at all. The port's `give_item` instead split the excess into extra
  stacks. New `create_item_count(rolled, stack_size)` (`world.rs:65397`) wired into the `CREATE_ITEM`
  arm (`world.rs:23662`); an entry with no prototype passes through untouched so `give_item` still
  fails it, matching upstream's `EQUIP_ERR_ITEM_NOT_FOUND` arm. Pinned by a test seen RED
  (`left: 30, right: 20`).

## F5: SPELL_EFFECT_PROFICIENCY sends no SMSG_SET_PROFICIENCY [severity: minor] [reachability: 21810 of 21811 characters]
- C++: `Spell::EffectProficiency` (src/game/Spells/SpellEffects.cpp:2317-2335) ORs the spell's
  `EquippedItemSubClassMask` into the player's `m_WeaponProficiency` / `m_ArmorProficiency` and calls
  `player->SendProficiency(ITEM_CLASS_WEAPON|ITEM_CLASS_ARMOR, mask)`. `Player::SendProficiency`
  (Entities/Player.cpp:17119) writes `SMSG_SET_PROFICIENCY` (`uint8 itemClass; uint32 subclassMask`).
  Proficiency spells are `SPELL_ATTR_PASSIVE`, so they are cast at learn time and re-cast on every
  login — upstream emits these packets on each character login.
- Rust: `rg -n "SET_PROFICIENCY|0x0127|SendProficiency|proficiency" crates/ bin/` finds only the
  `EQUIP_ERR_NO_REQUIRED_PROFICIENCY` result code (crates/world-core/src/inventory.rs:21) and the
  skill-based equip gate (inventory.rs:207-213). Effect 60 has no arm in the effect dispatch and no
  packet is ever sent.
- Difference: the mask itself has no other server reader in classic (the only consumers of
  `GetWeaponProficiency`/`GetArmorProficiency` are the two `SendProficiency` calls), and the equip
  veto is skill-driven in both trees, so gameplay gating is unaffected. What diverges is the wire:
  the 1.12 client never learns which item subclasses this character may use, so its bag/character-pane
  usability shading and equip prediction are wrong. 28 spells carry effect 60; 9125 (armor Generic),
  2382 (weapon Generic) and 9078 (Cloth) are each held by 21810 of 21811 live characters, so every
  login is short at least three packets.
- Suggested fix: add a PROFICIENCY arm to the effect dispatch that accumulates the two masks on the
  `Player` and emits `SMSG_SET_PROFICIENCY` (0x0127, `u8 item_class` + `u32 subclass_mask`), and
  replay both masks at login the way the passive re-cast does upstream.
```
- Resolution: FIXED — the widest-reaching finding in the tier at **21,810 of 21,811 characters**.
  gtker vanilla DOES carry `SMSG_SET_PROFICIENCY` 0x0127 (`u8 ItemClass` + `u32 mask`), so no
  hand-assembly and no `crates/wire` change was needed. `ITEM_CLASS_WEAPON = 2` / `ARMOR = 4` verified
  against `ItemPrototype.h:146`/`:148`.
  The masks are DERIVED from the spellbook rather than stored — upstream they are a pure function of it,
  accumulated by re-casting the passives at login — so no `Player` field and no unowned-file edit was
  required. `apply_proficiency` reproduces upstream's `!(held & subClassMask)` guard INCLUDING its
  "any bit" quirk: a partially overlapping mask is silently dropped upstream too. Wired at three points
  — the effect-60 dispatch arm (60 removed from `SILENT`), `learn_spell`'s passive block, and `enter`
  for the login replay.
  RED: `left: []  right: [[0, 7, 39, 1, 2, 17, 0, 0, 0]]`.

# Acknowledged divergences
- **Hearthstone/home-bind teleport** (`world.rs:13871`, `spells::teleports_home` at
  `spells.rs:1203`): only the `TARGET_LOCATION_DATABASE_HOME_BIND` variant of EffectTeleportUnits
  (effect 5) is implemented; the general DEST_LOCATION teleport is intentionally out of the ≤12
  surface (no ≤12 caster). Faithful for the targeted spells (Hearthstone, Astral Recall).
- **Passive capability effects silenced** (SILENT list at `world.rs:12853`): DUAL_WIELD (40),
  PROFICIENCY (60), WEAPON (25), DODGE (20), PARRY (22), BLOCK (23), DEFENSE (26), SPELL_DEFENSE
  (37), LANGUAGE (39), ATTACK (78), TRADE_SKILL (47), DETECT (49), NONE (0). Verified each number
  against `SpellEffectDefines.h`: 49 is DETECT (not KnockBack), 47 is TRADE_SKILL, all correct. The
  capabilities these grant on learn (parry/block/dual-wield) are supplied by the M4.d combat system
  rather than the cast-time effect — observable behavior preserved.
- **Combo points** (effect 80) handled in the pure executor (`spells.rs:1134`) and applied at
  `world.rs:13843-13855`; grants `value` points capped at 5, finishers consume — matches
  `EffectAddComboPoints`. Caster-is-player gate is implicit (only players hold combo state).
- **SendEvent** (effect 61, `world.rs:12963`): split into `start_dbscript(Event)` +
  `dispatch_event_script`, mirroring upstream `StartEvents_Event` + the native scripted-event path.
- **ScriptEffect** (effect 77, `world.rs:13194`): per-spell arms (Judgement 20271) then native
  script dispatch then dbscript tail — faithful to `EffectScriptEffect`.
- **ApplyAura wiring** (effect 6) routed to the aura engine (in the "already handled" skip list);
  the periodic/aura math is audited in auras__SpellAuras_periodic.md, out of this slice.
- **Dispel count hardcoded to 1** (`world.rs:12903`): upstream uses `damage` (effect value); all
  ≤12 cure/cleanse spells dispel 1, so observable behavior matches for the in-scope set (noted
  alongside F2; raise count from the effect value when widening).

# Deferred (tracked)
- Talents/spellmods (SPELLMOD_RESIST_DISPEL_CHANCE in ProcessDispelList, SPELLMOD_MULTIPLE_VALUE in
  power-drain) — task #51 per KNOWN. Dispel currently rolls no resist chance; consistent with the
  no-spellmod baseline.
- Instances / area-auras-beyond-self / pets-beyond-minimal — M7 per KNOWN; effects routed to
  `log_unported_effect` are EXPECTED-MISSING.

# Ledger & tag discrepancies
- The `SKILL` arm (`world.rs:13013`) carries `// upstream: Spell::EffectLearnSkill` while using
  constant 118 (`SPELL_EFFECT_SKILL` -> `EffectSkill`, a no-op). The tag should reference
  `EffectSkill`/the SpellLearnSkill load path (or, if effect 44 support is added, `EffectLearnSkill`
  for a separate `SKILL_STEP=44` arm). See F1.
- EXPECTED-MISSING effects that fall to `log_unported_effect` and are correctly absent for the ≤12
  surface, recorded for ledger completeness: SUMMON (28, `EffectSummon` — guardian-pet summon, no
  ≤12 caster), SUMMON_WILD (41, `EffectSummonWild` — note: wild *object* 76 is handled, wild
  *creature* 41 is not), SKILL_STEP (44), INSTAKILL (1), KNOCK_BACK (98). None of these has a ≤12
  player caller; whether M5 scripted creatures cast a 41/28/98 spell was not exhaustively traced —
  if a ported EventAI/native creature casts one, it would surface as an untracked gap rather than a
  divergence. Flagging for a content cross-check rather than asserting MISSING.

# Out of scope
- None of the do-NOT-port subsystems (Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractors) appear in
  this slice. Battleground mark-by-mail in `DoCreateItem` (lines 1955-2006) is BG content, out of
  the ≤12 scope and not a finding.

# Coverage
- C++ symbols in slice: EffectTeleportUnits, EffectApplyAura(wiring), EffectSendEvent,
  EffectCreateItem/DoCreateItem, EffectOpenLock(+SendLoot), EffectSummon, EffectLearnSpell,
  EffectDispel(+ProcessDispelList/EvaluateResultLists), EffectInterruptCast, EffectAddComboPoints,
  EffectInstaKill, EffectScriptEffect, EffectKnockBack, EffectLearnSkill/EffectSkill,
  EffectProficiency/Parry/Block/DualWield (passive). ~18 handlers.
  Mapped via tags/dispatch arms: TeleportUnits(partial-home), ApplyAura, SendEvent, CreateItem,
  OpenLock, LearnSpell, Dispel, InterruptCast, AddComboPoints, ScriptEffect, the
  proficiency/parry/block/dual-wield silences (12). Implemented-but-divergent: Dispel(F2),
  Interrupt(F3), CreateItem(F4), SKILL/LearnSkill(F1). Unported/EXPECTED-MISSING: Summon(28),
  SummonWild-creature(41), SkillStep(44), InstaKill(1), KnockBack(98).
- Constant audit: every numeric effect constant in `apply_world_effects` re-checked against
  `SpellEffectDefines.h` and the dispatch table at SpellEffects.cpp:80-179. All verified correct
  EXCEPT the semantic mismatch in F1 (118 vs the cited EffectLearnSkill/44). The SILENT-list 49 was
  specifically confirmed to be DETECT, not KNOCK_BACK (98).
- Delegated (wow_srp/gtker): none in this slice (no wire layouts beyond the unimplemented
  SMSG_SPELLDISPELLOG / SMSG_SPELLINSTAKILLLOG / SMSG_DISPEL_FAILED combat-log packets, which are
  cosmetic and absent).
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` -> 175 passed, 0 failed, 7 ignored.
  No effect-specific test pins the dispel-mask or skill-effect behavior in the findings above.

```markdown
