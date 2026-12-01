---
area: handlers / PetHandler
slice: PetHandler.cpp — CMSG_PET_ACTION, CMSG_PET_SET_ACTION, CMSG_PET_RENAME, CMSG_PET_ABANDON, CMSG_PET_CANCEL_AURA, CMSG_PET_SPELL_AUTOCAST, CMSG_PET_STOP_ATTACK, CMSG_REQUEST_PET_INFO (+ neighbours PetNameQuery/PetCastSpell/PetUnlearn)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F9 resolved and re-verified 2026-08-03; F10/F11 filed open — the pet-cast ladder and the charm-dismiss split)
checked: 2026-08-03
---

# Summary
Only two of the eight-plus pet command opcodes are wired: `CMSG_PET_ACTION`
(`world.rs:19243` `pet_action`) and `CMSG_PET_NAME_QUERY`. The action-bar
command decode (the 24-bit action / 8-bit type split, COMMAND_STAY/FOLLOW/
ATTACK/DISMISS, the three reaction states) is faithful in its byte layout and
its command/react constants match the upstream `Unit.h` enums exactly. Two
behavioral gaps inside the implemented `pet_action`: switching a pet to
**REACT_PASSIVE mid-fight does not stop its attack** (the C++ `REACT_PASSIVE`
case calls `AttackStop`), and the **spell-cast action button trusts the
client's spell id** — it skips every C++ validation gate (`HasSpell`,
`IsSpellReady`, passive guard, the enemy-AoE-target guard) and casts directly.
There is **no alive check** (the C++ replies `FEEDBACK_PET_DEAD` and returns).
The remaining opcodes are entirely unhandled and fall through to the
"unhandled in-world opcode" warn: `CMSG_PET_STOP_ATTACK`, `CMSG_PET_ABANDON`,
`CMSG_PET_RENAME`, `CMSG_REQUEST_PET_INFO`, `CMSG_PET_CANCEL_AURA`,
`CMSG_PET_CAST_SPELL`, `CMSG_PET_UNLEARN`, and `CMSG_PET_SET_ACTION`. Of these
only `CMSG_PET_SET_ACTION` (autocast toggling) is enumerated under the ledger's
"Missing — owners (all M7 pet system)" note; the rest are untracked gaps,
and `CMSG_PET_STOP_ATTACK` / `CMSG_PET_ABANDON` (summon-dismiss branch) are not
gated on the deferred XP/happiness subsystems.

# Findings

## F1: CMSG_PET_STOP_ATTACK is unhandled [severity: major]
- C++: src/game/Entities/PetHandler.cpp:391-415 (`HandlePetStopAttack`):
  resolve pet via guid, verify `GetMasterGuid` == player, require alive, then
  `pet->AttackStop()`. Not gated on any deferred subsystem.
- Rust: MISSING. Tags searched: `upstream:.*PetStopAttack`, `pet_stop_attack`,
  `CMSG_PET_STOP_ATTACK` — no hits in crates/ or bin/. The opcode decodes in
  wow_world_messages and reaches the warn arm (server.rs:2228).
- Difference: the player's "stop attack" control on the pet bar does nothing;
  a pet ordered to attack cannot be called off except by Follow/Stay (which
  also re-tasks it). Observable, not XP/happiness-related.
- Suggested fix: add a `CMSG_PET_STOP_ATTACK` arm dispatching to a map command
  that calls `end_attack(pet)` after the owner/alive checks. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_PET_STOP_ATTACK` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandlePetStopAttack`) calls `map.pet_stop_attack`, routed through `MapCommand::PetStopAttack` to `pet_stop_attack` in `crates/world-core/src/world/pet_ops.rs`, which reproduces `HandlePetStopAttack`'s ladder in order — owner (`controlled.active_pet_of(player) != pet`), alive (`map.get(pet).is_none_or(|p| p.health() == 0)`), then `world.end_attack(pet)` for `pet->AttackStop()`. Opcode verified BY NUMBER: `CMSG_PET_STOP_ATTACK = 0x2EA` (`Opcodes.h:784`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:618`. No named test is cited by the row and none exists; the evidence is the dispatch arm plus the decode-table number.

## F2: CMSG_PET_ABANDON is unhandled [severity: major]
- C++: src/game/Entities/PetHandler.cpp:623-654 (`HandlePetAbandon`): for a
  hunter pet `Unsummon(PET_SAVE_AS_DELETED)`, for a non-hunter pet
  `SetDeathState(CORPSE)` (simple dismiss), for a charm `BreakCharmOutgoing`.
  The non-hunter/summon dismiss branch needs no persistence and no XP/happiness.
