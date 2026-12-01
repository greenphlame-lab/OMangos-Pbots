---
area: ai
slice: ai__TotemAI_PetAI (TotemAI, PetAI, GuardianAI, GuardAI)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1, F3-F8 resolved — F1/F4/F5/F6/F8 re-verified 2026-08-03; F2 carries no body
  Resolution, it is REFUTED only in the ledger)
checked: 2026-06-15
---

# Summary
The totem/pet AI surface that exists (LEDGER_STATUS=partial; "minimal pets"
M4.s, "totems with pulse AI" M4.m) is implemented as map-task tick loops
(`tick_pets`, `tick_temp_summons`) rather than per-creature AI objects — an
accepted singleton->service idiom. Within that surface, the totem and pet
*target selection* diverges from the C++ in ways that change observable
behavior: the totem only ever fires at the owner's combat opponent, never at
the C++ "nearest attackable unit in range"; the pet assist deliberately skips
player attackers; and the pet has no aggressive-react proximity acquisition and
no fight-back-when-attacked path. The pulse cadence is a hardcoded fixed timer
instead of the C++ "retry every UpdateAI, gated only by spell cooldown."
GuardianAI and GuardAI as distinct AI classes are not separately ported;
guardian companions ride the same pet tick (KNOWN). **Correction (2026-08-06):
the original claim that city-guard proximity assist
(GuardAI::MoveInLineOfSight) "has no counterpart here" is WRONG as of
`7caebb37` (2026-06-24) — `World::guard_assist`
(crates/world-core/src/world.rs) ports all three rescue tiers. See the
Ledger & tag discrepancies section.**

# Findings

## F1: Totem fires only at the owner's opponent, not the nearest attackable unit [severity: major]
- C++: src/game/AI/BaseAI/TotemAI.cpp:84-101 (`TotemAI::UpdateAI`) — when the
  remembered victim is gone/invalid, the totem runs
  `NearestAttackableUnitInObjectRangeCheck(m_creature, owner, maxRange)` over
  all objects in range and attacks the nearest unit it *can attack on sight*
  (CanAttackOnSight, in range, not assistable, visible). This is independent of
  whether the owner is currently in combat with that unit.
- Rust: crates/world-core/src/world.rs:19758-19777 (`tick_temp_summons`) — the
  totem's victim is computed strictly from `self.combat`: either the owner's
  current `fight.target`, or an attacker whose target == owner. There is no
  range-scan over hostile units in radius that aren't already fighting the
  owner.
- Difference: A Searing Totem (3599) dropped next to a neutral-aggressive mob
  that has not yet engaged the player will, in C++, acquire and burn that mob
  (it is attackable-on-sight and in range). In the Rust port the totem stays
  idle until the owner is personally in combat with something. Concrete input:
  player drops Searing Totem within ~20yd of an un-pulled hostile creature and
  stands still — C++ totem opens fire, Rust totem does nothing.
- Suggested fix: replace the combat-derived victim with a nearest-attackable
  scan over units within `range` (mirror `CanAttackOnSight` + visibility +
  not-assistable), preferring the cached victim if still valid, falling back to
  the owner's opponent only as one candidate among the in-range hostiles.
- Resolution: FIXED — the `NearestAttackableUnitInObjectRangeCheck` fallback the finding said was absent now exists. `totem_pulse_victim` (`crates/world-core/src/world.rs`) still prefers the owner's current opponent, then an attacker of the owner, and finally falls through to `.or_else(|| match self.sim.map.get(totem) { Some(Entity::Creature(c)) => self.nearest_attackable_creature(at, c.faction, range), _ => None })`, so the reported repro (Searing Totem next to an un-pulled hostile with the owner idle) now fires. `nearest_attackable_creature` filters on `health > 0 && can_initiate_attack(unit_flags) && dbc.is_hostile(...)` within `range` and returns the nearest by 3D distance, mirroring `TotemAI::UpdateAI`'s in-range attackable scan (`TotemAI.cpp:83-101`). Two residues a fresh sweep would file separately, NOT this finding: the scan matches `Entity::Creature` only, so upstream would also acquire a hostile PLAYER; and upstream keeps a sticky `i_victimGuid` that is preferred over the owner-combat target while it stays valid. No unit test pins the fallback.

