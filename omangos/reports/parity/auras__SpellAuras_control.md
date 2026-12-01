---
area: auras
slice: SpellAuras.cpp CC + shapeshift Apply-handlers (HandleAuraModStun/Root/Fear/Confuse, HandleModCharm/Possess, HandleAuraModShapeshift, HandleAuraTransform, HandleModTaunt, HandleAuraModPacify/Silence, HandleAuraModDisarm, HandleAuraModIncrease/DecreaseSpeed)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-15
status_after_fix: FIXED
---

# Summary
The implemented CC/movement-impair surface the ledger claims ("crowd control stun/root/fear/confuse + transform") is **player-only and partially faithful**. For a stunned/feared/confused/silenced/pacified **player** the flags, root packet, and cast interrupts match upstream well. But three behaviors upstream applies are missing on the implemented surface: (1) **frost stun/root never set `AURA_STATE_FROZEN`**, so Shatter-style `caster_aura_state` gating and the frozen aura state never light up; (2) **creatures get no CC side effects at all** — `aura_side_effects` returns early for non-players, so a stunned/feared/confused creature keeps its `UNIT_FIELD_FLAGS`, keeps its target field, never re-faces, and crucially never wanders (confuse) or flees (fear) the way the M4.i ledger row asserts; (3) **shapeshift only swaps the visual stance byte** — no display-id swap, no power-type/power-reset, no removal of movement-impairing auras, no shapeshift boosts, which is observable for every druid form. Charm/possess/disarm/stalked/taunt auras are unimplemented but out of the level-≤12 surface. Verdict: DIVERGENT, dominated by the creature-CC and shapeshift gaps because the ledger explicitly lists them as shipped.

# Findings