- Rust: MISSING. Tags searched: `upstream:.*PetAbandon`, `pet_abandon`,
  `CMSG_PET_ABANDON` — no hits. Opcode reaches the warn arm.
- Difference: the "Abandon Pet" control is inert. For warlock summons the
  observable dismiss already exists via `dismiss_pet` (COMMAND_DISMISS path),
  so the gap is reachable but partly shadowed; the hunter permanent-abandon
  half is genuinely M7-gated (character_pet deletion).
- Suggested fix: handle the opcode; route the summon/charm branch to the
  existing `dismiss_pet` / charm-break, and defer the hunter `PET_SAVE_AS_DELETED`
  persistence to M7. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_PET_ABANDON` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandlePetAbandon`) calls `map.pet_abandon`, routed through `MapCommand::PetAbandon` to `pet_abandon` in `crates/world-core/src/world/pet_ops.rs`, which checks ownership, resolves the pet number off `pets::Aspect`, submits `pets::delete_pet` through `crate::persist::submit` for the `PET_SAVE_AS_DELETED` half, then `dismiss_pet`. Opcode verified BY NUMBER: `CMSG_PET_ABANDON = 0x176` (`Opcodes.h:412`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:476`. The row cites no test and none exists. The charm arm of this handler is NOT faithful and is filed separately as F11 (upstream's `BreakCharmOutgoing` branch).

## F3: REACT_PASSIVE does not stop an in-progress attack [severity: major]
- C++: src/game/Entities/PetHandler.cpp:277-287 (`HandlePetAction`, ACT_REACTION):
  the `REACT_PASSIVE` case has no `break`; it runs `petUnit->AttackStop(true,
  true)` + `charmInfo->SetSpellOpener()` and then falls through into the shared
  `AI()->SetReactState(...)`. So flipping a fighting pet to Passive immediately
  drops it out of combat.
- Rust: crates/world-core/src/world.rs:19281-19285 (`pet_action`, ACT_REACTION):
  only `state.react = action.min(2)`. The pet tick's passive logic
  (world.rs:19344 `state.react >= 1`) only suppresses *new* engagement; an
  already-running combat (`self.combat[pet]`) is never torn down on the
  Passive transition.
- Difference: ordering a pet to Passive while it is attacking leaves it
  attacking — the player cannot disengage the pet via the reaction buttons.
  Concrete: Imp on Aggressive engages a mob, owner clicks Passive → C++ Imp
  stops; Rust Imp keeps firing Firebolt.
- Suggested fix: in the ACT_REACTION arm, when the new react is 0 (passive),
  call `self.end_attack(pet)` before setting the field. Do NOT apply.
- Resolution: the ACT_REACTION arm really did only write `state.react`, so a fighting pet flipped to Passive kept swinging. It now stops first — `pet_action` in `crates/world-core/src/world/pet_ops.rs` runs `if action == 0 { world.end_attack(pet); }` ahead of the `state.react` write, mirroring `HandlePetAction`'s no-`break` `REACT_PASSIVE` case (`PetHandler.cpp:277-287`) which calls `petUnit->AttackStop(true, true)` and then falls through into the shared `SetReactState`. React ids verified BY NUMBER against `UnitAI.h` `REACT_PASSIVE/DEFENSIVE/AGGRESSIVE = 0/1/2` — the Rust matches `action == 0` and stores `action.min(2)`. `charmInfo->SetSpellOpener()` has no counterpart (no spell-opener model in the port). The row cites no test and none exists.

## F4: Pet spell-cast action button trusts the client spell id [severity: major]
- C++: src/game/Entities/PetHandler.cpp:290-385 (ACT_DISABLED/PASSIVE/ENABLED):
  validates the spell exists (`sSpellTemplate.LookupEntry`), rejects passive
  spells and spells the pet does not know (`IsPassiveSpell || !HasSpell`),
  requires `IsSpellReady`, and refuses enemy-AoE implicit targets
  (TARGET_ENUM_UNITS_ENEMY_AOE_AT_{SRC,DEST,DYNOBJ}_LOC) before building the
  Spell. Also runs CheckPetCast / range+LoS approach.
- Rust: crates/world-core/src/world.rs:19287-19296: the `_ if action != 0`
  arm picks the target (or the pet's current victim) and calls
  `execute_cast(pet, action, victim, ...)` directly. `execute_cast`
  (world.rs:15726) does not verify the caster knows the spell, is not passive,
  or is off cooldown — `action` is the raw client-supplied 24-bit spell id.
- Difference: a crafted `CMSG_PET_ACTION` with `kind != {command,reaction}`
  and any `action` spell id makes the pet cast an arbitrary spell it never
  learned, ignoring cooldown and the AoE-target guard. Trust-the-client
  surface; also a fidelity gap (cooldown/known-spell gating absent).
- Suggested fix: before `execute_cast`, gate on the pet actually having the
  spell (its `pulse_spell` / known-spell set), on non-passive, on cooldown
  readiness, and skip enemy-AoE implicit targets, mirroring the C++ guards.
  Do NOT apply.
- Resolution (2026-08-01): the cast arm of `pet_action`
  (`crates/world-core/src/world/pet_ops.rs:147`) now runs the whole upstream ladder
  before `execute_cast`, in `PetHandler.cpp:298-320`'s order — `HasSpell` (the
  pre-existing `Controlled::knows`), `sSpellTemplate.LookupEntry` (`spell_store.get`
  → refuse on `None`), `IsPassiveSpell` (`spells::is_passive`, attribute `0x40`,
  verified against `SpellDefines.h:36`), the `EffectImplicitTargetA` enemy-AoE loop
  (new `has_enemy_aoe_target`, `pet_ops.rs:18`, ids **15 / 16 / 28** read off
  `SpellTargetDefines.h:39-52` by number), and `IsSpellReady` (new `pet_spell_ready`,
  `pet_ops.rs:32` — per-spell cooldown, then category cooldown when `category != 0`,
  then the `SPELL_PREVENTION_TYPE_SILENCE` school lockout, mirroring
  `Object.cpp:2752-2793`). The spell template is borrowed, not cloned.
- What this made live (the cooldown half was already being *written*): `execute_cast`
  has always called `start_cast_cooldowns` for the pet, so the pet's cooldown map was
  populated but never consulted on the manual-cast path. It is now.
- Reachability (measured on the live DB): the union of `petcreateinfo_spell` (with
  `effect1 = 36` LEARN rows resolved to their trigger, exactly as
  `resolve_pet_spells` does) and `pet_spell` is **91 distinct spells a live pet may
  know — 20 of them passive and 49 carrying a cooldown**; none carries an enemy-AoE
  implicit target. The AoE arm is not dormant, though: a possessed creature's bar is
  built from `creature_spell_list` (`possess_bar_spells`) and drives the same
  `CMSG_PET_ACTION` path — of the **701** distinct spells in that table, **25 carry an
  enemy-AoE `EffectImplicitTargetA`**, 95 carry a cooldown and 4 are passive.
- Fail-first transcript (`has_enemy_aoe_target` stubbed to today's ungated `false`,
  `cargo nextest run -p world-core -E 'test(pet_ops)'`):

  ```
  PASS [0.002s] (1/2) world::pet_ops::tests::an_ordinary_pet_spell_still_fires
  FAIL [0.002s] (2/2) world::pet_ops::tests::an_enemy_area_target_is_refused_on_the_pet_bar
  thread '…an_enemy_area_target_is_refused_on_the_pet_bar' panicked at
    crates/world-core/src/world/pet_ops.rs:471:13
  Summary [0.004s] 2 tests run: 1 passed, 1 failed, 1182 skipped
  ```

  After the fix:

  ```
  PASS [0.002s] (1/2) world::pet_ops::tests::an_ordinary_pet_spell_still_fires
  PASS [0.002s] (2/2) world::pet_ops::tests::an_enemy_area_target_is_refused_on_the_pet_bar
  Summary [0.004s] 2 tests run: 2 passed, 1182 skipped
  ```
## F5: No dead-pet guard in HandlePetAction [severity: minor]
- C++: src/game/Entities/PetHandler.cpp:90-94: `if (!petUnit->IsAlive()) {
  SendPetActionFeedback(FEEDBACK_PET_DEAD); return; }` ahead of all command
  decoding.
- Rust: crates/world-core/src/world.rs:19243-19298 (`pet_action`): no liveness
  check; the pet tick skips dead pets for *pulses* (world.rs:19335 health==0)
  but `pet_action` itself will run `begin_attack` / `execute_cast` on a pet
  whose creature health is 0 if the registration still exists.
- Difference: commands sent to a corpse-state pet are processed instead of
  bounced with `FEEDBACK_PET_DEAD`; mostly cosmetic (the dead-pet shedding
  usually removes the registration), but the feedback packet is never sent.
- Suggested fix: early-return (optionally with the dead feedback opcode) when
  the pet creature's health is 0. Do NOT apply.
- Resolution: the liveness check really was absent. `pet_action` in `crates/world-core/src/world/pet_ops.rs` now bounces a corpse-state pet before the `data >> 24` / `data & 0x00FF_FFFF` split — `if world.sim.map.get(pet).is_none_or(|p| p.health() == 0)` sends `SMSG_PET_ACTION_FEEDBACK { feedback: PetFeedback::PetDead }` and returns — placed after the owner check and before the command decode, exactly where `HandlePetAction` (`PetHandler.cpp:84-94`) puts it relative to the `GetMasterGuid` compare. Constants checked BY NUMBER: `FEEDBACK_PET_DEAD = 1` (`Pet.h:108`) vs `PetFeedback::PetDead => 0x1` in `wow_world_base-0.3.0/src/inner/shared/pet_feedback_vanilla_tbc_wrath.rs`, and `SMSG_PET_ACTION_FEEDBACK = 0x2C6` (`Opcodes.h:748`) vs the typed message's `const OPCODE: u32 = 0x02c6`. The row cites no test and none exists.

## F6: CMSG_PET_RENAME is unhandled [severity: minor]
- C++: src/game/Entities/PetHandler.cpp:578-621 (`HandlePetRename`): hunter pet
  only, requires `UNIT_FLAG_PET_RENAME`, validates the name
  (`ObjectMgr::CheckPetName` + reserved-name list), sets the name, clears the
  rename flag, persists to `character_pet`, bumps `UNIT_FIELD_PET_NAME_TIMESTAMP`.
- Rust: MISSING. Tags searched: `pet_rename`, `CMSG_PET_RENAME` — no hits.
  Decodes (`cmsg_pet_rename` exists in the typed crate) and reaches the warn arm.
- Difference: hunter pet renaming is inert. Mostly M7-gated (hunter-pet
  persistence + the `UNIT_FLAG_PET_RENAME` lifecycle), so largely a tracked
  consequence of "minimal pets" — but the opcode is not named in the ledger's
  Missing list, so it is recorded here.
- Suggested fix: defer with the hunter-pet persistence work (M7); add to the
  ledger's Missing list. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_PET_RENAME` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandlePetRename`) calls `map.pet_rename`, routed through `MapCommand::PetRename` to `pet_rename` in `crates/world-core/src/world/pet_ops.rs`, which gates on own-live-hunter-pet (`has_live_hunter_pet`), the once-only `HunterPet::renamed` bit (upstream's `UNIT_FLAG_PET_RENAME` lifecycle), and the `min_pet_name`/`pets::MAX_PET_NAME` length bounds, then writes both the `Controlled` aspect and the `Creature::name` and persists via `snapshot_pet` + `spawn_pet_save`. Opcode verified BY NUMBER: `CMSG_PET_RENAME = 0x177` (`Opcodes.h:413`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:477`. The full `ObjectMgr::CheckPetName` profanity/charset ruleset is still absent and is stated as such in the doc comment; the row cites no test and none exists.

## F7: CMSG_REQUEST_PET_INFO is unhandled [severity: minor]
- C++: this opcode triggers `Player::PetSpellInitialize` / pet-bar resend (the
  reference's `CMSG_REQUEST_PET_INFO` handler re-pushes `SMSG_PET_SPELLS`); the
  client sends it to refresh the pet bar after UI reload / control changes.
- Rust: MISSING. The Rust port already has `send_pet_bar` (world.rs:18849) and
  could answer this directly. Reaches the warn arm.
- Difference: a client that requests a pet-info refresh (e.g. after reload UI)
  gets no `SMSG_PET_SPELLS` resend; the bar may be stale until the next event
  that re-pushes it.
- Suggested fix: dispatch `CMSG_REQUEST_PET_INFO` to `send_pet_bar(owner)`.
  Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — the fieldless `ClientOpcodeMessage::CMSG_REQUEST_PET_INFO` arm in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandleRequestPetInfoOpcode`) calls `map.request_pet_info`, routed through `MapCommand::RequestPetInfo` to `MapState::request_pet_info` in `crates/world-core/src/world.rs`, which is `if self.sim.controlled.has_active_pet(player) { self.send_pet_bar(player); }`. That covers BOTH upstream arms of `HandleRequestPetInfoOpcode` (`MiscHandler.cpp:1130-1136`, `GetPet() → PetSpellInitialize` else `GetCharm() → CharmSpellInitialize`), because a player-charmed creature is registered with `Registry::insert_active_pet` (`crates/world-core/src/pets.rs`) and so occupies the same `active_pet` slot `has_active_pet` reads. Opcode verified BY NUMBER: `CMSG_REQUEST_PET_INFO = 0x279` (`Opcodes.h:671`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:572`. The row cites no test and none exists.

## F8: CMSG_PET_CANCEL_AURA is unhandled [severity: minor]
- C++: removes a (player-cancellable) aura from the pet — the pet equivalent of
  `CMSG_CANCEL_AURA`. Present in the typed crate as a vanilla client opcode.
- Rust: MISSING. Tags searched: `pet_cancel_aura`, `CMSG_PET_CANCEL_AURA` — no
  hits; reaches the warn arm.
- Difference: a player cannot right-click-cancel a buff on the pet frame. Low
  impact for the current minimal-pet content (warlock/imp), but unhandled.
- Suggested fix: route to the existing aura-removal path
  (`self.auras` / `remove_aura`) scoped to the owned pet guid after the
  owner/known-aura checks. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_PET_CANCEL_AURA` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandlePetCancelAuraOpcode`) calls `map.pet_cancel_aura`, routed through `MapCommand::PetCancelAura` to `pet_cancel_aura` in `crates/world-core/src/world/pet_ops.rs`, which gates on `controlled.active_pet_of(player) == Some(pet)` and `health() != 0` before `aura_state::remove_aura(world, pet, spell)` — upstream's own ladder in `SpellHandler.cpp:491-529` is the same guid/ownership/alive sequence ending in `pet->RemoveAurasDueToSpell(spellId)`. Opcode verified BY NUMBER: `CMSG_PET_CANCEL_AURA = 0x26B` (`Opcodes.h:657`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:565`. Upstream's `sSpellTemplate.LookupEntry` reject and its `SendPetActionFeedback(FEEDBACK_PET_DEAD)` on the dead branch are not reproduced (the port drops silently, and `remove_aura` on an unheld spell is a no-op) — feedback-packet-only, no behavioral divergence. The row cites no test and none exists.

## F9: CMSG_PET_CAST_SPELL is unhandled [severity: minor]
- C++: src/game/Entities/PetHandler.cpp:752-805 (`HandlePetCastSpellOpcode`):
  the explicit pet-cast path (distinct from the action-bar cast) — validates
  spell exists / ready / known / non-passive, reads full SpellCastTargets,
  fires with TRIGGERED_PET_CAST, learning + AI reaction + pet-talk.
- Rust: MISSING. The action-bar cast (F4) is the only pet-cast route. Reaches
  the warn arm.
- Difference: spells the client casts via the dedicated pet-cast opcode (rather
  than an action-bar click) do not fire. With current content overlap is small,
  but it is a real handler gap.
- Suggested fix: handle it through the same (to-be-gated) pet-cast helper as F4,
  reading the typed targets. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_PET_CAST_SPELL` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandlePetCastSpellOpcode`) reads the unit target off `cast.targets.target_flags.get_unit()` and calls `map.pet_cast_spell`, routed through `MapCommand::PetCastSpell` to `pet_cast_spell` in `crates/world-core/src/world/pet_ops.rs`, which gates on ownership, `health() != 0` and `Controlled::knows(spell)`, then `cast_state::execute_cast` + `pet_check_learning` (upstream's `Pet::CheckLearning`). Opcode verified BY NUMBER: `CMSG_PET_CAST_SPELL = 0x1F0` (`Opcodes.h:534`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:522`. The row cites no test and none exists. The handler gap this finding named is closed; the residue the row's own note flags — `pet_cast_spell` skipping the `LookupEntry` / `IsSpellReady` / `IsPassiveSpell` ladder that `HandlePetCastSpellOpcode:774-787` runs and that F4 landed on the action-bar path — is a distinct divergence, filed as F10.

## F10: `pet_cast_spell` skips the LookupEntry / IsSpellReady / IsPassiveSpell ladder that the action-bar path runs [severity: major]
- C++: src/game/Entities/PetHandler.cpp:752-805 (`HandlePetCastSpellOpcode`) validates in this order: ownership (`guid != GetPetGuid() && !HasCharm(guid)`), `sSpellTemplate.LookupEntry(spellid)` else return, `petUnit->IsSpellReady(*spellInfo)` else return (`WorldObject::IsSpellReady`, `Object.cpp:2775-2792` — per-spell cooldown, category cooldown when `Category != 0`, silence school lockout), then `!petUnit->HasSpell(spellid) || IsPassiveSpell(spellInfo)` else return. Only then is the `Spell` built with `TRIGGERED_PET_CAST`.
- Rust: `pet_cast_spell` (`crates/world-core/src/world/pet_ops.rs`) checks ownership, `health() == 0`, and `Controlled::knows(spell)` — the `HasSpell` arm only — and then calls `cast_state::execute_cast` directly. The three other gates are absent even though both helpers already exist **in the same module** and are already used by the sibling `pet_action` cast arm: `pet_spell_ready` (`pet_ops.rs`) and `spells::is_passive`, plus the `world.sim.spell_store.get(action)` `LookupEntry` reject.
- Difference: cooldowns are bypassed on this opcode. `execute_cast` writes the pet's cooldowns via `start_cast_cooldowns` but nothing on this path reads them, so a client sending `CMSG_PET_CAST_SPELL` in a loop fires a known pet spell (Growl, Firebolt, Claw…) at its cast rate rather than its cooldown, and a known-but-passive spell can be cast outright. This is the exact defect F4 fixed for `CMSG_PET_ACTION`, still open on the dedicated pet-cast opcode. The `knows()` gate does hold, so it is a cooldown/passive bypass rather than arbitrary-spell injection.
- Suggested fix: hoist F4's ladder — `spell_store.get(spell)` → `!spells::is_passive` → `pet_spell_ready(world, pet, spell, now)` — into `pet_cast_spell` ahead of `execute_cast`, in `HandlePetCastSpellOpcode`'s order (ready before known/passive). Upstream has no alive gate on this handler; the port's extra `health() == 0` reject is conservative and can stay.
- Resolution: fixed. `pet_cast_spell` now runs upstream's ladder in order — ownership, `LookupEntry`,
  `IsSpellReady`, `HasSpell && !IsPassiveSpell` (`PetHandler.cpp:752-805`). The port had only
  `HasSpell`, so `CMSG_PET_CAST_SPELL` bypassed pet cooldowns entirely.
- Both new rungs bite on real data: of the 8 distinct `petcreateinfo_spell` spells, **3 carry a
  category cooldown** (3716 Torment cat 36 / 5000 ms, 7814 Lash of Pain cat 73 / 12000 ms,
  19505 Devour Magic cat 12 / 8000 ms) and **1 is `SPELL_ATTR_PASSIVE`** (25163, `attributes & 64`).
- RED: *"a pet spell on cooldown does not fire off CMSG_PET_CAST_SPELL"*, `left: 4960, right: 5000` —
  and the baseline arm (a ready spell lands) passed in the same run, so the ladder is discriminating
  rather than a blanket reject.
- `has_enemy_aoe_target` was deliberately NOT added: that gate is `HandlePetAction`-only, and putting
  it here would have been an invented divergence.
- Dead code woken: `pet_spell_ready` was reachable only from the action-bar arm and now serves the
  dedicated opcode — including bots, since `bot_pet_cast_spell` routes through it.

## F11: PET_ABANDON / COMMAND_DISMISS despawn a charmed creature instead of breaking the charm [severity: major]
- C++: `WorldSession::HandlePetAbandon` (PetHandler.cpp:623-654) splits three ways — a HUNTER_PET is `Unsummon(PET_SAVE_AS_DELETED)`, a non-hunter pet is `SetDeathState(CORPSE)`, and anything that is not a `Pet` at all is `_player->BreakCharmOutgoing(petUnit)`. `HandlePetAction`'s COMMAND_DISMISS (PetHandler.cpp:249-266) makes the same split: `ForcedDespawn` only for a temporary summon, else `BreakCharmOutgoing`.
- Rust: `pet_abandon` (`crates/world-core/src/world/pet_ops.rs`) maps `pets::Aspect::Charmed(_)` to pet number `0` (so no row delete — correct) and then falls into `MapState::dismiss_pet` (`crates/world-core/src/world.rs`) unconditionally. `dismiss_pet` has no aspect branch: it `controlled.remove(pet_guid)`, clears threat/auras, and `self.sim.map.remove(pet_guid)`, destroying the entity for every observer. The faithful counterpart already exists and is never called from here — `MapState::uncharm` (`world.rs`) restores `original_faction`, clears `UNIT_FLAG_PLAYER_CONTROLLED`, hands back client control and zeroes `UNIT_FIELD_CHARM`/`UNIT_FIELD_CHARMEDBY`.
- Difference: a plain (non-possess) player charm of a creature takes the owner's pet slot — `take_charm_of`'s `acts_as_pet = owned_by_player && !possess && !has_active_pet(master)` calls `Registry::insert_active_pet` (`crates/world-core/src/pets.rs`) — so the charmed *world* mob carries a pet bar. Clicking Dismiss on it, or sending `CMSG_PET_ABANDON`, deletes that mob from the map for good (until respawn) instead of freeing it hostile, and because `dismiss_pet` only zeroes `UNIT_FIELD_SUMMON` the charmer is left with `UNIT_FIELD_CHARM` pointing at a destroyed guid. Reachable: `AURA_MOD_CHARM` (`crates/world-core/src/auras.rs`, id 6, matching `SPELL_AURA_MOD_CHARM`) is implemented and routes through `take_charm_of`.
- Suggested fix: branch in `dismiss_pet` (or ahead of it in `pet_abandon`) on `pets::Aspect::Charmed` and delegate to the existing `uncharm`, keeping the map-remove path for pets and temporary summons only — this is upstream's `Pet* pet = …; if (pet) … else BreakCharmOutgoing(petUnit);` split.
- Resolution: fixed — **and this finding's suggested fix was incomplete in a way that would have left
  a live bug behind.** It said to delegate to the existing `uncharm`. Upstream's
  `Player::BreakCharmOutgoing` (`Unit.cpp:11807`) FIRST strips the charm auras the master placed and
  only uncharms if something survives that; calling `uncharm` alone would leave the Mind Control aura
  ticking on a no-longer-charmed mob. `HandlePetAction`'s `COMMAND_DISMISS` also has a third arm the
  finding never mentions — `if (creature && creature->IsTemporarySummon()) ForcedDespawn();`.
- New `MapState::break_charm_outgoing`, and `dismiss_pet` branches on `Aspect::Charmed` **before** the
  map-remove — which fixes all 13 call sites (logout, pet replacement, stable), not just the two
  opcodes. Upstream's `GetPet()` can never return a charm, so `Pet::Unsummon`/`ForcedDespawn` never
  sees one anywhere; the port had no such guarantee.
- RED: *"PET_ABANDON destroyed the charmed creature"*, with the companion
  `dismissing_an_owned_pet_still_removes_it` passing in the same run.
- Deliberately NOT done: upstream plays the dismiss sound and does nothing for a HUNTER_PET
  (`if (pet->getPetType() != HUNTER_PET) pet->ForcedDespawn();`); the port despawns it. Outside this
  finding's charmed-vs-owned split, and the hunter-pet persistence half is M7-gated.

# Acknowledged divergences
- The action/type decode in `pet_action` (world.rs:19252 `data >> 24`,
  `data & 0x00FF_FFFF`) is byte-exact against `UNIT_ACTION_BUTTON_ACTION` /
  `UNIT_ACTION_BUTTON_TYPE` (Unit.h:826-827). Verified the constants against
  upstream: `ACT_COMMAND=0x07`, `ACT_REACTION=0x06`, `ACT_DISABLED=0x81`,
  `ACT_ENABLED=0xC1` (Unit.h:810-814) all match the literals at world.rs:19244-
  19245 and 18855-18858. `COMMAND_STAY/FOLLOW/ATTACK/DISMISS = 0/1/2/3`
  (Unit.h:820-823) and `REACT_PASSIVE/DEFENSIVE/AGGRESSIVE = 0/1/2`
  (UnitAI.h:83-85) match the Rust match arms (0/1/2/3 commands; `action.min(2)`
  react). The `send_pet_bar` layout (3 command + 4 spell + 3 reaction buttons,
  `COMMAND_ATTACK − i` ordering, `InitPetActionBar`) is faithful.
- Manager-singleton → map-owned idiom: the C++ `CharmInfo`/`Pet`/`GetMasterGuid`
  ownership graph collapses to the owner-keyed `pets: HashMap<owner, PlayerPet>`
  (world.rs:10442) + `pet_owner` reverse map. The owner check `state.guid != pet`
  (world.rs:19249) substitutes for `GetMasterGuid` and is behavior-preserving
  for an owned (non-charmed) pet — the only pet kind this minimal port creates.
- COMMAND_DISMISS → `dismiss_pet` (world.rs:18913) faithfully removes the
  creature, clears threat/auras, destroys it for observers, zeroes the owner
  SUMMON fields, and sends the empty `SMSG_PET_SPELLS` to clear the bar — the
  observable of `Pet::Unsummon` for a session summon. (The hunter
  `PET_SAVE_AS_DELETED` persistence half is M7, correctly out of this port.)
- Unhandled pet opcodes warn (server.rs:2228) rather than silently pass —
  consistent with the never-silence-unhandled-opcodes rule.

# Deferred (tracked)
- `CMSG_PET_SET_ACTION` (action-bar layout + autocast toggle): explicitly named
  under UPSTREAM_SYNC.md:1591-1594 "Missing — owners (all M7 pet system) …
  autocast toggling (`CMSG_PET_SET_ACTION`)". Not a finding. (As a consequence,
  there is no autocast field on `PlayerPet`; the pulse spell is hard-`ACT_ENABLED`
  in `send_pet_bar` and cannot be toggled off — that is the same deferral.)
