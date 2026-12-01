---
area: spells (cast pipeline / CheckCast gating)
slice: Spell::CheckCast, CheckRange, CheckPower, CheckCasterAuras, prepare/cast/finish, Delayed/DelayedChannel
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The implemented cast-gating surface in `World::begin_cast` (crates/world-core/src/world.rs:12509)
is a faithful, well-tagged port of the gates the level-<=12 ability set exercises: cooldown,
category cooldown, GCD, dead, known-spell, reagents, power cost (CheckPower), stun/confuse/fear,
non-combat-in-combat, spell focus, caster aura-state, combo points, max range, line-of-sight, and
the spell-script CheckCast hook. Cast-bar pushback (`spell_pushback`, world.rs:14310) and
channel pushback faithfully reproduce `Spell::Delayed`/`DelayedChannel` including the exact
`GetNextDelayAtDamageMsTime` step formula and the resist-chance roll, and the interrupt-flag
constants check out byte-for-byte against SpellDefines.h. Three real gates from the C++ oracle are
absent from the implemented surface: SILENCE (`SPELL_PREVENTION_TYPE_SILENCE`), the NOT_STANDING
gate (must be standing unless ALLOW_WHILE_SITTING), and the CheckRange minimum-range (TOO_CLOSE)
check. The PACIFY gate is keyed on `is_offensive` rather than the spell's PreventionType, a
behavioral mismatch. None of these is listed in the ledger's "Missing - owners" for spells, so
they are untracked-gap findings against the partial-port surface (severity scaled to how much
<=12 content actually hits them).

# Findings

## F1: SILENCE never gates a cast [severity: minor]
- C++: src/game/Spells/Spell.cpp:6062 (`Spell::CheckCasterAuras`) - `UNIT_FLAG_SILENCED` with
  `PreventionType == SPELL_PREVENTION_TYPE_SILENCE` returns `SPELL_FAILED_SILENCED`.
- Rust: MISSING. No silence handling anywhere in the crate (searched `rg -n
  "SILENC|silenc|prevention_type|PreventionType"` across world.rs/spells.rs/auras.rs - no hits).
  `prevention_type` is not even a field on `SpellTemplate`, and aura kind 27 (MOD_SILENCE) is not
  in M4I_AUDIT.md.
- Difference: a silenced caster can freely start a magic cast that should fail with
  SPELL_FAILED_SILENCED. Not reachable by the current <=12 ability set (no silence aura is in the
  audited row set), so observably dormant today - but the SLICE explicitly names "silenced gates".
- Suggested fix: when the silence aura kind is added, add a `prevention_type == SILENCE` gate in
  `begin_cast` mirroring CheckCasterAuras; track it in M4I_AUDIT until then.
- Resolution: done as suggested, and the aura kind landed with it (2026-06-14), re-verified
  2026-08-02. `SpellTemplate::prevention_type: u8` (`crates/world-core/src/spells.rs:409`) is loaded
  from `spell_template.preventiontype` (`spells.rs:1591`), and `begin_cast` fails with
  `Reason::Silenced` on
  `has_kind(caster, auras::AURA_MOD_SILENCE) && spell.prevention_type ==
  spells::SPELL_PREVENTION_TYPE_SILENCE` (`crates/world-core/src/world/cast_state.rs:718-727`) —
  the exact `unitflag & UNIT_FLAG_SILENCED && PreventionType == SILENCE` pair from
  `Spell::CheckCasterAuras` (Spell.cpp:6062). CONSTANT CHECKED BY NUMBER:
  `SPELL_PREVENTION_TYPE_SILENCE = 1` (`spells.rs:982-984`). `refresh_cc_state` sets
  `UNIT_FLAG_SILENCED` (0x2000) from the aura, mirroring `HandleAuraModSilence`. Pinned (DB-gated)
  by `spells::tests::prevention_type_splits_silence_from_pacify` (`spells.rs:5311-5336`), which
  asserts Frostbolt (116) loads 1 and Sinister Strike (1752) loads 2. NOT raised by this slice and
  still absent: the mid-cast `InterruptSpell` when a silence lands on an in-progress cast.

