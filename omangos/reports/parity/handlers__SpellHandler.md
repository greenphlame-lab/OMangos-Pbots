---
area: handlers / SpellHandler
slice: HandleCastSpellOpcode, HandleCancelCastOpcode, HandleCancelAuraOpcode, HandleCancelChanneling, HandleCancelAutoRepeatSpellOpcode, HandlePetCancelAuraOpcode, HandleCancelGrowthAuraOpcode, HandleSelfResOpcode (request-side parse + validation/cancel gates)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F6/F7 resolved and re-verified 2026-08-03; F3/F4/F9 earlier; F2 refuted and F5 a duplicate; F8 and the newly filed F10 remain open)
checked: 2026-06-15
---

<!-- PARTIAL: F1, F3, F4, F6, F7, F9 carry Resolutions (F1/F6/F7 added 2026-08-03); F2 is REFUTED and F5 a DUP in the ledger; F8 and F10 remain open. -->


# Summary
The two core opcode parsers are present and largely faithful. `CMSG_CAST_SPELL`
unpacks `SpellCastTargets` (unit / gameobject / item slots) correctly via the
typed crate and routes into `begin_cast`, whose known-spell gate (NotKnown),
item-cast exemption, and already-casting gate (SpellInProgress) match the C++
`HandleCastSpellOpcode`. `CMSG_CANCEL_AURA` reproduces the PASSIVE +
NO_AURA_CANCEL attribute gates with byte-correct constants and the
positive-only cancel rule, which covers the common case. The divergences are:
(1) the handler-side **passive-spell cast rejection** (`IsPassiveSpell` in
`HandleCastSpellOpcode`) is absent from `begin_cast`; (2) **`SelectAuraRankForLevel`**
target-level rank downscaling and (3) **`HasMissingTargetFromClient`**
target fill-in are both missing from the cast parse; (4) the cancel-aura
**channeled-spell interrupt** and **non-own area-aura refusal** branches are
not reproduced; (5) `CMSG_CANCEL_CAST` and `CMSG_CANCEL_CHANNELLING` are
conflated onto one `cancel_cast` handler that ignores the spell-id argument;
and (6) `CMSG_SELF_RES` (HandleSelfResOpcode), the auto-repeat cancel, and
`CMSG_PET_CANCEL_AURA` are unhandled. None of these gaps is enumerated under a
"Missing — owners" task in the ledger, so the substantive ones are
untracked-gap findings.

**Fix log.** 2026-08-01: F3 is FIXED (see its `Resolution` bullet). 2026-08-01:
F4 is FIXED (channeled-spell + non-own area-aura arms; see its `Resolution`).
The rest of this summary describes the state at the 2026-06-15 audit and still
holds for F1, F2 and F5-F9.

# Findings

## F1: Passive spells are not rejected at the cast handler [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:354 (`HandleCastSpellOpcode`):
  `if (!((Player*)mover)->HasActiveSpell(spellId) || IsPassiveSpell(spellInfo))`
  — a passive spell, even though it sits in the spellbook, is rejected
  ("cheater? kick? ban?") and the packet is dropped.
- Rust: crates/world-core/src/world.rs:14231 (`begin_cast`): the only spellbook
  gate is `if item.is_none() && !player.spells.contains(&spell_id)` →
  `Reason::NotKnown`. There is no `is_passive(spell)` rejection anywhere in
  `begin_cast`, even though `spells::is_passive` exists
  (crates/world-core/src/spells.rs:512) and is used elsewhere (learnSpell,
  world.rs:27460).
- Difference: a crafted `CMSG_CAST_SPELL` naming a known passive spell (any
  `SPELL_ATTR_PASSIVE = 0x40` aura the player has learned) is run through the
  full cast pipeline (SMSG_SPELL_START, power cost, GCD) instead of being
  silently dropped. The C++ treats this as a cheat signal and refuses. Low
  reachability (the client never casts passives), but it is a faithfulness and
  trust-the-client gap.
- Suggested fix: add `if item.is_none() && spells::is_passive(spell) { return; }`
  alongside the spellbook gate at world.rs:14231, dropping the packet with no
  cast-result (the C++ sends nothing). Do NOT apply.
- Resolution: `begin_cast` carried only the spellbook gate. `cast_state::begin_cast` in `crates/world-core/src/world/cast_state.rs` now carries `if item.is_none() && spells::is_passive(spell) { return false; }` immediately after `if item.is_none() && !player.spells.contains(&spell_id) { return false; }`, dropping the packet with no SMSG_CAST_RESULT exactly as `HandleCastSpellOpcode` (SpellHandler.cpp:354) does for `!HasActiveSpell(spellId) || IsPassiveSpell(spellInfo)`. `spells::is_passive` (`crates/world-core/src/spells.rs`) tests `attributes & 0x40`, checked by number against `SPELL_ATTR_PASSIVE` = 0x00000040 (SpellDefines.h:36). The item-cast exemption is upstream's own: the passive gate sits inside the `mover->GetTypeId() == TYPEID_PLAYER` direct-cast arm, which an item cast never enters. Real location is `world/cast_state.rs` `begin_cast`, not the report's world.rs:14231.

## F2: SelectAuraRankForLevel target-level rank downscaling is missing [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:389-394 (`HandleCastSpellOpcode`): after
  reading targets, if there is a unit target the cast spell is swapped to
  `sSpellMgr.SelectAuraRankForLevel(spellInfo, target->GetLevel())` — a
  buff/aura cast on a lower-level target is downgraded to the rank appropriate
  for that target's level before `Spell` is constructed.
- Rust: MISSING. Tags searched: `SelectAuraRankForLevel`, `aura_rank`,
  `rank_for_level` — no hits in crates/ or bin/. `begin_cast`
  (world.rs:14197) uses the client-named `spell_id` unchanged.
- Difference: casting a high rank of a beneficial aura on a low-level target
  applies the full-rank spell instead of the level-appropriate rank. Observable
  for buffs cast on low-level players/pets (e.g. a high-rank Power Word:
  Fortitude on a level-10 alt applies the full version rather than the
  downscaled rank the client/server pair would normally select). Affects buff
  magnitude/duration parity, not control flow.
- Suggested fix: after target resolution, when a unit target exists, look up the
  level-appropriate aura rank and substitute the spell template before pricing
  and SMSG_SPELL_START. Requires a spell-chain/rank table. Do NOT apply.

## F3: HasMissingTargetFromClient unit-target fill-in is missing [severity: major]
- C++: src/game/Spells/SpellHandler.cpp:396-397 (`HandleCastSpellOpcode`):
  `if (HasMissingTargetFromClient(spellInfo)) targets.setUnitTarget(mover->GetTarget());`
  — for spells whose effect-0 target-A is not itself a unit-target type but a
  later effect IS (SpellMgr.h:1030), the client omits the unit target and the
  server fills it from the caster's current selection/target.