- `CMSG_PET_UNLEARN` (PetHandler.cpp:656-711): hunter talent reset, costs money,
  rewrites the action bar, relearns passives. Gated on hunter-pet talents /
  `pet_levelstats` / persistence — all under the same M7 note. Recorded here so
  the ledger can name the opcode explicitly.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:1593-1595 says aggressive-react proximity scans are
  Missing ("defensive covers the starter path"), but the code DOES implement
  them: world.rs:19357-19364 charges the nearest attackable creature within
  `AGGRO_RADIUS` when `state.react == 2`. The implementation is ahead of the
  note in the conservative direction; the note should be corrected (not a code
  finding).
- The "Minimal pets" note lists only `CMSG_PET_ACTION` and `CMSG_PET_NAME_QUERY`
  as implemented and only `CMSG_PET_SET_ACTION` as missing. It does not mention
  `CMSG_PET_STOP_ATTACK`, `CMSG_PET_ABANDON`, `CMSG_PET_RENAME`,
  `CMSG_REQUEST_PET_INFO`, `CMSG_PET_CANCEL_AURA`, `CMSG_PET_CAST_SPELL`, or
  `CMSG_PET_UNLEARN`. F1, F2, F6–F9 should be reflected in the Missing list so
  the ledger's completeness claim is honest (F1/F2 as near-term, the rest as
  M7-gated).