## F2: No self-target fallback for a zero-range totem spell [severity: minor]
- C++: src/game/AI/BaseAI/TotemAI.cpp:93-100 — when `maxRange == 0` the totem
  sets `victim = m_creature` (casts on itself) rather than searching.
- Rust: crates/world-core/src/world.rs:19741-19743 — an offensive pulse with no
  valid hostile in range simply skips; a `range` of 0 is `.max(MELEE_RANGE)`
  (world.rs:19751-19754) so the zero-range self-cast branch is unreachable, and
  buff totems are handled at arrival, not on the pulse.
- Difference: any 1.12 offensive totem whose pulse spell has `rangeIndex` -> 0
  (self/around-caster radius cast) would, in C++, cast on itself each beat; the
  Rust port would treat MELEE_RANGE as the radius and require an external
  hostile. No shipped Classic active totem is known to use rangeIndex 0, so this
  is latent rather than actively wrong.
- Suggested fix: when the spell's range is genuinely 0, cast on the totem itself
  instead of clamping to MELEE_RANGE and requiring an external victim.

## F3: Totem/pet pulse cadence is a fixed timer, not "retry every tick gated by cooldown" [severity: minor]
- C++: src/game/AI/BaseAI/TotemAI.cpp:58-115 — `UpdateAI` runs every map update;
  the only throttles are `IsNonMeleeSpellCasted` (don't double-cast) and
  `IsSpellReady` (the spell's own cooldown). There is no fixed re-acquire timer.
  PetAI.cpp:143-342 likewise auto-casts every UpdateAI gated only by
  `IsSpellReady` / `CanAutoCast`.
- Rust: crates/world-core/src/world.rs:19734 (`PULSE_RETRY = 1s`) and
  world.rs:18264 (pet `next_pulse_at = now + 2s`). The pet's 2s beat is a
  hardcoded interval unrelated to the spell's actual recovery_time; a fast pulse
  (e.g. an Imp Firebolt with no recovery) is throttled to 0.5/s instead of being
  gated only by GCD/cast time.
- Difference: for a pulse spell whose recovery_time is shorter than 2s (pets) or
  whose cast cadence the C++ would allow more often than 1s (totems), the Rust
  port fires less often. For Searing Totem the spell cooldown dominates, so the
  totem case is largely masked; the pet 2s constant is the sharper edge.
- Suggested fix: drive the pulse purely off the spell's recovery_time/cast time
  + a per-tick retry (as the totem branch already does for the no-victim retry),
  and drop the standalone 2s pet constant.
- Status 2026-08-02: **PREMISE CONFIRMED, NOT FIXED — and applying the filed fix today would be a
  SERIOUS BUG.** The fixed timers are real (`PULSE_RETRY = 1s` for totems, a 2 s `next_pulse_at` for
  pets) where `PetAI::UpdateAI` retries every tick gated only by `IsSpellReady`, which the port already
  implements fully in `pick_pet_autocast`.
  But a pet's autocast calls `cast_state::execute_cast` DIRECTLY, which lands the spell instantly and
  applies neither cast time nor GCD — those live in `begin_cast` (`plan.gcd_ms`, `plan.cast_ms`).
  Upstream paces the pet with three things `IsSpellReady` is not: `AddGCD(StartRecoveryTime)` on every
  non-triggered cast (`Spell.cpp:2978`), the `HasGCD` reject in `CheckCast` (`Spell.cpp:4594`), and
  `IsNonMeleeSpellCasted(false)` returning early while a cast bar runs (`PetAI.cpp:200`).
  **Dropping the 2 s constant today would make an Imp's Firebolt fire at the 20 Hz map tick.**
  Coincidentally 2 s is right for the imp — Firebolt's 2 s cast exceeds the 1.5 s GCD, so upstream's
  cadence IS 2 s. The constant is wrong in principle and near-correct for the reachable case.
- Needs `crates/world-core/src/world/cast_state.rs`: pet autocast must route through a path carrying
  `plan.gcd_ms` / `plan.cast_ms` occupancy (or `execute_cast` must gain them for creature casters).
  Only then can `tick_pets` drop to a per-tick retry.
- Resolution: FIXED, both halves — **and the finding badly understated it.** The report called the totem
  case "largely masked". Measured against the live DB and `SpellCastTimes.dbc`, it was not:
  Searing Totem's pulse **3606** has `castingTimeIndex 24` = **2200 ms** with zero recovery, so its
  entire cadence IS its cast bar — and the port fired it through `execute_cast` on a 1 s `PULSE_RETRY`,
  meaning **every Searing, Magma and Fire Nova totem in the game did 2.2x its upstream DPS.**
  Hunter pet Claw **16827** is instant with `startRecoveryTime 1500`, so upstream's cadence is 1.5 s
  against the port's 2 s constant — every focus-fed pet lost **25% of its ability throughput**. (Imp
  Firebolt at 2000 ms cast is the one the old constant accidentally matched.)
  Occupancy first, as required: `begin_creature_cast` now reports whether a bar opened, and new
  `MapState::ai_spell_ready` (`WorldObject::IsSpellReady`), `gcd_elapsed` (`Spell::CheckCast`'s
  `HasGCD`, `Spell.cpp:4594`) and `add_gcd` (`Spell::prepare`'s `AddGCD`, `Spell.cpp:2978`) gate both
  pet autocast and totem pulse — reject while a bar holds (`PetAI.cpp:200` / `TotemAI.cpp:65`), reject
  on GCD, stamp GCD, route through the bar. Only THEN were the fixed timers dropped.
  `pets::Controlled::next_pulse_at` was RENAMED `spells_disabled_until` rather than deleted: it was
  silently double-booked as the charmed-player `PlayerAI::m_spellsDisabled` lull, so deleting it would
  have broken mind control.
  RED: `the totem opens exactly one 2.2s cast bar in two seconds / left: 0 / right: 1` and
  `the next Claw comes off the 1500 ms GCD, not a 2 s constant / left: 0 / right: 1`.

## F4: Pet assist skips player attackers (getAttackerForHelper divergence) [severity: major]
- C++: src/game/AI/BaseAI/PetAI.cpp:380-382 and GuardianAI.cpp:65-66 — a
  non-passive, non-staying pet whose owner is in combat does
  `AttackStart(owner->getAttackerForHelper())`. `getAttackerForHelper` returns
  *any* current attacker of the owner, including a hostile player (PvP).
- Rust: crates/world-core/src/world.rs:18244-18253 (`tick_pets`) — the assist
  scan is `fight.target == owner && !attacker.is_player()`, explicitly excluding
  player attackers.
- Difference: in world PvP, when an enemy player attacks the pet's owner, the
  C++ pet (aggressive or defensive) turns and attacks that player; the Rust pet
  ignores them entirely and never assists against a player aggressor.
- Suggested fix: drop the `!attacker.is_player()` filter; assist whoever is
  attacking the owner regardless of type, matching `getAttackerForHelper`. Gate
  only on PvP-flag/attackability the same way `begin_attack` already does.
- Resolution: FIXED — the `!attacker.is_player()` filter is gone. `tick_pets` (`crates/world-core/src/world.rs`) now runs, under `if !in_combat && react >= 1`, `let attacker = self.sim.melee.state.iter().find(|(_, fight)| fight.target == owner || fight.target == pet).map(|(&attacker, _)| attacker);` followed by `self.begin_attack(pet, attacker, now)`, tagged "including a hostile player in PvP (getAttackerForHelper returns any attacker; begin_attack still gates attackability)". Matches the oracle: `PetAI::UpdateAI` calls `AttackStart(owner->getAttackerForHelper())` for a non-passive, non-staying pet whose owner is in combat (`PetAI.cpp:378-381`), and `Unit::getAttackerForHelper` (`Unit.h:1239-1248`) returns `GetVictim()` else the first of `m_attackers` with no type filter. Residue for a future sweep, not this finding: upstream also gates the assist on `!staying` (`COMMAND_STAY`), which the port's assist arm does not check. No unit test pins the PvP arm.

## F5: Pet has no aggressive-react proximity acquisition (MoveInLineOfSight) [severity: major]
- C++: src/game/AI/BaseAI/PetAI.cpp:75-96 (`PetAI::MoveInLineOfSight`) — an
  aggressive pet (HasReactState(REACT_AGGRESSIVE)) with no live victim attacks
  any non-civilian it can attack on sight within `GetAttackDistance(who)`, LoS,
  and Z range, and puts the owner in combat.
- Rust: crates/world-core/src/world.rs:18242-18254 — the only proactive path is
  the owner-assist (react >= 1). There is no scan for nearby hostiles to engage
  on sight, so REACT_AGGRESSIVE behaves identically to REACT_DEFENSIVE.
- Difference: set the pet to Aggressive, stand near an un-pulled hostile while
  the owner is *not* in combat — C++ pet charges it; Rust pet stays on heel.
  Aggressive and Defensive are observably indistinguishable in the port.
- Suggested fix: in `tick_pets`, when `react == 2` and the pet has no victim and
  the owner is not already engaged, scan for the nearest attackable hostile
  within the pet's attack distance and `begin_attack` it (also pulling the owner
  into combat, matching PetAI.cpp:93-94).
- Resolution: FIXED — REACT_AGGRESSIVE and REACT_DEFENSIVE are now observably different, which was the finding. `tick_pets` (`crates/world-core/src/world.rs`) runs `if !in_combat && react == 2 && let Some(foe) = self.nearest_attackable_creature(&pet_pos, pet_faction, AGGRO_RADIUS) { self.begin_attack(pet, foe, now); continue; }`, tagged `PetAI::MoveInLineOfSight (REACT_AGGRESSIVE)`. Residues named rather than hidden (not part of this finding's claim): `PetAI::MoveInLineOfSight` (`PetAI.cpp:74-95`) also excludes `IsCivilian`, uses the level-scaled `Unit::GetAttackDistance` (`Unit.cpp:12083-12113`, base `GetDetectionRange`, +-1 yd per level with a -25 level cap) where the port uses the flat `const AGGRO_RADIUS: f32 = 18.0` even though the scaled `aggro_radius_with` helper exists in the same file, requires LoS plus `CREATURE_Z_ATTACK_RANGE_MELEE`, targets players too, and calls `owner->SetInCombatState(true, who)`. No unit test pins the aggressive-react arm.

## F6: Pet does not fight back when attacked (no AttackedBy) [severity: major]
- C++: src/game/AI/BaseAI/PetAI.cpp:468-482 (`PetAI::AttackedBy`) — when the pet
  itself is attacked and has no victim, is not retreating, and is not
  REACT_PASSIVE, it `AttackStart(attacker)`.
- Rust: no counterpart. `tick_pets` (world.rs:18226-18278) only assists attacks
  on the *owner*; a hostile that attacks the pet directly (and not the owner) is
  never answered. There is no AttackedBy hook routed to the pet.
- Difference: an enemy that targets the pet directly (e.g. AoE or a mob that
  pulls the pet) — owner not in that mob's combat — leaves a non-passive Rust
  pet standing there taking hits without retaliating; the C++ pet fights back.
- Suggested fix: when damage/attack is registered against a pet creature, if it
  has no victim and react != passive and it is not retreating, `begin_attack`
  the attacker.
- Resolution: FIXED — covered by the same clause as F4: the assist scan in `tick_pets` (`crates/world-core/src/world.rs`) is `.find(|(_, fight)| fight.target == owner || fight.target == pet)`, and the `|| fight.target == pet` arm IS `PetAI::AttackedBy` — gated by `react >= 1` (non-passive) and `!in_combat` (no live victim), which is upstream's `!(GetVictim() || GetIsRetreating() || HasReactState(REACT_PASSIVE))` guard (`PetAI.cpp:468-482`) minus the retreat flag, which the port has no analogue for. Polled once per pet tick rather than hooked on the damage event — the documented collapsed-AI idiom (per-creature AI objects become map-task tick loops). No unit test pins the fight-back arm.

## F7: Pet "stop attacking" guards (victim moving home / crowd-control) absent [severity: minor]
- C++: src/game/AI/BaseAI/PetAI.cpp:167-186, 351-358 — the pet drops its victim
  if the victim is evading home (`IsEvadingHome`), or is crowd-controlled with an
  aura the pet should avoid breaking (`HasAuraPetShouldAvoidBreaking`), or if
  `!m_unit->CanAttack(victim)`.
- Rust: crates/world-core/src/world.rs:18255-18266 — the pulse simply fires at
  `fight.target` whenever in combat and the timer is up, with no re-validation
  that the target is still attackable / not CC'd / not evading home.
- Difference: a pet whose target gets sapped/feared (an aura the player would
  not want broken) will, in C++, hold; the Rust pet keeps pulsing into it and
  breaks the CC. Concrete: Imp pulsing Firebolt into a mob the rogue just
  Sapped.
- Suggested fix: before the pulse cast, re-validate the victim (attackable,
  not CC'd-with-avoid aura, not evading home) and drop combat if invalid,
  mirroring PetAI.cpp:177 and :351.
- Status 2026-08-02: **PREMISE SPLIT — one arm already covered, one blocked.**
  Victim moving home: effectively covered. `evade_inner` calls `end_attack` for every attacker of the
  evading creature, so the pet's combat state drops. No `IsEvadingHome` flag exists to consult, but the
  observable matches.
  Crowd-control: genuinely absent, and **it cannot be ported faithfully without an aura timestamp.**
  `HasBreakableByDamageCrowdControlAura` (`Unit.cpp:10787`) needs, per aura,
  `GetHolder()->GetAuraApplyMSTime() >= excludeAuraApplyMSTimeCutoff`, where the cutoff is
  `charminfo->GetPetLastAttackCommandTime()` (`PetHandler.cpp:216`). `ActiveAura`
  (`crates/world-core/src/auras.rs:304`) carries no apply time.
  **Implementing without it INVERTS the intended behaviour**: a hunter who deliberately commands the pet
  onto a sapped target would be refused, which is exactly the case the cutoff exists to allow. That is
  why this was not landed.
- Needs `crates/world-core/src/auras.rs`: add `applied_at: Instant` to `ActiveAura`, set in
  `AuraBook::apply` / `apply_passive`. The pet-side half — `last_attack_command_at` on
  `pets::Controlled`, plus the `IsCrowdControlled` and breakable-CC re-validation in `tick_pets` — is
  ready to land the moment that field exists. CC types to scan: `SPELL_AURA_MOD_CONFUSE`,
  `SPELL_AURA_MOD_STUN`, and `SPELL_AURA_TRANSFORM` carrying `AURA_INTERRUPT_FLAG_DAMAGE` (0x2).
- Resolution: FIXED, both halves. `ActiveAura::applied_at` added and stamped in `apply_holder` — **and
  re-stamped on re-application**, because upstream builds a brand-new `SpellAuraHolder`, so a re-cast
  Sap must count as landing AFTER the order. `pets::Controlled::last_attack_command_at` is stamped in
  `pet_command_attack` only when the ordered target differs from the current victim, matching upstream's
  `if (petUnit->GetVictim() != targetUnit)` guard around the whole block (`PetHandler.cpp:206`).
  New `is_crowd_controlled` (`UNIT_FLAG_STUNNED 0x0004_0000` | `CONFUSED 0x0040_0000` |
  `FLEEING 0x0080_0000`, `Unit.h:484-488`) and `has_aura_pet_should_avoid_breaking` (kinds 5/12/56
  carrying `AURA_INTERRUPT_FLAG_DAMAGE` 0x2, excluding the pet's own channel and anything applied before
  the cutoff), wired into `tick_pets` at `PetAI.cpp:177`'s position. Sap 6770 verified by number:
  `effectApplyAuraName1 = 12`, `auraInterruptFlags = 2`.
  RED: `a pet must not chew through crowd control laid down after its attack order`.
  **And the inversion this finding warned about is pinned in the opposite direction too**: dropping the
  `applied_at < cutoff` term fails `a_pet_obeys_an_attack_order_onto_an_already_sapped_target` —
  "crowd control that predates the attack order is exactly what the cutoff exempts, the owner asked for
  this". Without the timestamp the fix would have refused that case, which is why it was held until now.

## F8: Pet autocast selection reduced to a single pulse spell [severity: minor]
- C++: src/game/AI/BaseAI/PetAI.cpp:207-342 — iterates every pet auto-spell,
  separates positive/non-combat vs offensive by combat state, runs
  `CanAutoCast` per candidate, buffs allies from `m_AllySet`, picks one at
  random (`urand`) from the eligible store, and feeds CheckLearning.
- Rust: crates/world-core/src/world.rs:18255-18266 + 17772-17777 — only a single
  `pulse_spell` (creature_template_spells slot 1) is auto-cast, always at the
  pet's current victim; no positive/ally-buff autocast, no random selection
  among multiple eligible spells, no out-of-combat persistent self-cast.
- Difference: a pet with more than one auto-spell, or a beneficial auto-spell
  (e.g. Voidwalker buffs / out-of-combat self-casts), exercises none of it. This
  is within KNOWN ("minimal pets" M4.s scope ≤12) but is recorded here as the
  faithfulness gap on the implemented surface.
- Suggested fix: tracked under minimal-pets follow-up; widen to all
  creature_template_spells entries with positive/offensive gating by combat
  state and a CanAutoCast-equivalent check. (Defer per KNOWN.)
- Resolution: FIXED — the single-`pulse_spell` design the finding described is gone. `pick_pet_autocast` (`crates/world-core/src/world.rs`) iterates the whole `autocast` list, splits by combat state (in combat it skips `spells::is_non_combat`; out of combat it requires `spells::is_positive_spell` and drops a combat spell whose recovery outlasts its duration), routes an in-combat pick at the victim with a self-only spell resolving to the pet, and out of combat sends a no-target spell to the pet and a unit-targeted buff to the owner. Each candidate passes `ai_spell_ready` (`WorldObject::IsSpellReady` — per-spell cooldown, category, school lockout) and `pet_can_auto_cast` (`Spell::CanAutoCast`'s HasAura/max-stack test plus `CheckPower` for focus), and the winner is drawn at random: `let index = rand::rng().random_range(0..eligible.len());`. `pet_check_learning` is wired on a successful cast. Matches the `targetSpellStore` build + `urand` pick of `PetAI::UpdateAI` (`PetAI.cpp:209-321`). No unit test pins the multi-spell selection itself; the cadence work that landed with it is pinned by the F3 tests.

# Acknowledged divergences
- Per-creature AI objects (TotemAI/PetAI/GuardianAI) collapsed into map-task
  tick loops (`tick_temp_summons`, `tick_pets`) — the documented
  singleton/owned-service idiom (MAPPING.md). Behavior, not structure, is what
  is audited above.
- GUID u64 -> shared::ObjectGuid throughout the pet/totem registries: idiom,
  fine.
- Totem 2-yard front offset and slot fan-out (world.rs:19360-19376) match
  EffectSummonTotem; buff totems land their aura at arrival
  (world.rs:19317-19326) rather than on a pulse — faithful to the
  TOTEM_PASSIVE vs TOTEM_ACTIVE split in TotemAI::UpdateAI:62.
- Pet/guardian relinquish-follow on death/unsummon (PetAI.cpp:447-457,
  GuardianAI.cpp:84-94) — the Rust tick drops the registration when the pet
  creature is gone (world.rs:18233-18238); equivalent observable cleanup.
- Imp ranged (m_attackDistance 25, melee disabled, PetAI.cpp:63-69) is partly
  represented as the Imp's Firebolt pulse; the melee-disabled flag itself is not
  modeled (the pet has no melee swing path here), so no behavioral conflict.

# Deferred (tracked)
- Broader pet autocast (multiple spells, ally buffs, random selection) — KNOWN
  "Minimal pets shipped (M4.s) ... Scope ≤12". F8 above is the faithfulness note
  for this; not a new finding beyond what KNOWN already scopes out.

# Ledger & tag discrepancies
- Provenance tags on the ported logic are truncated to `n::UpdateAI`
  (world.rs:18225 "PetAI::UpdateAI" is intact, but world.rs:19733 and the
  follow-movement tag render as `n::UpdateAI`). The grep-visible tag text
  `upstream: \`n::UpdateAI\`` does not name the class — likely a sed/regex
  mangling during a prior edit. The TotemAI pulse tag at world.rs:19733 is
  correct in content. Recommend restoring the full `TotemAI::UpdateAI` /
  `PetAI::UpdateAI` class qualifiers. Feeds a doc/tag fix, not code behavior.
- ~~GuardAI (city guards) and GuardianAI as distinct AI classes have no provenance
  tag anywhere in the tree; ... GuardAI::MoveInLineOfSight (the guard
  proximity-assist tiers, GuardAI.cpp:36-92) is genuinely unrepresented~~ —
  **half REFUTED (2026-08-06).** GuardianAI still has no separate counterpart
  (folded into the pet tick, consistent with the ledger), but
  `GuardAI::MoveInLineOfSight` *is* ported: `World::guard_assist`
  (crates/world-core/src/world.rs, added `7caebb37` 2026-06-24, called from the
  world tick) implements the tiered rescue — 5y-to-`who` + 10y-to-attacker + LOS
  for a player attacked by an NPC, 30y + LOS for PvP, 20y + LOS for an attacked
  guard/civilian — behind the same `CanAssist(who)` / `CanAttackOnSight(victim)`
  faction pair. `IsGuard` maps to `creature_template.extraflags & 0x0400`
  (`entities/creature_stats.rs`, `entities/world_load.rs`), which is 180
  templates / 1,285 spawns in `vanilla`. The remaining accurate part of this
  bullet is that the tiers carry per-constant `upstream:` notes rather than one
  tag naming `GuardAI::MoveInLineOfSight`, which is why a symbol sweep missed
  them.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: TotemAI (Permissible, ctor, MoveInLineOfSight,
  EnterEvadeMode, UpdateAI, IsVisible, AttackStart, getTotem),
  PetAI (Permissible, ctor x2, MoveInLineOfSight, AttackStart, EnterEvadeMode,
  UpdateAI, UpdateAllies, OnUnsummon, JustDied, JustRespawned, AttackedBy),
  GuardianAI (ctor, JustRespawned, UpdateAI, Permissible, JustDied, OnUnsummon,
  EnterEvadeMode), GuardAI (Permissible, ctor, MoveInLineOfSight).
  Mapped via tags/structure: TotemAI::UpdateAI (pulse) -> tick_temp_summons;
  PetAI::UpdateAI (assist/follow/pulse) -> tick_pets; pet bar/react/command ->
  send_pet_bar/pet_action; totem summon -> summon_totem. Missing/divergent:
  the target-acquisition core of both (F1, F4, F5, F6), AttackedBy, the autocast
  selection (F8), the stop-attack validation (F7), GuardAI proximity assist
  (ledger note).
- Delegated (wow_srp/gtker): SMSG_PET_SPELLS via wow_world_messages
  (world.rs:17754) — delegation only; wire layout not re-audited (not in slice).
- Tests run: `cargo nextest run -p world-core --no-run` -> builds clean
  (Finished test profile). No targeted totem/pet behavioral golden tests
  exercised; the divergences above are static-read findings.