## F2: NOT_STANDING gate missing [severity: minor]
- C++: src/game/Spells/Spell.cpp:4602 - a player-controlled, non-triggered caster who is not in
  StandState and whose spell lacks `SPELL_ATTR_ALLOW_WHILE_SITTING` returns
  `SPELL_FAILED_NOT_STANDING`.
- Rust: MISSING. `begin_cast` (world.rs:12509-12756) has no stand-state check; the sitting/stand
  plumbing exists (`stand_state_change`, world.rs:2857) but is not consulted before a cast.
- Difference: a seated player can cast a normal spell that the reference would reject with
  NOT_STANDING (the client also expects the server to refuse). Concrete: sit, then cast Frostbolt -
  C++ returns NOT_STANDING, Rust starts the cast bar.
- Suggested fix: before the GCD check, if the caster is sitting and the spell lacks
  ALLOW_WHILE_SITTING, fail with `Reason::NotStanding`.
- Resolution: done as suggested but at a different place in the order — deliberately, and the
  ordering is the point (2026-06-14), re-verified 2026-08-02.
  `if player.stand_state != 0 && spell.attributes & SPELL_ATTR_ALLOW_WHILE_SITTING == 0 { return
  fail(world, Reason::NotStanding); }` (`crates/world-core/src/world/cast_state.rs:532-534`) sits
  right after the CASTER_DEAD gate and BEFORE mounted / reagents / focus / power / crowd-control —
  not "before the GCD check" as suggested — because the oracle tests NOT_STANDING there
  (Spell.cpp:4603), so the fail-reason byte the client receives matches when several gates fail at
  once. The `!m_IsTriggeredSpell && player-controlled` guard is implicit: `begin_cast` is the
  player-initiated non-triggered path.

## F3: CheckRange minimum-range (TOO_CLOSE) not enforced [severity: minor]
- C++: src/game/Spells/Spell.cpp:6258 (`Spell::CheckRange`) - `if (minRange && dist < minRange*minRange)
  return SPELL_FAILED_TOO_CLOSE`, with min range from `GetMinMaxRange` (line 6198/6205).
- Rust: only max range is checked (world.rs:12677-12680); `spell_range_min` exists
  (used for fishing at 17303) but is never consulted in the cast path.
- Difference: a min-range spell cast on a target standing too close succeeds where C++ returns
  TOO_CLOSE. Few <=12 spells carry a min range, so low practical impact.
- Suggested fix: fetch `spell_range_min(range_index)` and fail with `Reason::TooClose` when the
  target is inside it.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02.
  `let min_range = world.sim.dbc.spell_range_min(spell.range_index); if min_range > 0.0 && dist <
  min_range { return fail(world, Reason::TooClose); }`
  (`crates/world-core/src/world/cast_state.rs:657-661`), inside the range block and ahead of the
  max-range test, mirroring `Spell::CheckRange`'s `SPELL_FAILED_TOO_CLOSE`.

## F4: PACIFY gate keyed on is_offensive, not PreventionType [severity: minor]
- C++: src/game/Spells/Spell.cpp:6064 - PACIFY blocks only when
  `m_spellInfo->PreventionType == SPELL_PREVENTION_TYPE_PACIFY` (physical abilities), via
  CheckCasterAuras.
- Rust: world.rs:12582 - `if has_kind(AURA_MOD_PACIFY) && spells::is_offensive(spell)` fails with
  Pacified. `is_offensive` keys on damage-effect presence, not on the spell's prevention type.
- Difference: the two predicates disagree for (a) physical abilities that deal no direct damage
  (a pacify-blocked ability with PreventionType=PACIFY but no damage effect - C++ blocks, Rust
  allows) and (b) damaging spells whose PreventionType is not PACIFY (C++ allows, Rust blocks). At
  <=12 the overlap is close enough that the everyday cases match, but the discriminator is wrong.