- Rust: MISSING. Tags searched: `HasMissingTargetFromClient`, `missing_target`
  — no hits. The cast arm (server.rs:2080-2106) only takes the explicit unit /
  gameobject / item target the client packed; when the unit slot is empty and
  the spell is offensive, `begin_cast` (world.rs:14345-14351) fails with
  `BadTargets` rather than substituting the caster's selection.
- Difference: spells whose primary effect is non-unit-targeted but a secondary
  effect needs the current target (the `HasMissingTargetFromClient` set) will
  fail with BadTargets when the client legitimately omits the unit target,
  instead of resolving against the caster's selected target. Concrete trigger
  depends on the affected spell set (effect-0 target-A non-unit, effect-1/2 or
  any target-B unit-target). 
- Suggested fix: port `HasMissingTargetFromClient` against
  EffectImplicitTargetA/B and, when true and no unit target was sent, fill the
  unit target from the caster's stored selection before `begin_cast`. Note the
  caster selection map already exists (`selections`). Do NOT apply.
- Resolution: FIXED 2026-08-01. `is_unit_target_target` +
  `has_missing_target_from_client` + `client_cast_target` + `caster_target`
  added to `crates/world-core/src/world/cast_state.rs:285-395` (the five missing
  target enumerators at :293-303, `is_unit_target_target` :310,
  `has_missing_target_from_client` :332, `client_cast_target` :369,
  `caster_target` :385), called from `begin_cast` at
  `crates/world-core/src/world/cast_state.rs:474` — immediately after the
  spellbook/passive gates and before any cast check reads the target, which is
  where the reference does it (after `HasActiveSpell`/`IsPassiveSpell`, before
  `Spell::SpellStart`). Tests:
  `crates/world-core/src/world/cast_state.rs:1359-1513` (9 tests).

### Upstream re-read (verified, not trusted)

- `SpellMgr.h:1030-1043` `HasMissingTargetFromClient`: `false` when effect 0's
  target A is itself a unit target ("client only checks effect 0 target A");
  otherwise `true` if any of effect 1/2's target A **or any of the three target
  B** is one. Ported verbatim.
- `SpellMgr.h:1013-1028` `IsUnitTargetTarget` — the eight enumerators, each
  checked against `SpellTargetDefines.h` by NUMBER, not name:
  `TARGET_UNIT_ENEMY 6` (:30), `TARGET_UNIT_FRIEND 21` (:45), `TARGET_UNIT 25`
  (:49), `TARGET_UNIT_PARTY 35` (:59), `TARGET_UNIT_FRIEND_AND_PARTY 37` (:61),
  `TARGET_UNIT_FRIEND_CHAIN_HEAL 45` (:69),
  `TARGET_LOCATION_CASTER_TARGET_POSITION 53` (:77), `TARGET_UNIT_RAID 57`
  (:81). Three of the eight already existed in `crates/world-core/src/spells.rs`
  (`TARGET_UNIT_ENEMY`, `TARGET_UNIT`, `TARGET_UNIT_FRIEND_CHAIN_HEAL`) and are
  reused; the other five are declared in `cast_state.rs` because `spells.rs` was
  not in this dispatch's ALLOWED_FILES. A follow-up may move all five next to
  their siblings in `spells.rs:45-67` — pure relocation, no behaviour.
  All eight are pinned by
  `the_unit_target_enumerators_match_the_upstream_enum`.
- `SpellHandler.cpp:396-397` fills the slot from `mover->GetTarget()`;
  `Unit::GetTarget` (`Unit.cpp:6903-6930`) reads `UNIT_FIELD_TARGET` and
  resolves it through `GetMap()->GetUnit(guid)`, i.e. `nullptr` unless the guid
  still names a **unit on the same map**. `caster_target` mirrors both halves
  (`sim.selections`, which `MapCommand::SetSelection` keeps in step with the
  broadcast `UNIT_FIELD_TARGET`, filtered to `Entity::Player | Entity::Creature`).
- `SpellCastTargets::setUnitTarget` (`Spell.cpp:142-151`) **returns without
  doing anything on `nullptr`** — a caster with nothing selected leaves the cast
  exactly as the client sent it. Reproduced
  (`a_caster_with_nothing_selected_leaves_the_cast_untouched`).
- Same call in `Player::CastItemUseSpell` (`Player.cpp:7580-7581`) — the port's
  item-use path (`world.rs use_item` → `begin_cast`) is covered by the same
  edit. `PetHandler.cpp:793` is the third site; the port has no pet-cast opcode
  (out of slice).

### Deliberate reduction, documented

The reference OVERWRITES the packet's unit slot; the port substitutes only into
an EMPTY slot. `begin_cast` is one entry point for casts the reference reaches
through several — the client cast (`world.rs:14938`) and the item-use cast
(`world.rs:55138`), which both fill in, plus the bot AI (`bot_ops.rs:352/364`),
the charmed-player AI (`world.rs:32763`) and the script-verb cast
(`world.rs:2292`), which name their unit directly and never fill in. The two
forms are identical at both fill-in sites: for every spell in the set effect 0's
target A is *by definition* not a unit target, so the 1.12 client packs no
`TARGET_FLAG_UNIT` guid and the slot is always empty when the substitution runs.
Measured — the effect-0 target-A values across the whole 36-spell set are only
`0` (NONE), `1` (CASTER), `16`, `18`, `24`, `38`; none makes the client send a
unit guid. Overwriting unconditionally would instead have redirected an AI-named
cast onto a stale selection.

### Reachability, re-measured 2026-08-01 (live `vanilla.spell_template`)

```
WITH u AS (SELECT unnest(ARRAY[6,21,25,35,37,45,53,57]) t)
SELECT count(*) FROM vanilla.spell_template s
WHERE s.effectimplicittargeta1 NOT IN (SELECT t FROM u)
  AND (s.effectimplicittargeta2 IN (SELECT t FROM u) OR s.effectimplicittargeta3 IN (SELECT t FROM u)
    OR s.effectimplicittargetb1 IN (SELECT t FROM u) OR s.effectimplicittargetb2 IN (SELECT t FROM u)
    OR s.effectimplicittargetb3 IN (SELECT t FROM u));
 count
-------
    36
```

**36**, confirming the triage. Notable carriers, with their target columns:

| id(s) | spell | a1,a2,a3 / b1,b2,b3 |
|---|---|---|
| 5143, 5144, 5145, 8416, 8417, 10211, 10212, 25345 | **Arcane Missiles ranks 1-8** (family 3, spelllevel 8/16/24/32/40/48/56/56) | 1,6,0 / 0,0,0 |
| 15735, 15790, 22272 | Arcane Missiles (creature copies) | 1,6,6 / 0,0,0 |
| 7655 | Hex of Ravenclaw (level 24) | 1,6,0 / 0,0,0 |
| 13278 | Gnomish Death Ray (engineering trinket) | 1,6,0 / 0,0,0 |
| 10771 | Soul Shatter | 24,25,0 / 0,0,0 |
| 26393 | Elune's Blessing | 18,25,0 / 8,0,0 |
| 29134 | Maypole (level 20) | 1,25,1 / 0,0,0 |
| 16527, 16530 | Worg Sentry / Smolderweb Protection (the target-B carriers) | 1,0,0 / 21,0,0 |
| 30169 | Massive Mortar | 16,25,0 / 0,0,0 |
| 16053 | Dominion of Soul | 38,1,6 / 0,0,0 |
| 23015 | Crystal Prison | 38,38,38 / 0,6,0 |
| 1504-1508, 1663-1665, 2924-2925, 4102, 6544, 24393, 26108, 28839 | creature abilities and `zzOLD` rows | a1 = 0 or 1 |

A levelling mage's core nuke is in the set, as the re-grade said.

### What the fill-in makes newly reachable

Before: a mage's `CMSG_CAST_SPELL` for Arcane Missiles carries `TARGET_FLAG_SELF`
and no guid, so `begin_cast` received `target = None`; the spell is not
`spells::is_offensive` (both its effects are `APPLY_AURA`, not damage), so it
took the `None => caster` arm and the whole cast resolved onto the mage — the
enemy-side dummy aura landed on the caster and `UNIT_FIELD_CHANNEL_OBJECT`
pointed at the caster. After: effect 1 (`TARGET_UNIT_ENEMY`, per
`spells::split_effects_by_caster_target`) lands on the selection, and
`start_spell_channel` (`world.rs:27738`) points the channel object at it, so the
newly-live paths for these 36 spells are `try_reflect` /
`spell_hit_result` / hostile-aura application / threat against a real enemy —
all of them the paths any ordinary enemy-targeted cast already takes.

### Adjacent gap found while checking that (NOT F3, NOT fixed — different file)

Arcane Missiles' damage does not come from the cast, it comes from the effect-0
aura's periodic trigger (aura 23, `EffectTriggerSpell = 7268`). The port fires it
as `execute_cast(world, caster, trigger, holder, …)` at
`crates/world-core/src/world/aura_state.rs:997-999` — i.e. at the **aura
holder**, which for Arcane Missiles is the caster himself, so the missiles
resolve against the mage. Upstream re-picks the trigger's target first:
`Aura::TriggerSpell` (`SpellAuras.cpp:1148-1156`) calls
`Aura::PickTargetsForSpellTrigger` (`SpellAuras.cpp:832-857`), which for a
trigger spell whose own effect-0 target A is `TARGET_UNIT_ENEMY` or
`TARGET_UNIT` sets `triggerCaster = GetCaster()` and
`triggerTarget = triggerCaster->GetTarget()` ("This will default to channel
target for channels"), and for `TARGET_UNIT_FRIEND`/`TARGET_UNIT_CASTER` uses
the holder, and for the location/script modes clears the target. Note the
preceding `if (target->GetObjectGuid() == casterGUID) triggerCaster = target;`
and its comment, which names spell 15790 — an Arcane Missiles copy — explicitly.
So F3 is necessary but not sufficient for Arcane Missiles to damage its target;
the other half is a `PickTargetsForSpellTrigger` port in `aura_state.rs`, which
this dispatch does not own. It reads the same `caster_target` this fix adds.
Exact patch shape for whoever owns `aura_state.rs`:
```rust
// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PickTargetsForSpellTrigger`
let trigger_target = match world.sim.spell_store.get(value)
    .and_then(|t| t.implicit_target_a.first().copied()) {
    Some(spells::TARGET_UNIT_ENEMY | spells::TARGET_UNIT) =>
        cast_state::caster_target(world, caster).unwrap_or(holder), // GetCaster()->GetTarget()
    _ => holder,
};
```
(`caster_target` would need `pub(crate)` at that point; today it is private to
`cast_state`.)

### Transcripts

RED — tests written first, against the unfixed code
(`SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/cast_state/)'`):

```
error[E0432]: unresolved imports `super::TARGET_LOCATION_CASTER_TARGET_POSITION`,
 `super::TARGET_UNIT_FRIEND`, `super::TARGET_UNIT_FRIEND_AND_PARTY`, `super::TARGET_UNIT_PARTY`,
 `super::TARGET_UNIT_RAID`, `super::client_cast_target`, `super::has_missing_target_from_client`
    --> crates/world-core/src/world/cast_state.rs:1251:9
     |
1251 |         TARGET_LOCATION_CASTER_TARGET_POSITION, TARGET_UNIT_FRIEND, TARGET_UNIT_FRIEND_AND_PARTY,
     |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |         no `TARGET_LOCATION_CASTER_TARGET_POSITION` in `world::cast_state`
1252 |         TARGET_UNIT_PARTY, TARGET_UNIT_RAID, client_cast_target, has_missing_target_from_client,
     |                                              ^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |                                              no `client_cast_target` in `world::cast_state`
     |                                                  no `has_missing_target_from_client` in `world::cast_state`
error: could not compile `world-core` (lib test) due to 2 previous errors
```

GREEN — after the fix:

```
    Starting 9 tests across 1 binary (1082 tests skipped)
        PASS [   0.002s] (1/9) world-core world::cast_state::tests::arcane_missiles_asks_the_server_to_fill_the_unit_target
        PASS [   0.003s] (2/9) world-core world::cast_state::tests::the_unit_target_enumerators_match_the_upstream_enum
        PASS [   0.003s] (3/9) world-core world::cast_state::tests::a_spell_outside_the_set_keeps_the_client_target
        PASS [   0.003s] (4/9) world-core world::cast_state::tests::a_self_only_spell_needs_no_fill_in
        PASS [   0.003s] (5/9) world-core world::cast_state::tests::a_spell_whose_first_effect_names_a_unit_needs_no_fill_in
        PASS [   0.004s] (6/9) world-core world::cast_state::tests::an_explicitly_targeted_cast_keeps_the_named_unit
        PASS [   0.004s] (7/9) world-core world::cast_state::tests::a_unit_target_in_a_b_slot_also_asks_for_the_fill_in
        PASS [   0.004s] (8/9) world-core world::cast_state::tests::a_caster_with_nothing_selected_leaves_the_cast_untouched
        PASS [   0.004s] (9/9) world-core world::cast_state::tests::the_missing_unit_target_comes_from_the_casters_selection
     Summary [   0.005s] 9 tests run: 9 passed, 1082 skipped
```