- The `pet_action` cast arm (world.rs:19287) carries no provenance tag pointing
  at the PetHandler.cpp ACT_ENABLED block it ports; the dispatcher tag
  (server.rs:2122 `upstream: WorldSession::HandlePetAction`) covers only the
  routing. The cast/validation divergence (F4) is therefore untagged.

# Out of scope
- The Pet ENTITY (stat scaling, `pet_levelstats`, happiness/loyalty/XP) —
  swept under entities__Pet.md (F2/F3) per the dispatch.
- PetAI (the tick's heel/defend/pulse machinery) — swept under
  ai__TotemAI_PetAI.md; only re-read here to confirm the F3 passive-stop and
  F5 dead-pet behavior, not re-reported.
- `CheckPathToTarget` / `SendNoPathToOwner` (PetHandler.cpp:32-60): pathfinder
  approach helpers — part of the AI approach, not the command decode.

# Coverage
- C++ symbols in slice: 9 handlers — HandlePetAction, HandlePetStopAttack,
  HandlePetNameQueryOpcode, HandlePetSetAction, HandlePetRename, HandlePetAbandon,
  HandlePetSpellAutocastOpcode, HandlePetCastSpellOpcode, HandlePetUnlearnOpcode
  (+ SendPetNameQuery/SendPetNameInvalid senders). Read fully.
- Mapped via tags / implemented: 2 (HandlePetAction → world.rs:19243 [partial:
  F3/F4/F5]; HandlePetNameQueryOpcode → world.rs:19303).
- Missing / divergent: HandlePetStopAttack (F1), HandlePetAbandon (F2),
  HandlePetRename (F6), CMSG_REQUEST_PET_INFO (F7), CMSG_PET_CANCEL_AURA (F8),
  HandlePetCastSpellOpcode (F9), HandlePetUnlearn (deferred), HandlePetSetAction
  (deferred). Plus the two in-handler divergences F3/F4 and the F5 alive guard.
- Constants verified against upstream lines: ACT_* (Unit.h:810-814),
  UNIT_ACTION_BUTTON_ACTION/TYPE masks (Unit.h:826-827), CommandStates 0–3
  (Unit.h:820-823), ReactStates 0–2 (UnitAI.h:83-85), MAX_UNIT_ACTION_BAR_INDEX
  = ACTION_BAR_INDEX_END(10)−START(0) (Unit.h:864-872) — all match.
- Delegated (wow_srp/gtker): CMSG_PET_ACTION, CMSG_PET_NAME_QUERY, and all the
  unhandled pet opcodes (SET_ACTION, RENAME, ABANDON, SPELL_AUTOCAST,
  STOP_ATTACK, REQUEST_PET_INFO, CANCEL_AURA, CAST_SPELL, UNLEARN) exist in
  wow_world_messages 0.3.0 vanilla and decode; the unhandled ones reach the
  warn arm. SMSG_PET_SPELLS / SMSG_PET_NAME_QUERY_RESPONSE are typed-crate sends.
- Tests run: none (read-only audit; no hand-serialized wire in this slice —
  no slice-specific golden test required).