- Suggested fix: add a `prevention_type` field to `SpellTemplate` and gate pacify on
  `prevention_type == PACIFY` rather than `is_offensive`.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. The `is_offensive`
  damage-effect proxy is gone from this gate: it is now
  `if world.sim.aura.book.has_kind(caster, auras::AURA_MOD_PACIFY) && spell.prevention_type ==
  spells::SPELL_PREVENTION_TYPE_PACIFY { return fail(world, Reason::Pacified); }`
  (`crates/world-core/src/world/cast_state.rs:728-733`), the reference's own discriminator.
  CONSTANT CHECKED BY NUMBER: `SPELL_PREVENTION_TYPE_PACIFY = 2` (`crates/world-core/src/spells.rs:985-987`).
  Both halves of the finding's `- Difference:` bullet are closed by the same change — a
  PreventionType=PACIFY ability with no damage effect is now blocked, and a damaging spell whose
  PreventionType is not PACIFY is now allowed.

## F5: max-range omits combatreach rangeMod [severity: minor]
- C++: src/game/Spells/Spell.cpp:6225 (`GetMinMaxRange`) - `maxRange += rangeMod`, where rangeMod
  is caster+target combat reach (plus MELEE_LEEWAY when both move forward). CheckRange compares
  squared 3D distance against this padded maxRange.
- Rust: world.rs:12677 - `max_range = spell_range_max(range_index).max(MELEE_RANGE)` compared
  against `horizontal_distance`; no per-target combat-reach addition. The `.max(MELEE_RANGE)`
  floor approximates reach for small targets but undershoots against large creatures.
- Difference: a player at the true edge of range against a large-radius creature can get
  OUT_OF_RANGE where the reference (with target reach added) allows the cast. Edge-of-range only;
  minor for <=12.
- Suggested fix: add caster+target combat reach to `max_range` before the distance comparison.
- Resolution: done as suggested (2026-06-14), and since tightened further — re-verified 2026-08-02.
  `let range_mod = world.combat_reach(caster) + world.combat_reach(target); let max_range =
  world.sim.dbc.spell_range_max(spell.range_index) + range_mod;`
  (`crates/world-core/src/world/cast_state.rs:662-666`). `MapState::combat_reach`
  (`crates/world-core/src/world.rs:61473-61481`) is `1.5` for a player (`PLAYER_COMBAT_REACH`) and
  the creature's own `combat_reach` otherwise, porting `WorldObject::GetCombatReach`.
  CHANGED SINCE THE 2026-06-14 NOTE BELOW, which describes a `.max(MELEE_RANGE)` floor kept on top:
  that floor is GONE, and the comment at `cast_state.rs:651-653` says why — "no melee floor: a
  sub-5yd spell really does reject a target the reaches don't bring into range". Today's code is the
  closer of the two to `GetMinMaxRange`. Still not modelled, as the note says: the `MELEE_LEEWAY`
  bonus for two units moving forward.

# Acknowledged divergences
- Manager singleton -> owned `World` task with per-spell `cooldowns`/`category_cooldowns` maps:
  idiom, behavior preserved (world.rs:8980).