Whole-crate gates (`cargo fmt --check -p world-core`;
`SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings`;
`SQLX_OFFLINE=true cargo nextest run -p world-core`):

```
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 23.49s
     Summary [   0.250s] 1082 tests run: 1082 passed, 14 skipped
```

(An intermediate clippy run failed inside
`crates/world-core/src/entities/graveyard_db.rs` — a concurrent agent's
half-applied signature change, unrelated to this edit. Re-run to green once that
file settled.)

### Suspected upstream bug

None. `setUnitTarget`'s silent no-op on a null target looks like an oversight but
is load-bearing (a targetless caster must not have a good client target cleared),
and it is reproduced as-is.

Resolution: not an upstream bug; the no-op is correct and stays. No UPSTREAM_BUGS entry.

## F4: cancel-aura channeled-spell interrupt + non-own area-aura refusal missing [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:474-485 (`HandleCancelAuraOpcode`):
  after the positivity gate, (a) for a channeled spell, if the player is
  currently channeling that exact spell, `InterruptSpell(CURRENT_CHANNELED_SPELL)`
  and return; (b) a holder whose caster is not the player AND whose spell has an
  area-aura effect cannot be cancelled (`HasAreaAuraEffect` → return). Also the
  possessed/charmed guard at :446 (`UNIT_FLAG_POSSESSED || HasCharmer()` →
  return) and the icon gate at :434 (`SPELL_ATTR_EX_NO_AURA_ICON`).
- Rust: crates/world-core/src/world.rs:32505-32525 (`cancel_aura`): checks
  PASSIVE | NO_AURA_CANCEL attrs (32512) and requires the aura be positive
  (32516-32520), then calls `remove_aura`. There is no `stop_spell_channel`
  call (16892), no area-aura caster-ownership check, and no possessed/charmed
  guard. The doc comment (32502-32504) explicitly defers the possession,
  channeled-spell, and area-aura exceptions and the icon gate.
- Difference: if a channeled spell applies a positive self-aura and the client
  sends `CMSG_CANCEL_AURA` for it (the secondary cancel route — the primary is
  CMSG_CANCEL_CHANNELLING), Rust removes the aura but leaves the channel
  running in `spell_channels` (the ticks/visual continue until the timer ends),
  whereas C++ interrupts the channel. The non-own area-aura case (a raid buff
  whose aura you carry but did not cast) is removable in Rust but refused in
  C++ — but since the port models such auras in the positive slots, a player
  could right-click off a beneficial area aura cast by someone else. Possession
  is not modeled, so the possessed-guard omission is presently moot.
- Suggested fix: in `cancel_aura`, when the spell is channeled and the player is
  channeling it, call `stop_spell_channel` and return; and refuse cancel when
  the holder's caster guid is not the player and the spell carries an area-aura
  effect. Skip the possessed guard until possession exists. Do NOT apply.
- Resolution: both named halves applied 2026-08-01, re-verified against today's tree 2026-08-02;
  the full write-up and its RED/GREEN transcripts are the `## Resolution (F4)` section below, kept
  intact. Live code: `cancel_aura_action`
  (`crates/world-core/src/world/aura_state.rs:1880-1897`) returns `InterruptChannel` when
  `spells::is_channeled(spell) && channeling == Some(spell.id)`, `Refuse` when the spell is
  channeled and that channel is NOT running — upstream's `return` sits OUTSIDE the inner test, so a
  channeled spell's aura never reaches the removal at all — and `Refuse` when
  `aura_caster != player && spells::has_area_group_aura(spell)`, else `Remove`. The area-aura
  predicate is by effect id: `APPLY_AREA_AURA_PARTY = 35` and `APPLY_AREA_AURA_PET = 119`
  (`crates/world-core/src/spells.rs:588-594`), the exact pair `SpellMgr.h` `IsAreaAuraEffect` tests,
  and NOT `27` (`PERSISTENT_AREA_AURA`). The action is dispatched from `cancel_aura` at
  `aura_state.rs:1932`. Deliberately still out, as the suggested fix asked: the possessed/charmed
  guard (possession is unmodelled) and the `SPELL_ATTR_EX_NO_AURA_ICON` gate.

### Triage claims, re-checked 2026-08-01

- "`ActiveAura.caster` already exists" — TRUE (`crates/world-core/src/auras.rs`, read at
  `world/aura_state.rs` for every removal dispatch). The cancel path now reads it.
- "the channel arm is already done" — HALF TRUE. `cancel_aura` had gained a
  `stop_spell_channel` arm (moved into `crates/world-core/src/world/aura_state.rs`
  since the June audit), but it only fired when the player was channeling *that
  exact spell*; upstream's `return` sits OUTSIDE that inner test —
  `if (IsChanneledSpell(spellInfo)) { if (curSpell && curSpell->Id == spellId)
  InterruptSpell(CURRENT_CHANNELED_SPELL); return; }` — so a channeled spell's aura
  never reaches `RemoveAurasDueToSpellByCancel` at all. The port fell through to
  `remove_aura` in that case. Fixed with the area-aura half.
- "161 area-aura spells" — the live `vanilla.spell_template` measures **186**
  (`effect1|effect2|effect3 IN (35, 119)`); the count is the same order and does not
  change the grade. Effect ids verified by number: `SPELL_EFFECT_APPLY_AREA_AURA_PARTY
  = 35` (SpellEffectDefines.h:61), `_PET = 119` (:145) — the exact pair
  `SpellMgr.h:897 IsAreaAuraEffect` tests, and `27` (`PERSISTENT_AREA_AURA`) is NOT one
  of them.

## Resolution (F4)

FIXED 2026-08-01 (the channeled + area-aura halves; the possessed/charmed guard and the
`SPELL_ATTR_EX_NO_AURA_ICON` gate stay out — possession is unmodelled, and the icon gate is the
pre-existing documented skip). `CancelAuraAction` +
`cancel_aura_action` (`crates/world-core/src/world/aura_state.rs:1525` / `:1546`) port the tail of
`HandleCancelAuraOpcode` from the `IsChanneledSpell` branch to
`RemoveAurasDueToSpellByCancel`:

- channeled spell + that channel running → `InterruptChannel` (`stop_spell_channel`, which lifts the
  aura on both the channel target and the caster, so the cancel still ends the aura);