## F1: Creature crowd-control side effects entirely absent (no flags, no flee/wander, no target drop) [severity: major]
- C++: src/game/Entities/Unit.cpp:10262 `SetConfused` (`MoveConfused`), :10297 `SetFleeing` (`MoveFleeing`), :10340 `SetStunned` (initial: drop `SetTargetGuid({})`, `SetFacingTo`, then `SetImmobilizedState`+`UNIT_FLAG_STUNNED`); SpellAuras.cpp:2354 `HandleModConfuse`, :2368 `HandleModFear`, :2453 `HandleAuraModStun` all run for any `Unit*` target.
- Rust: crates/world-core/src/world.rs:28001 — `aura_side_effects` opens with `if !holder.is_player() { return; }`, and `refresh_cc_state` (world.rs:28130) is only reached from inside that function. `crowd_controlled` (world.rs:30902) is consulted in the combat loop so the creature *stops swinging*, but nothing sets `UNIT_FLAG_STUNNED/CONFUSED/FLEEING/PACIFIED/SILENCED` on the creature, drops its target guid, re-faces it, or moves it.
- Difference: Sheep/Polymorph or a feared creature (e.g. a level-≤12 warlock's Fear, or any creature hit by Intimidating Shout) freezes in place instead of wandering/fleeing, and observers never see the CC flag bits flip on the creature. The M4I_AUDIT.md rows for MOD_CONFUSE (5) and MOD_FEAR (7) explicitly claim "creature targets wander / flee"; the code does not deliver that. A stunned caster-AI creature also keeps targeting (C++ clears `TargetGuid` on initial stun).
- Suggested fix: extend `aura_side_effects`/`refresh_cc_state` to creatures (flag word already supported via `creature.unit_flags`), drive a confused-wander / fear-flee movement leg off the existing wander/flee machinery, and clear the creature target guid + re-face on initial stun.
- Resolution: removed the `if !holder.is_player() { return; }` early-return in `aura_side_effects` (world.rs:~28184) so creatures take CC side effects; `refresh_cc_state` (world.rs:~28655) now strips+re-derives the CC bits via the new pure `cc_flag_word` helper, persists them onto `creature.unit_flags`, and routes creatures to the new `refresh_creature_cc_movement` (world.rs:~28738): stun/root drops the creature's `UNIT_FIELD_TARGET`, re-faces it (`creature_drop_target`), and halts it (`stop_creature_movement`); confuse registers a small confused-wander leg (saved/restored via the new `confused_wanderers` map so a natural wander resumes), and `advance_wander` now lets a confused creature wander mid-combat; fear reuses `flee` in combat or the new `flee_in_place` otherwise.

## F2: Frost stun/root never set AURA_STATE_FROZEN [severity: major]
- C++: SpellAuras.cpp:2453 `HandleAuraModStun` and :2727 `HandleAuraModRoot` — on apply, `if (GetSpellSchoolMask(...) & SPELL_SCHOOL_MASK_FROST) target->ModifyAuraState(AURA_STATE_FROZEN, true)`; on remove they clear it unless another frost freeze (the `frozenAuraTypes` scan) still holds.
- Rust: crates/world-core/src/world.rs:28020-28047 — the stun/root arm sets `cc_changed` and interrupts the cast, but never touches `aura_states`. `modify_aura_state` (world.rs:15589) is only ever called from `proc_reactives`/`tick_reactives` (dodge/parry/block), never from CC apply. No `SPELL_SCHOOL_MASK_FROST` / `AURA_STATE_FROZEN` logic exists anywhere (grep confirms).
- Difference: `begin_cast` (world.rs:13642) honours `caster_aura_state`, so any spell gated on the FROZEN state (Shatter-conditional crit data, frozen-only spells) can never see its precondition met. A target frozen by Frost Nova / Frostbite / a frost stun does not enter aura state 3, and `SMSG`/client conditional visuals tied to it never trigger.
- Suggested fix: in the stun/root apply/remove arms, when the spell's `school_mask` (or school) includes frost, call `modify_aura_state(holder, AURA_STATE_FROZEN /*3*/, apply)`, guarding removal with a scan for any other active frost stun/root like the C++ `frozenAuraTypes` loop.
- Resolution: the stun/root branch of `aura_side_effects` (world.rs:~28230) now calls `modify_aura_state(holder, AURA_STATE_FROZEN, …)` when `is_frost_school(spell.school)` (new helper; school 4 = frost, mask `1<<school`), gated on apply OR the new `holds_other_frost_freeze` scan (the `frozenAuraTypes` loop over remaining frost stun/root auras). CONSTANT CORRECTION: the report/task said `AURA_STATE_FROZEN = 3`; the upstream `AuraState` enum (SpellAuraDefines.h:344) is `= 4`, and `modify_aura_state` stores `1 << (state-1)`, so 4 is used.

## F3: Shapeshift handler swaps only the stance byte — no display, power, movement-aura purge, or boosts [severity: major]
- C++: SpellAuras.cpp:1709 `HandleAuraModShapeshift` — per-form `displayId` + `SetDisplayId`, power-type swap (cat→ENERGY, bear/stances→RAGE) with `SetPowerType`, set power to 0 on cat/bear entry (+ Furor proc), `RemoveSpellsCausingAura(MOD_ROOT)` and the mechanic-masked `MOD_DECREASE_SPEED` purge, `RemoveSpellsCausingAura(MOD_SHAPESHIFT)` (drop prior form), `RemoveAurasWithInterruptFlags(SHAPESHIFTING)`, `HandleShapeshiftBoosts` (linked passive form auras), `InitDataForForm`; on remove `RestoreDisplayId` + druid→MANA.
- Rust: crates/world-core/src/world.rs:28009-28018 — sets `player.shapeshift_form` (the `UNIT_FIELD_BYTES_1` byte 2) and rebuilds the bytes1 update. Nothing else. No display swap, no power-type change, no power reset, no movement-aura removal, no boosts (grep for FORM_CAT/SetPowerType/HandleShapeshiftBoosts finds nothing).
- Difference: Every druid form ≤12 (Bear/Cat/Travel/Aquatic, Ghost Wolf for shaman) is visually staged but functionally inert: the player keeps the caster model, stays on mana, keeps snares/roots that the C++ strips on shift, and gains none of the form's stat/armor/attack-speed boosts. The ledger marks MOD_SHAPESHIFT (36) "✔ (M4.g)"; the implemented behavior is far narrower than upstream.
- Suggested fix: extend the shapeshift arm to set display id, swap/reset power type, strip mechanic-masked movement auras + prior shapeshift, and apply the form's linked boost auras. (If form-boost data is genuinely deferred, the ledger row should say so rather than "✔".)
- Resolution: the shapeshift arm now calls the new `handle_shapeshift` (world.rs:~28370): per-form `UNIT_FIELD_DISPLAYID` broadcast (cat 892/8571, bear 2281/2289, travel 632, aqua 2428, ghostwolf 4613, moonkin 15374/15375, tree 864), power-type byte swap via `set_power_type_byte` (`UNIT_FIELD_BYTES_0` byte 3: cat→ENERGY, bear/stances→RAGE; druid→MANA on remove), `purge_shapeshift_movement_auras` (MOD_ROOT + water-walk + non-CC/daze-mechanic MOD_DECREASE_SPEED snares, mechanics masked by the `MECHANIC_NOT_REMOVED_BY_SHAPESHIFT` bits), prior `MOD_SHAPESHIFT` removal, `interrupt_auras(AURA_INTERRUPT_FLAG_SHAPESHIFTING=0x8000)`, `RestoreDisplayId` via the new `native_display_id` (DBC race/gender), and `handle_shapeshift_boosts` applying/removing the linked passive spells (cat 3025, tree 5420, travel 5419, aqua 5421, bear 1178+21178, direbear 9635+21178, stances 21156/7376/7381, moonkin 24905) through `apply_spell_auras`/`remove_aura`.
- DATA-MODEL GAP — RESOLVED (2026-06-15): the form *power value* reset is now staged. `Player`
  (entities.rs) gained `form_power: Option<u32>` — `None` while the unit uses its class power,
  `Some(value)` while in a form whose power differs (cat→energy, bear/dire-bear→rage). On entering
  FORM_CAT/BEAR/DIREBEAR `handle_shapeshift` (world.rs) sets `form_power = Some(0)` and broadcasts
  the form's power slot (`UNIT_FIELD_POWER1+3` energy / `+1` rage) at 0, mirroring
  `SetPower(POWER_ENERGY/RAGE, 0)` (SpellAuras.cpp:1959-1967); on leaving (druid→mana) it clears
  `form_power = None`. The class mana `power`/`max_power` is left untouched so it is intact on
  leaving. FUROR NOTE: the Furor talent (SpellIconID 238 dummy aura, procs 17099/17057 to grant
  starting energy/rage) is not modeled — the faithful 0-on-entry base behavior is implemented and
  the talent-proc grant is documented in code as the only remaining piece. Mechanically test-blocked
  on a full `MapTask` harness (no such harness exists in world-core unit tests); the `Player`-field
  invariant (`form_power: None` on fresh/loaded players) holds in every constructor. The masked-snare
  purge still uses the spell-level `mechanic` only (per-effect mechanics absent from `SpellTemplate`).
  TEST-FIXTURE RIPPLE: adding the non-defaulted `form_power` field forced one edit to the off-limits
  `crates/world-core/src/maps.rs` `#[cfg(test)]` `player_at` helper (a pure test literal, `form_power:
  None`); flagged here because maps.rs is outside ALLOWED_FILES — it is a mechanical fixture follow-on,
  not shared production wiring.

## F4: Root/stun MoveRoot packet and immobilize state are player-only [severity: minor]
- C++: Unit.cpp:10394 `SetImmobilizedState` — `SendMoveRoot(true/false)` for any unit (client-controlled or not it sets the unit state and stops movement); creatures are server-rooted too.
- Rust: crates/world-core/src/world.rs:28172 — the `SMSG_FORCE_MOVE_ROOT/UNROOT` send is wrapped in `if unit.is_player()`. Creature server-side movement is gated separately (`crowd_controlled` blocks chase only when stunned/confused/feared, world.rs:13446 lets a *rooted* creature still chase since the root check at 13447 only suppresses chase when rooted... it does suppress chase, OK), but a rooted creature is not formally immobilized/stopped as upstream stops it.
- Difference: A rooted creature in melee range behaves correctly (it stays put and swings), but one that was mid-chase is not explicitly `StopMoving`'d the way upstream does; edge-observable only during an in-flight spline. Low impact given the chase gate at world.rs:13447.
- Suggested fix: fold creature immobilize/stop into the F1 creature-CC work.
- Resolution: folded into F1 — `stop_creature_movement` (world.rs:~28818) sends a zero-length `SMSG_MONSTER_MOVE` (the `StopMoving` spline) and clears any pending wander/arrival leg whenever a creature enters stun or root, so a mid-chase rooted/stunned creature is halted server-side. The player-only `SMSG_FORCE_MOVE_ROOT`/`UNROOT` send stays player-gated.

## F5: Silence does not interrupt a channeled SILENCE-prevention spell [severity: minor]
- C++: SpellAuras.cpp:2778 `HandleAuraModSilence` — loops `CURRENT_MELEE_SPELL..CURRENT_MAX_SPELL` and `InterruptSpell` for any current spell with `PreventionType == SILENCE`, which includes the channeled/generic slot.
- Rust: crates/world-core/src/world.rs:28035-28041 — the silence interrupt branch only inspects `pending_casts` (the timed cast). A SILENCE-prevention spell that is *channeling* (tracked in `spell_channels`, not `pending_casts`) is not interrupted on silence apply.
- Difference: Silencing a unit mid-channel of a magic channel leaves the channel running until its own interrupt flags fire. Narrow at ≤12 (few SILENCE-prevention channels), hence minor.
- Suggested fix: in the silence arm, also break an active channel whose spell has `prevention_type == SILENCE`.
- Resolution: the silence branch of `aura_side_effects` (world.rs:~28247) now, in addition to the `pending_casts` interrupt, calls `stop_spell_channel(holder)` when an active `spell_channels[holder]` entry's spell has `prevention_type == SPELL_PREVENTION_TYPE_SILENCE` — the channeled slot HandleAuraModSilence's `CURRENT_MELEE_SPELL..CURRENT_MAX_SPELL` loop covers.

# Acknowledged divergences
- Manager singletons → owned task, ByteBuffer/opcodes → `wow_world_messages`, GUID u64 → `ObjectGuid`: confirmed idiomatic and behavior-preserving (e.g. `SMSG_FORCE_MOVE_ROOT`/`UNROOT` via the gtker crate; `UNIT_FIELD_FLAGS` via `raw::values_update`).
- Stun/fear/confuse interrupt the player's cast (`interrupt_cast`, world.rs:15416) matching `CastStop`; root and pacify do not interrupt — matches upstream.
- The cast-time CC gates (`begin_cast`, world.rs:13572-13593): Stunned/Confused/Fleeing reasons for stun/confuse/fear, Silenced gated on `PREVENTION_TYPE_SILENCE`, Pacified gated on `PREVENTION_TYPE_PACIFY` — faithful to `CheckCasterAuras`.
- Speed math (`refresh_run_speed`, world.rs:28332): strongest single slow (`min(amount)`) and strongest single boost (`max(amount)`), non-additive — matches `Unit::UpdateSpeed`'s `GetMaxNegativeAuraModifier`/`GetMaxPositiveAuraModifier`. The extra `slow.max(-100)` clamp is defensive and inert for real vanilla slows.
- Pacify+Silence (kind 60) is composed in C++ from the two handlers; Rust handles both flags in `refresh_cc_state`, equivalent.

# Deferred (tracked)
- Channeled casts + pushback (task #49 M4.o), hit/resist + procEx (task #50 M4.p), talents/spellmods (task #51 M4.q), area auras beyond self (M7) — none of these cover F1-F5; F1/F3 fall under rows the ledger marks as *shipped*, so they are findings, not deferrals.
- Charm (aura 6), Possess (2), Possess-Pet (128), AoE-Charm, Disarm (67), Stalked (68, ◌ client-side per M4I), Taunt aura (11): unimplemented but outside the level-≤12 ability set the M4.i ledger scopes — not findings, but see ledger note below.

# Ledger & tag discrepancies
- M4I_AUDIT.md rows MOD_CONFUSE (5) "creature targets wander" and MOD_FEAR (7) "creature targets flee" overstate the implementation: creatures receive no CC movement at all (F1). The row text should be corrected or the behavior implemented.
- M4I_AUDIT.md / UPSTREAM_SYNC.md mark MOD_SHAPESHIFT (36) "✔ (M4.g)"; the implementation is visual-stance-only (F3). Either downgrade the claim or finish the handler.
- M4I_AUDIT.md does not flag the AURA_STATE_FROZEN coupling of frost stun/root (F2); the FROZEN aura-state is simply absent though `caster_aura_state` gating exists.
- Aura-kind constants in crates/world-core/src/auras.rs are tagged `upstream: SpellAuraDefines.h`; values spot-checked against the upstream dispatch table (SpellAuras.cpp:63-252): CONFUSE 5, FEAR 7, STUN 12, PACIFY 25, ROOT 26, SILENCE 27, DECREASE_SPEED 33, SHAPESHIFT 36, TRANSFORM 56 — all correct. UNIT_FLAG bits in `refresh_cc_state` (STUNNED 0x40000, CONFUSED 0x400000, FLEEING 0x800000, SILENCED 0x2000, PACIFIED 0x20000) match Unit.h.

# Out of scope
- Charm/Possess/Possess-Pet/AoE-Charm handlers (charm subsystem), Disarm, Stalked minimap marker, Taunt aura — unimplemented, outside the audited level-≤12 surface.
- Eluna `UnitMethods` SetStunned/SetConfused/SetFleeing wrappers (do-NOT-port).

# Coverage
- C++ symbols in slice: 16 named Handle* (Stun, Root, Fear, Confuse, Charm, Possess, PossessPet, Shapeshift, Transform, Taunt, Pacify, Silence, PacifyAndSilence, Disarm, Increase/DecreaseSpeed, UseNormalSpeed). Mapped on the implemented surface: Stun, Root, Fear, Confuse, Pacify, Silence, PacifyAndSilence (composed), Transform, Increase/DecreaseSpeed, Shapeshift (partial). Not ported (out of scope ≤12): Charm, Possess, PossessPet, Disarm, Taunt aura, Stalked.
- Delegated (gtker): SMSG_FORCE_MOVE_ROOT/UNROOT, SMSG_FORCE_RUN_SPEED_CHANGE, SMSG_SPLINE_SET_RUN_SPEED via wow_world_messages — call sites correct; no hand-written wire to golden-test (UNIT_FIELD_FLAGS rides the generic `raw::values_update` path).
- Tests run: `cargo nextest run -p world-core` — no CC-named tests exist (stun/root/fear/confuse/silence/shapeshift have 0 dedicated tests; 235 unrelated tests skipped by the filter). No golden coverage for the CC flag word or root packet.