- `SpellCastResult` enum -> `Result<CastPlan, CastFail>` + `CastFailureReason` wire enum, hand-
  serialized SMSG_CAST_RESULT (the typed crate's polarity is inverted per KNOWN): the reasons map
  1:1 via `cast_reason`. Verified the fail closure (world.rs:12521) uses the hand-rolled
  `update::cast_result_fail`.
- Cast time computed in `spells::plan` up front but applied only after gates pass; C++ defers it to
  `Prepare` after CheckCast. Same observable result (no charge/mod consumed on a gate failure
  because spellmods are read, not consumed, in plan). Idiom - PARITY.
- Pushback step formula `pushback_ms` (world.rs:29824) = `hits<5 ? 1000-hits*200 : 200` is an exact
  port of `GetNextDelayAtDamageMsTime` (Spell.h:826). Resist roll `resists_pushback`
  (world.rs:14788) reproduces `SPELLMOD_NOT_LOSE_CASTING_TIME` over a base of 100. PARITY.
- Channel pushback (world.rs:14372) checks the duration-loss flag before the plain-damage break,
  matching `Spell::DelayedChannel` ordering; self-damage and creature victims excluded as upstream.
- Interrupt-flag constants verified against SpellDefines.h:351-358: PUSHBACK=0x02, DAMAGE_CANCELS
  =0x10, AURA_INTERRUPT_FLAG_DAMAGE=0x02 - all match.
- `SPELL_ATTR_NOT_IN_COMBAT` = 0x1000_0000 (world.rs:12519) matches SharedDefines bit 28. PASSIVE
  = 0x40 (spells.rs:307) matches.
- Warrior combo-point failure returning CasterAurastate instead of NoComboPoints (world.rs:12653)
  matches Spell.cpp:4642 exactly.
- Power-type matching (mana/rage/energy only) and percent-of-max cost (spells.rs:794-806): matches
  the flat+percent shape of `CalculatePowerCost`; the <=12 set has no manaCostPerlevel or
  ManaCostPercentage-on-rage spells, so the simplified percent (max_power vs CreateMana) is
  observationally equivalent for the audited surface.

# Deferred (tracked)
- Talents/spellmods affecting cost/cast-time/range/pushback: task #51 M4.q (now partly landed -
  `modded_value`/`apply_spell_mods` are wired into begin_cast and resists_pushback). The
  SPELLMOD_RANGE application from GetMinMaxRange:6222 is not applied, consistent with #51 scope.
- Hit/resist rolls + spell_proc_event procEx: task #50 M4.p - out of CheckCast scope.
- Area auras beyond self: M7 - out of scope.

# Ledger & tag discrepancies
- The "Spells / auras (M4.i)" note lists channeled casts + pushback as task #49 M4.o "Missing";
  the M4.o MEMORY note and the code (spell_pushback / spell_channels) show it shipped. The
  UPSTREAM_SYNC "Missing - owners" bullet is stale and should drop the channeling/pushback item.
- SILENCE, NOT_STANDING, and CheckRange-min are real CheckCast gates absent from both the code and
  the "Missing - owners" list. They are within the gate set the slice names but outside the
  level-<=12 aura/ability surface M4I_AUDIT enumerates, so they read as untracked gaps; recommend
  a one-line "deferred CheckCast gates (silence/standing/min-range/pacify-by-prevention)" entry in
  M4I_AUDIT.md so the ledger's completeness claim is honest.
- Provenance tags in begin_cast are accurate: each gate's `upstream:` comment points at the right
  Spell.cpp symbol. No mis-tagged constants found in this slice.

# Out of scope
- ENABLE_PLAYERBOTS blocks in CheckCast (Spell.cpp:4938, 6423) - PlayerBot, do-not-port.

# Coverage
- C++ symbols in slice: CheckCast, CheckCasterAuras, CheckRange, GetMinMaxRange, CheckPower,
  CalculatePowerCost, Prepare/cast lifecycle, Delayed, DelayedChannel (9). Mapped via tags/found
  in Rust: 6 fully (cooldown/GCD/power/combo/focus/aurastate/range-max/LoS, pushback, channel
  pushback). Partially mapped: CheckCasterAuras (stun/fear/confuse/pacify present; silence missing).
  Missing gates: silence, NOT_STANDING, CheckRange-min, GetMinMaxRange rangeMod.
- Delegated (wow_srp/gtker): SMSG_CAST_RESULT and SMSG_SPELL_DELAYED are hand-serialized per KNOWN
  (typed crate polarity inverted); raw lane verified at update::cast_result_fail and the inline
  SMSG_SPELL_DELAYED body (world.rs:14358). No golden byte test located for these opcodes in this
  slice - acceptable as KNOWN documents the hand-roll, but a golden pin would be desirable.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib spells::` - both tests are
  `#[ignore]` (require a running Postgres with imported content); 0 passed, 0 failed, 2 ignored.
  Effectively no automated coverage of the cast pipeline in this environment.