- channeled spell + no such channel → `Refuse` (upstream's unconditional `return`);
- an area aura (`APPLY_AREA_AURA_PARTY` 35 / `_PET` 119, via `spells::has_area_group_aura`) whose
  `ActiveAura.caster` is not the cancelling player → `Refuse`;
- otherwise `Remove`.

Call site `crates/world-core/src/world/aura_state.rs:1571-1610`: the positivity check became a
`find` so the matched aura's caster guid is in hand, and the Silithyst drop-flag hook now runs only
on the `Remove` arm (it precedes no refusal upstream either; spell 29519 is neither channeled nor an
area aura nor foreign, so its behaviour is unchanged).

### What the fix makes newly reachable (rule 4)

`spells::has_area_group_aura` gains a second caller (it previously served only the area-aura teardown
on holder loss). The `Refuse` arms make `remove_aura` unreachable from `CMSG_CANCEL_AURA` for two
classes of aura — foreign party/pet auras and channeled spells with no live channel — so a client
that sends the opcode for either now gets silence, which is exactly what the reference does (no
`SMSG` is sent on any of these paths).

### Transcripts

RED — tests written first, against the unfixed code
(`cargo nextest run -p world-core -E 'test(/cancel/)'`):

```
error[E0432]: unresolved imports `super::CancelAuraAction`, `super::cancel_aura_action`
    --> crates/world-core/src/world/aura_state.rs:1587:57
error: could not compile `world-core` (lib test) due to 1 previous error
```

GREEN — after the fix:

```
        PASS [   0.003s] world-core world::aura_state::tests::a_foreign_ordinary_buff_still_cancels
        PASS [   0.002s] world-core world::aura_state::tests::cancelling_a_live_channels_aura_interrupts_the_channel
        PASS [   0.002s] world-core world::aura_state::tests::your_own_area_aura_still_cancels
        PASS [   0.007s] world-core world::aura_state::tests::a_foreign_area_aura_cannot_be_cancelled
     Summary [   0.008s] 22 tests run: 22 passed, 1090 skipped
```

(the other two — `the_area_aura_effect_ids_match_the_upstream_enum` and
`a_channeled_spells_aura_is_refused_when_nothing_is_channeling` — do not match that selector; both
pass in the whole-crate run below.)

Whole crate (`rustfmt --check` on `aura_state.rs`; `cargo nextest run -p world-core`, live DB —
`SQLX_OFFLINE=true` cannot build the crate while a concurrent agent's uncached `sqlx::query!` is in
flight):

```
     Summary [   0.249s] 1099 tests run: 1099 passed, 14 skipped
```

`cargo clippy -p world-core --all-targets -- -D warnings`: clean. (Two intermediate runs were red
inside `crates/world-core/src/world.rs` — a concurrent agent's half-applied `summon_corpse_linger`
move, no diagnostic ever in `aura_state.rs`; re-run to green once that file settled.)

### Suspected upstream bug

None. The `return` outside the inner channel test reads like an oversight (it refuses the cancel of a
channeled spell's *leftover* aura), but it is reproduced bug-for-bug.

Resolution: not an upstream bug. vMaNGOS `HandleCancelAuraOpcode` returns from the channeled arm the
same way, and a channeled spell's aura ends with its channel, so the refusal stays. No UPSTREAM_BUGS
entry.

## F5: CMSG_SELF_RES (HandleSelfResOpcode) is unhandled [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:553-565 (`HandleSelfResOpcode`): empty
  body; if `PLAYER_SELF_RES_SPELL` is set, cast that spell on self (Soulstone
  resurrection, Shaman Reincarnation, Twisting Nether) and clear the field.
- Rust: MISSING. Tags searched: `self_res`, `SELF_RES_SPELL`, `reincarnat`,
  `soulstone` — no hits. The opcode reaches the unhandled-opcode warn arm
  (server.rs:2186 `_ => {}` → warn). The only revive path is the spirit-healer
  activate (world.rs `spirit_healer_activate`).
- Difference: a dead player holding a Soulstone or a Shaman with Reincarnation
  available sees the self-resurrect button but clicking it does nothing — the
  self-res spell is never cast and `PLAYER_SELF_RES_SPELL` is never set or
  consumed. (Note: `PLAYER_SELF_RES_SPELL` is also never written on the
  granting side, so the field plumbing is wholly absent, not just the handler.)
- Suggested fix: model `PLAYER_SELF_RES_SPELL` (set when a soulstone/reincarnation
  effect lands on a living player, or when the corresponding talent is active on
  death) and on `CMSG_SELF_RES` cast it on self and clear the field. Do NOT
  apply.

## F6: CMSG_CANCEL_AUTO_REPEAT_SPELL is unhandled [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:534-539 (`HandleCancelAutoRepeatSpellOpcode`):
  `_player->GetMover()->InterruptSpell(CURRENT_AUTOREPEAT_SPELL)` — stops Auto
  Shot / Shoot (wand) auto-repeat. Deliberately sends no ack (the comment notes
  the client would loop).
- Rust: MISSING. Tags searched: `CANCEL_AUTO_REPEAT`, `auto_repeat`,
  `autorepeat`, `auto_shot`, `CURRENT_AUTOREPEAT` — no hits. The opcode reaches
  the warn arm. There is no auto-repeat (Auto Shot / wand) spell mechanic in
  the port at all (`CURRENT_AUTOREPEAT_SPELL` slot unmodeled).
- Difference: ranged auto-repeat (hunter Auto Shot, wand Shoot) cannot be
  cancelled — but since the auto-repeat slot itself is unmodeled, there is
  nothing to cancel today, so this is latent. It becomes a real gap once
  auto-repeat ranged casting is implemented.
- Suggested fix: implement together with the auto-repeat ranged-cast slot; on
  this opcode clear the caster's auto-repeat spell with no client ack. Do NOT
  apply.
- Resolution: there was no auto-repeat slot at all to cancel. `CMSG_CANCEL_AUTO_REPEAT_SPELL` (0x026D, Opcodes.h:659 == the crate's 0x026D) now dispatches in `bin/vanilla-world/src/server.rs` -> `MapHandle::cancel_auto_repeat` -> `MapCommand::CancelAutoRepeat` -> `fn cancel_auto_repeat` in `crates/world-core/src/world.rs`, which removes the `sim.melee.auto_repeat` entry and sends the bodyless `SMSG_CANCEL_AUTO_REPEAT`. The slot the finding called unmodelled now exists (`sim.melee.auto_repeat`, driven by `fn update_auto_repeat`, with `fn interrupt_auto_repeat_on_move` and the ammo spend in `fn consume_ranged_ammo`). The ack is faithful, contrary to the ledger row's "the C++ deliberately sends NO ack": the handler body is only `_player->GetMover()->InterruptSpell(CURRENT_AUTOREPEAT_SPELL)` (SpellHandler.cpp:534-539), and `Unit::InterruptSpell` (Unit.cpp:4316-4325) calls `((Player*)this)->SendAutoRepeatCancel()` for a player, which is `WorldPacket(SMSG_CANCEL_AUTO_REPEAT, 0)` to `GetSession()` (Player.cpp:16582-16586). The port matches that audience exactly - `const fn auto_repeat_cancel_audience` (`crates/world-core/src/world.rs`) returns the shooter's own session and only for a player - so the broadcast the ledger row flagged is gone; it was filed as this report's F9 and is closed. e2e coverage at `bin/vanilla-world/src/e2e.rs`.

## F7: CMSG_PET_CANCEL_AURA is unhandled [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:491-527 (`HandlePetCancelAuraOpcode`):
  reads `guid` + `spellId`, validates the spell exists, the creature is the
  player's pet or charm, and is alive (dead → `FEEDBACK_PET_DEAD`), then
  `pet->RemoveAurasDueToSpell(spellId)`.
- Rust: MISSING. Tags searched: `pet_cancel`, `PetCancelAura` — no hits; opcode
  reaches the warn arm.
- Difference: a player cannot right-click a buff/debuff off their pet. Given the
  port's pets are "minimal" (M4.s memory note), this is consistent with that
  partial surface but still a gap for pet aura management.
- Suggested fix: validate pet/charm ownership + alive, then remove the named
  aura from the pet. Tie to the pet-aura model. Do NOT apply.
- Resolution: `CMSG_PET_CANCEL_AURA` (0x026B, Opcodes.h:657 == the crate's 0x026B) had no dispatch arm; it now dispatches at `ClientOpcodeMessage::CMSG_PET_CANCEL_AURA` in `bin/vanilla-world/src/server.rs` -> `MapHandle::pet_cancel_aura` -> `pet_ops::pet_cancel_aura` in `crates/world-core/src/world/pet_ops.rs`, which requires `world.sim.controlled.active_pet_of(player)` to equal the named guid and the pet to be alive before `aura_state::remove_aura(world, pet, spell)` - the ownership plus alive validation the suggested fix asked for, then `RemoveAurasDueToSpell` (SpellHandler.cpp:491-527). NOT closed by this bullet, and neither was claimed by F7: the dead arm returns silently instead of `pet->SendPetActionFeedback(FEEDBACK_PET_DEAD)` (SpellHandler.cpp:520-524), and there is no `HasCharm(guid)` branch (SpellHandler.cpp:514) so a charmed unit is refused; both are filed as F10 below.

## F8: CMSG_CANCEL_CAST ignores the spell-id and is conflated with CMSG_CANCEL_CHANNELLING [severity: minor]
- C++: src/game/Spells/SpellHandler.cpp:404-420 (`HandleCancelCastOpcode`) vs
  541-551 (`HandleCancelChanneling`): CancelCast reads a spellId and calls
  `InterruptNonMeleeSpells(false, spellId)` (the spellId scopes the interrupt to
  that running cast); CancelChanneling reads-and-discards the spellId and
  interrupts only `CURRENT_CHANNELED_SPELL`. They are distinct slots.
- Rust: bin/vanilla-world-server/src/server.rs:2112-2116 routes BOTH
  `CMSG_CANCEL_CAST` and `CMSG_CANCEL_CHANNELLING` to a single
  `map.cancel_cast(player_guid)` (the spell-id arg is dropped at the dispatch).
  The handler (world.rs:9612-9619) removes any `pending_casts` entry, frees the
  GCD, and `stop_spell_channel` — i.e. CANCEL_CAST also tears down a running
  channel and CANCEL_CHANNELLING also tears down a pending cast.
- Difference: observably both opcodes "stop whatever the player is
  casting/channeling", which is close to correct because a player has at most
  one of {pending cast, channel} active. The two edges that differ: CANCEL_CAST
  does not scope to the named spellId (a stale CANCEL_CAST for an already-
  replaced spell would still cancel the current one), and CANCEL_CAST will also
  silently stop a channel (and vice-versa). Low impact in practice; noted for
  faithfulness. The GCD-free-on-cancel (world.rs:9616) is an extra not in the
  C++ cancel path (C++ leaves the GCD running) — minor and player-favorable.
- Suggested fix: split the two opcodes; have CANCEL_CAST interrupt only a
  pending (non-channel) cast matching the spell-id, and CANCEL_CHANNELLING
  interrupt only the channel; reconsider the GCD reset. Do NOT apply.
- Resolution: FIXED, atomically across `server.rs` and `world.rs`. `InterruptNonMeleeSpells`
  (`Unit.cpp:4398-4411`) has THREE id-scoped arms — generic, auto-repeat, channel — and
  `HandleCancelChanneling` reads-and-discards its id and touches only the channel.
  `MapCommand::CancelCast { caster, spell }` plus a new `MapCommand::CancelChanneling`;
  `MapState::cancel_cast(caster, spell)` implements all three arms (`spell == 0` meaning "cancel
  whatever is running"); `server.rs:3296` split into two arms passing `cancel.id` / discarding it.
  RED via mutation, three transcripts: `a cancel naming another spell must not stop the running cast`,
  `the auto-repeat slot IS one of the three InterruptNonMeleeSpells arms`, and `the channel cancel must
  not touch the generic cast slot`.
- The GCD sub-claim's refutation is CONFIRMED and the code left untouched: `Spell::cancel`
  (`Spell.cpp:3018-3023`) does `ResetGCD` in the CREATED/TARGETING/CASTING arm and the CHANNELING arm
  falls past it — so the port's "reset only when a pending cast was removed" is already exact.

## F9: the auto-repeat cancel is broadcast, where upstream sends it to one session [severity: minor]
- C++: `Player::SendAutoRepeatCancel` (src/game/Entities/Player.cpp:16582) does
  `GetSession()->SendPacket(data)` — the shooter's own session only. It is called from
  `Unit::InterruptSpell` (src/game/Entities/Unit.cpp:4324) for `CURRENT_AUTOREPEAT_SPELL`.
- Rust: `cancel_auto_repeat` (crates/world-core/src/world.rs:59064-59066) builds
  `SMSG_CANCEL_AUTO_REPEAT` and calls `self.broadcast_near(shooter, &cancel)`.
- Difference: every nearby player receives a cancel for someone else's auto-repeat. Harmless to a
  vanilla client, which has no auto-repeat state for another unit, but it is unnecessary traffic on
  a busy map and diverges from the reference's recipient set.
- Reachability: every hunter and wand user, on every auto-shot stop.
- Suggested fix: send to the shooter's session instead of `broadcast_near`.
- CORRECTION (2026-08-01): this finding was first filed claiming upstream deliberately sends NO
  packet, citing `src/game/Server/SpellHandler.cpp:534-539`. Both parts were wrong — that file does
  not exist at baseline 2137d9922, and upstream does send the packet. The divergence is the
  recipient set, not the packet's existence. The original claim came from a triage note that was
  taken at face value instead of being checked against the C++, which is exactly the mistake the
  triager contract's four gates exist to prevent.
- RE-DERIVED 2026-08-01 against cpp_root `../mangos-classic`
  @2137d9922 (the `forgejo` path in this report's front matter is dead):
  `Player::SendAutoRepeatCancel` is `src/game/Entities/Player.cpp:16581-16585` and is
  `WorldPacket data(SMSG_CANCEL_AUTO_REPEAT, 0); GetSession()->SendPacket(data);` — an EMPTY body
  (so the port's old doc comment claiming "cmangos writes the shooter's packed guid" was also
  wrong), sent to one session. Its only caller is `Unit::InterruptSpell`
  (`src/game/Entities/Unit.cpp:4315-4325`), gated on
  `if (spellType == CURRENT_AUTOREPEAT_SPELL) { if (GetTypeId() == TYPEID_PLAYER) ... }`, so a
  creature's auto-repeat interrupt sends nothing at all. Both halves of the divergence confirmed.
- Resolution: **FIXED** — `cancel_auto_repeat` now addresses the shooter's own session instead of
  the observer set, and sends nothing for a non-player shooter. New pure helper
  `auto_repeat_cancel_audience(shooter) -> Option<ObjectGuid>`
  (`crates/world-core/src/world.rs:500`), consumed at
  `crates/world-core/src/world.rs:60752-60760` (`self.broadcast_near(shooter, &cancel)` →
  `self.send(to, SMSG_CANCEL_AUTO_REPEAT {})`). The stale "cmangos writes the shooter's packed
  guid" doc comment was corrected in the same hunk. Regression test:
  `the_auto_repeat_cancel_addresses_only_the_shooters_own_session` (world.rs tests).
  - Fail-first transcript (helper absent — the assertion cannot even be expressed against the
    unfixed code, and world-core has no `MapData` harness, so every test in this crate is a
    pure-helper test):
    ```
    $ cargo nextest run -p world-core the_auto_repeat_cancel
       Compiling world-core v0.0.1
    error[E0425]: cannot find function `auto_repeat_cancel_audience` in this scope
         --> crates/world-core/src/world.rs:65300:13
    error[E0425]: cannot find function `auto_repeat_cancel_audience` in this scope
         --> crates/world-core/src/world.rs:65308:13
    error: could not compile `world-core` (lib test) due to 2 previous errors
    ```
  - Green transcript:
    ```
    $ cargo nextest run -p world-core the_auto_repeat_cancel
        PASS [   0.002s] (1/1) world-core
          world::tests::the_auto_repeat_cancel_addresses_only_the_shooters_own_session
         Summary [   0.003s] 1 test run: 1 passed, 1096 skipped
    ```
- Newly-reachable path check (post-fix): the only behaviour that disappeared is the erroneous
  broadcast, so nothing new becomes live. Worth recording: `sim.melee.auto_repeat` is keyed by
  `ObjectGuid` and creatures can enter it (`update_auto_repeat`, world.rs:60553), so before this
  fix a *creature's* auto-repeat cancel was broadcast to every nearby player's client — telling
  real hunters to drop their own Auto Shot. That arm is now silent, as upstream.

## F10: pet-cancel-aura has no dead-pet feedback and no charm branch [severity: minor]
Filed 2026-08-03 while auditing F7's Resolution. F7 asked only for the handler to exist with ownership +
alive validation, which it now has; these are the two arms of the same C++ handler that were left behind.
- C++: `WorldSession::HandlePetCancelAuraOpcode` (SpellHandler.cpp:491-527). Its ownership test is
  `if (guid != GetPlayer()->GetPetGuid() && !GetPlayer()->HasCharm(guid)) return;` (:514) — a **charmed**
  creature is accepted, not just the active pet. Its alive test is
  `if (!pet->IsAlive()) { pet->SendPetActionFeedback(FEEDBACK_PET_DEAD); return; }` (:520-524) — the client
  is told why nothing happened. It also drops an unknown `spellId` up front (:499-504).
- Rust: `pet_ops::pet_cancel_aura` (`crates/world-core/src/world/pet_ops.rs`) is
  `let Some(pet_guid) = world.sim.controlled.active_pet_of(player) else { return }; if pet_guid != pet ||
  world.sim.map.get(pet).is_none_or(|p| p.health() == 0) { return; }` — the charm case is refused outright,
  and the dead case returns in silence with no `SMSG_PET_ACTION_FEEDBACK`. (`pet_ops::pet_stop_attack` has
  the same shape, so the charm gap is not isolated to this opcode.)
- Difference: a player who has charmed a unit (Mind Control / Enslave Demon) cannot right-click a buff off
  it, and right-clicking an aura off a dead pet gives no client feedback at all where upstream posts the
  "Your pet is dead" message. Charm is modelled in the port (`pets::Aspect::Charmed`), so the first arm is
  wiring, not new infrastructure.
- Suggested fix: widen the ownership test to `active_pet_of(player) == pet || <charmed-by-player>(pet)`, and
  replace the silent dead return with the `FEEDBACK_PET_DEAD` send the port already uses elsewhere for pet
  action feedback. Do NOT apply.
- Resolution: fixed. Pet-cancel-aura now tells a corpse it is dead and reaches a charmed unit, not
  only an owned pet. RED: `pet_cancel_aura_reaches_a_charm_and_tells_a_corpse_it_is_dead`.

# Acknowledged divergences
- `CMSG_CAST_SPELL` target unpack (server.rs:2075-2107): faithful translation of
  `SpellCastTargets::ReadForCaster` for the unit / gameobject / item slots via
  the typed `SpellCastTargets` model — unit guid, gameobject guid
  (both Gameobject and ObjectUnk variants), and item guid (Item + TradeItem
  variants) are decoded. The trade-window flavor has no trade UI source yet but
  decodes identically. Idiom: ByteBuffer >> ReadForCaster → typed crate field
  access (MAPPING.md wire idiom) — behavior-preserving.
- `cancel_aura` attribute gates (world.rs:32505): `SPELL_ATTR_PASSIVE = 0x40`
  and `SPELL_ATTR_NO_AURA_CANCEL = 0x8000_0000` verified byte-for-byte against
  SpellDefines.h:61 and :94. The positive-only cancel rule (32516) is a faithful
  reduction of the C++ `!holder->IsPositive()` block for a self-controlled
  player: for a normal (non-possessed, self-mover) player the C++ also refuses
  to cancel a non-positive aura (SpellHandler.cpp:470-471 `else { return; }`).
  `is_positive` is slot-based (auras.rs:132, `slot < MAX_POSITIVE_AURAS`),
  matching the C++ slot-derived positivity.
- The `SPELL_ATTR_EX_NO_AURA_ICON = 0x1000_0000` gate (SpellHandler.cpp:434) is
  intentionally skipped because the port does not load `attributesEx` and an
  icon-less aura presents nothing to click — documented at world.rs:32503.
  Acceptable given no `attributesEx` model; revisit if attributesEx is loaded.
- The `mover != _player` remote-control ignore at the top of HandleCastSpell /
  HandleCancelCast / HandleCancelChanneling (SpellHandler.cpp:332-337, 411-413,
  546-548) is moot: the port has no player-possession / mover model, so a player
  can never be the mover of another player.
- `CMSG_CANCEL_GROWTH_AURA` (SpellHandler.cpp:529-532) is a no-op in C++
  ("nothing do"); leaving it on the warn arm in Rust is behavior-equivalent
  (no observable difference). Not a finding.
- The already-casting gate (world.rs:14330 `pending_casts.contains_key` →
  SpellInProgress) and the known-spell/item-exemption gate (world.rs:14231)
  faithfully reproduce the handler's `HasActiveSpell` check and the
  CastItemUseSpell no-gate exemption (mirrored in spells.rs:1188-1191).
- Unhandled opcodes warn rather than silently pass (consistent with the
  never-silence-unhandled-opcodes rule).

# Deferred (tracked)
None of the gaps in this slice are enumerated under a "Missing — owners" task in
UPSTREAM_SYNC.md. The KNOWN note covers SMSG_CAST_RESULT hand-serialization,
channeling+pushback (shipped), and remove_aura as the only legal removal path,
but assigns no owner/task to passive-cast rejection, aura-rank selection,
missing-target fill-in, the cancel-aura channel/area branches, self-res,
auto-repeat cancel, or pet-cancel-aura. They are recorded as untracked-gap
findings per rule 4.

# Ledger & tag discrepancies
- The dispatch RUST_HINT pointed at crates/world-core/src/items.rs for
  SpellHandler; in reality the in-scope spell-cancel family lives in
  crates/world-core/src/world.rs (`cancel_aura` 32505, `begin_cast` 14197,
  CancelCast arm 9612) and bin/vanilla-world-server/src/server.rs (dispatch
  2075-2116, 1185). items.rs hosts the HandleUseItem/HandleOpenItem side of the
  same C++ file (out of this slice). Doc-only locator nit.
- The KNOWN note and the spells ledger rows do not record that the cast handler
  omits `IsPassiveSpell` rejection (F1), `SelectAuraRankForLevel` (F2), or
  `HasMissingTargetFromClient` (F3), nor that the cancel-aura
  channel/area/possessed branches and `CMSG_SELF_RES` / `CMSG_PET_CANCEL_AURA` /
  auto-repeat cancel are unimplemented. The relevant ledger row's partial-note
  should reflect F1-F8 so the completeness claim is honest.
- The `cancel_cast` map command's GCD reset (world.rs:9616) is an addition the
  C++ cancel path does not perform; it is tagged `Spell::cancel → ResetGCD` but
  the C++ HandleCancelCast path does not reset the GCD (the ResetGCD claim does
  not match HandleCancelCastOpcode's InterruptNonMeleeSpells). Tag/behavior nit.

# Out of scope
- `CMSG_PET_CAST_SPELL` (HandlePetCastSpellOpcode): not in SpellHandler.cpp at
  this baseline (it lives in the pet handler file), so outside this slice
  despite being named in the dispatch.
- `CMSG_CANCEL_MOUNT_AURA`: not handled in SpellHandler.cpp (MovementHandler
  territory at this baseline); outside this file's slice.
- HandleUseItemOpcode / HandleOpenItemOpcode / HandleGameObjectUseOpcode
  (SpellHandler.cpp:33-324): the item/GO side of the same C++ file, ported in
  crates/world-core/src/items.rs and the GO-use path; not the cast/cancel slice.
- `sScriptDevAIMgr.OnItemUse` / `OnCastSpell` script hooks: content scripting
  (crates/content), not this handler slice.

# Coverage
- C++ symbols in slice: 8 (HandleCastSpellOpcode, HandleCancelCastOpcode,
  HandleCancelAuraOpcode, HandlePetCancelAuraOpcode, HandleCancelGrowthAuraOpcode,
  HandleCancelAutoRepeatSpellOpcode, HandleCancelChanneling, HandleSelfResOpcode).
  Also read HasMissingTargetFromClient (SpellMgr.h:1030) and the
  SPELL_ATTR_NO_AURA_CANCEL / SPELL_ATTR_EX_NO_AURA_ICON / SPELL_ATTR_PASSIVE
  definitions (SpellDefines.h:61,94 / 0x40) for the gate values.
- Mapped via tags / implemented: 2 fully (CAST_SPELL parse + begin_cast gates;
  CANCEL_AURA attr+positivity gates), 1 partially-conflated (CANCEL_CAST +
  CANCEL_CHANNELLING → cancel_cast). CANCEL_GROWTH_AURA is a faithful no-op.
- Missing / divergent: passive-cast rejection (F1), aura-rank select (F2),
  missing-target fill (F3 — FIXED 2026-08-01),
  cancel-aura channel/area/possessed branches (F4),
  SELF_RES (F5), CANCEL_AUTO_REPEAT (F6), PET_CANCEL_AURA (F7), cancel-cast
  spell-id scoping + GCD reset (F8).
- Constants verified against upstream lines: SPELL_ATTR_NO_AURA_CANCEL =
  0x8000_0000 (SpellDefines.h:61, Rust world.rs:32508 ✓), SPELL_ATTR_PASSIVE =
  0x40 (SpellDefines.h, Rust world.rs:32507 ✓), SPELL_ATTR_EX_NO_AURA_ICON =
  0x1000_0000 (SpellDefines.h:94, intentionally unused in Rust). No mismatched
  constants found.
- Delegated (wow_srp/gtker): `SpellCastTargets` decode for CMSG_CAST_SPELL is
  delegated to wow_world_messages (unit/gameobject/item variant accessors);
  call sites at server.rs:2080-2106 use the model as MAPPING prescribes. No
  hand-written wire in the request-parse slice (SMSG_CAST_RESULT hand-serialized
  form is on the response side, swept under spells__Spell_prepare_finish per
  the dispatch). No slice-specific golden test needed for inbound parse.
- Tests run: none at the 2026-06-15 audit (read-only; inbound parse carries no
  hand-serialized wire layout to pin). 2026-08-01, with the F3 fix: 9 new unit
  tests in `crates/world-core/src/world/cast_state.rs`, plus the whole crate —
  `cargo fmt --check -p world-core`,
  `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings`,
  `SQLX_OFFLINE=true cargo nextest run -p world-core` (1082 passed).

## Severity re-grade (2026-07-31, triage)

F3 was filed minor. Counted against `data/dbc/Spell.dbc` during triage: 36 of 22357 spells satisfy
`HasMissingTargetFromClient`, and they include **Arcane Missiles ranks 1-8** — a mage's core
levelling nuke. Re-graded major on that measurement.