## Fix history (2026-06-14, first pass)
HISTORICAL — the three notes below were re-verified against today's tree on 2026-08-02 and their
claims moved into each finding's own `- Resolution:` bullet with current `file:line`. The cast path
has since moved out of `world.rs` into `world/cast_state.rs`, and one behaviour has changed: F5's
`.max(MELEE_RANGE)` floor was later removed.

- **F2** (NOT_STANDING) FIXED: `begin_cast` now fails with `Reason::NotStanding` when the player is seated (`stand_state != 0`) and the spell lacks `SPELL_ATTR_ALLOW_WHILE_SITTING` (0x08000000). `begin_cast` is the player-initiated, non-triggered path, so the upstream `!m_IsTriggeredSpell && player-controlled` guard is implicit. This is the reachable case (sit → cast Frostbolt now correctly refused).
- **F1** (SILENCE) and **F4** (PACIFY by PreventionType): both need a `prevention_type` field on `SpellTemplate` (and, for F1, the MOD_SILENCE aura kind). Neither is in the ≤12 audited set — F1 is dormant (no silence aura), F4's `is_offensive` proxy matches the everyday ≤12 cases. Tracked for a `prevention_type` pass.
- **F3** (TOO_CLOSE min-range) and **F5** (combatreach rangeMod): range-precision deltas; few ≤12 spells carry a min range and the combatreach pad is small. Tracked; low impact.

## Fix history — prevention_type pass (2026-06-14)
- **F1** (SILENCE) FIXED. Added `SpellTemplate.prevention_type` (loaded from `vanilla.spell_template.preventiontype`) and the `AURA_MOD_SILENCE = 27` aura kind. `begin_cast` now fails with `Reason::Silenced` when the caster holds a `MOD_SILENCE` aura **and** `prevention_type == SPELL_PREVENTION_TYPE_SILENCE` (1) — the exact `unitflag & UNIT_FLAG_SILENCED && PreventionType == SILENCE` predicate from `Spell::CheckCasterAuras` (Spell.cpp:6062). `refresh_cc_state` sets `UNIT_FLAG_SILENCED` (0x2000) from the aura, mirroring `HandleAuraModSilence` (SpellAuras.cpp:2788), and `MOD_SILENCE` joins the cc-recompute match arm so apply/remove flips the flag. (The mid-cast `InterruptSpell` of an in-progress silence-prevented cast on aura apply is a separate behavior, not raised by this slice; the begin_cast gate is closed.)
- **F4** (PACIFY by PreventionType) FIXED. The pacify gate now keys on `prevention_type == SPELL_PREVENTION_TYPE_PACIFY` (2) instead of the `is_offensive` damage-effect proxy, matching the C++ discriminator. Verified against real data: Frostbolt (116) loads PreventionType=1 (silence), Sinister Strike (1752) loads PreventionType=2 (pacify) — the magic/physical split the reference encodes. Test: `spells::tests::prevention_type_splits_silence_from_pacify` (ignored; needs imported content).
- **F3** (TOO_CLOSE) and **F5** (combatreach rangeMod) remain tracked in the minor tail; not addressed here.

## Fix history — minor tail (2026-06-14)
- **F3 FIXED**: `begin_cast` now fetches `spell_range_min(range_index)` and fails with `Reason::TooClose` when the target is inside it (`min_range > 0 && dist < min_range`), mirroring `Spell::CheckRange`'s `SPELL_FAILED_TOO_CLOSE`.
- **F5 FIXED (pragmatic)**: the max-range comparison now pads by `combat_reach(caster) + combat_reach(target)` (a new `combat_reach` helper: 1.5 for players, the creature's model reach otherwise — `WorldObject::GetCombatReach`), then keeps the `.max(MELEE_RANGE)` floor: `max_range = (spell_range_max + caster_reach + target_reach).max(MELEE_RANGE)`. This fixes the undershoot against large-radius creatures (the finding's concern) while the floor still protects field-verified short-range/melee casts; the MELEE_LEEWAY moving-forward bonus is not modeled (movement nuance, immaterial).
