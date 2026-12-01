---
area: combat
slice: combat__Unit_target_selection — Unit::SelectHostileTarget, SetInCombat*/SetInCombatState/ClearInCombat, AttackStop, IsInCombat, UNIT_FLAG_IN_COMBAT + combat-timer maintenance (CombatManager::Update / TriggerCombatTimer), EngageInCombatWith / pet-owner combat propagation
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
---

# Summary
The combat-state *lifecycle* is modelled by a single `HashMap` keyed on the **attacker**
(`Task::combat`, world.rs:16216 `begin_attack`, :16247 `end_attack`), with "in combat" derived
on demand as `combat.contains_key(unit) || combat.values().any(|s| s.target == unit)`
(regen world.rs:13496, taxi :22021). This is a deliberate, much-reduced translation of the C++
`CombatManager` + `UNIT_FLAG_IN_COMBAT` machinery and gets the creature side broadly right: the
pursuit/leash window keyed on `creature_template.pursuit` (15000 ms DB-wide) and `LEASH_RADIUS`
(30 yd) is faithful (resolve_combat world.rs:13910, evade :22392, refresh on damage :21363), and
the SelectHostileTarget victim-choice (110/130, player-priority, taunt) already audited in
combat__ThreatManager.md is present. But the slice's two load-bearing claims — the **player
out-of-combat (OOC) timer** and the **UNIT_FLAG_IN_COMBAT bit on the wire** — are both **absent**:
a player leaves combat the instant the last creature stops targeting them (and they stop
swinging), with no 5 s grace, and the client is never told a unit is in combat. There is also no
pet→owner combat propagation into the in-combat predicate, no empty-threat-list evade in
SelectHostileTarget's "log and continue" branch, and no combat-state tests. Status: DIVERGENT
(within the partial surface KNOWN scopes — the items below are faithfulness gaps in what exists,
not untracked completeness gaps, except F2 which is an observable-state gap).

# Findings

## F1: No player-side out-of-combat timer — combat ends the instant the last attacker drops [severity: major]
- C++: CombatManager.cpp:190-194 `TriggerCombatTimer(bool pvp)` sets `m_combatTimer = pvp ? 5000
  : GetPursuit()` (15000 for a player) on every combat-refreshing action; Unit.cpp:8194-8195
  `SetInCombatState` arms it; CombatManager.cpp:64-73 ticks it down; :88-114 only calls
  `HandleExitCombat`/clears `UNIT_FLAG_IN_COMBAT` once `m_combatTimer == 0` *and*
  `getHostileRefManager().getSize() == 0`. A player who lands one hit and runs stays "in combat"
  for the full timer after the mob drops aggro.
- Rust: world.rs:13496-13497 — `in_combat` for a player is purely `combat.contains_key(&guid) ||
  combat.values().any(|s| s.target == guid)`. There is no `combat_timer`/OOC field on `Player`
  (entities.rs:213) and nothing arms one. When the last creature targeting the player evades/dies
  (`end_attack` removes its entry, world.rs:16247) and the player is not itself a `combat` key,
  the player is out of combat on the very next regen tick.
- Difference: a player tagging a mob then breaking LoS leaves combat the moment the mob leashes
  instead of ~15 s later (PvP: 5 s). Concrete case: melee a mob, immediately `/run` out of its
  threat window — the mob leashes (resolve_combat :13924), `end_attack` fires, and on the next
  2 s regen tick (world.rs:13493) the player regenerates health/mana, can mount, and can log out
  instantly, where retail forces the 5/15 s OOC wait. The PvP 5000 vs 15000 split is entirely
  unrepresented.
- Suggested fix: give the player an `Instant`-typed `combat_until` armed on every
  combat-refreshing action (own swing, taking a hit, being on a threat list) with the
  pvp?5000:15000 split, and fold it into the shared in-combat predicate.
- Resolution: players had no out-of-combat timer at all - combat ended the instant the last attacker dropped. Added `COMBAT_TIMER_PVE = Duration::from_secs(15)` / `COMBAT_TIMER_PVP = Duration::from_secs(5)` in `crates/world-core/src/world.rs`, checked by number against `CombatManager::TriggerCombatTimer` (CombatManager.cpp:190-192, `m_combatTimer = pvp ? 5000 : m_owner->GetPursuit()`) with `Unit::GetPursuit()` = 15000 (Unit.h:1647). `arm_player_combat_timer` writes `Task::player_combat_until` with `.and_modify(|t| *t = (*t).max(until))` so a longer pending timer is never shortened; it is armed through `arm_combat_for_attack` from both combat entry points (`begin_attack` and the `apply_damage_with` damage chokepoint), ORed into `player_in_combat` alongside the melee-state test, re-evaluated every regen tick via `refresh_combat_flag`, and dropped on death and on session teardown (`player_combat_until.remove`). Pinned by `a_lapsed_combat_timer_with_no_hostile_reference_exits_combat_and_stops_the_swing` (`cargo nextest run -p world-core -E 'test(/a_lapsed_combat_timer_with_no_hostile_reference/)'` green 2026-08-03).

## F2: UNIT_FLAG_IN_COMBAT (0x0008_0000) is never set on the wire for players or creatures [severity: major]
- C++: Unit.cpp:8197 `SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IN_COMBAT)` on entering combat and
  :8326 `RemoveFlag(...)` on `ClearInCombat`; :8201/:8327 the `UNIT_FLAG_PET_IN_COMBAT`
  (0x0000_0800) bit likewise. These are replicated update-fields the 1.12 client reads to drive
  its own in-combat UI (red name plate, the client's regen/eat-drink gating, the "you are in
  combat" logout/mount refusal client-side).
- Rust: `set_unit_flag` (world.rs:1427, :19488) and the value-update path only ever write
  `creature.unit_flags`; `begin_attack`/`end_attack` never touch UNIT_FLAG_IN_COMBAT, and players
  have no equivalent at all. The only writer of the bit in the whole tree is the triage content
  script (content/src/world_scripts/triage.rs:244, value `0x0008_0000` — correct). Grep confirms
  no general combat path sets it.
- Difference: the client never sees a unit flagged in-combat. Creatures don't show the in-combat
  plate; the player's own client-side combat lockouts (which key off this self-flag) never engage,
  so the only thing stopping a mid-fight mount/logout is the server predicate — and per F1 that
  predicate releases too early. Observable: a creature actively swinging at you shows a
  non-combat (yellow, not red) name plate.
- Suggested fix: set/clear UNIT_FLAG_IN_COMBAT (and PET_IN_COMBAT for owned units) in
  begin_attack/end_attack for creatures, and replicate the player's own flag, so the client UI
  matches server combat state.
- Resolution: FIXED (2026-08-02). The in-combat half landed earlier (`17a3746b`,
  `refresh_combat_flag`, driven from `begin_attack`/`end_attack` world.rs:27649/:27689, the regen
  tick :21364, death :39035 and the aura arm :59001); this pass closed the missing
  `UNIT_FLAG_PET_IN_COMBAT` half and put the write back on the one read-modify-write spelling.
  - `crates/world-core/src/world.rs:748` — new `const fn combat_flag_word(current, in_combat,
    has_master)`, the `SetInCombatState`/`ClearInCombat` word: the in-combat bit follows the state,
    `UNIT_FLAG_PET_IN_COMBAT` rides along only on a unit with a master (`HasCharmer() ||
    !GetOwnerGuid().IsEmpty()`), and leaving combat drops both.
  - `crates/world-core/src/world.rs:28399` — `has_master`, the single spelling of
    `Unit::GetMasterGuid` (`controlled.owner_of || guardian_owner`); the creature mana-regen gate
    (world.rs:21556) that open-coded the same pair now calls it (rule 4: the dead spelling is gone).
  - `crates/world-core/src/world.rs:28417` — `refresh_combat_flag` now derives the word through
    `combat_flag_word` and publishes it through `set_unit_flag_bit`, so the shared read-modify-write
    (PvP flag, charm/possess, SKINNABLE, BG control-lost) is the ONLY writer of `UNIT_FIELD_FLAGS`
    here; the local `const UNIT_FLAG_IN_COMBAT` shadow of the module constant is deleted. The
    plugin enter/leave hooks stay gated on the in-combat bit itself flipping, matching upstream's
    `notInCombat` guard, so a pet bit moving alone fires nothing.
  - Test: `world.rs:66020` `the_combat_refresh_carries_the_pet_in_combat_bit_and_the_rest_of_the_word`
    (constants re-read by number against Unit.h:485/:501/:472).
  - Red transcript (the pet bit, against the tree as it stood):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(the_combat_refresh_carries_the_pet_in_combat_bit)'
        thread 'world::tests::the_combat_refresh_carries_the_pet_in_combat_bit_and_the_rest_of_the_word'
        panicked at crates/world-core/src/world.rs:65686:9:
        assertion `left == right` failed: an owned unit also flags UNIT_FLAG_PET_IN_COMBAT
          left: 524296
         right: 526344
         Summary 1 test run: 0 passed, 1 failed, 1273 skipped
    ```
    (`524296` = `PLAYER_CONTROLLED | IN_COMBAT`; `526344` adds `0x800`.) Green after the fix, and
    `1260 tests run: 1260 passed` for the crate.
  - No harness note: `refresh_combat_flag` itself hangs off `MapState`, which needs a live `PgPool`,
    so the seam under test is the pure word derivation plus the call-site wiring — there is no
    end-to-end transcript of the broadcast.

## F3: A pet/guardian fighting does not pull its owner into the in-combat predicate [severity: minor]
- C++: Unit.cpp:8199-8233 `SetInCombatState` — when a pet/owned unit enters combat it sets
  `UNIT_FLAG_PET_IN_COMBAT` and, for a player-controlled controller,
  `controller->SetInCombatWith(enemy)` (:8211) so the **owner enters combat** even though the mob
  is hitting the pet, not the owner.
- Rust: the only owner propagation is into the *threat list* at 0 threat (world.rs:23110-23123
  `add_threat`), not into `combat`. The in-combat predicate (world.rs:13496) checks `combat`
  membership / `state.target`, not threat-list membership. Unless the mob actually re-targets the
  owner via `select_threat_targets`, `combat.contains_key(owner)` is false and
  `combat.values().any(target==owner)` is false → the owner reads out of combat.
- Difference: with a hunter/warlock pet tanking, the owner can mount / drink / log out while the
  pet is mid-fight, because the owner is never marked in combat. (Mitigated by the player-priority
  victim override often pulling the owner in as the actual target, but only once the mob switches.)
- Suggested fix: when a unit whose controlling player is `p` enters `combat`, also mark `p` in
  combat (arming F1's timer), mirroring `controller->SetInCombatWith(enemy)`.
- Resolution: a pet/guardian's fight never reached its owner's in-combat predicate - the only owner propagation was into the threat list at 0 threat. `arm_combat_for_attack` (`crates/world-core/src/world.rs`) now resolves both sides through `controlling_player` (`player_controller_of` + `sim.guardian_owner`) and calls `arm_player_combat_timer` for each resolved owner, taking the pvp flag from whether the other side is player-controlled - upstream's `SetInCombatState` -> `controller->SetInCombatWith(enemy)` (Unit.cpp:8211) plus `TriggerCombatTimer(Unit*)`'s `target->HasFlag(UNIT_FLAG_PLAYER_CONTROLLED) && m_owner->HasFlag(...)` pvp test (CombatManager.cpp:184-188), both re-read on 2026-08-03. It runs from `begin_attack` and from the `apply_damage_with` chokepoint, so a mob that only ever hits the pet still flags the owner, who then reads in-combat through `player_in_combat`. No test names the owner-propagation edge specifically; the timer machinery it rides is pinned by `a_lapsed_combat_timer_with_no_hostile_reference_exits_combat_and_stops_the_swing` and the pet-in-combat wire bit by `the_combat_refresh_carries_the_pet_in_combat_bit_and_the_rest_of_the_word` (both green under `cargo nextest run -p world-core` 2026-08-03).

## F4: SelectHostileTarget's empty-threat-list / no-attacker-in-range evade branch is not modelled [severity: minor]
- C++: Unit.cpp:9043-9045 (CC + empty threat list → evade) and :9111-9131 — when a creature is in
  combat but `getThreatManager().getHostileTarget()` returns null and no `m_attacker` is in an
  accessible place / attackable (`CanAttack(m_attacker)`), it calls `evadeFunc()` →
  `EnterEvadeMode()`. This is the path that resets a mob whose whole threat list went unattackable
  (all attackers feign-death / vanished / became immune) without anyone leaving LoS.
- Rust: resolve_combat (world.rs:13893) only ends a fight on target-gone/dead/respawn or
  leash/pursuit; there is no "in combat, threat list empty, no attackable attacker → evade" check.
  `select_threat_targets` (world.rs:23256) only switches among live candidates; it never drives an
  evade when none remain. A mob whose victim feign-deaths with an empty remaining list keeps its
  `combat` entry (its target still exists and is in range) and continues chasing the prone player
  rather than resetting.
- Difference: Feign Death against a single-attacker pull does not reset the mob (it should
  EnterEvadeMode); the mob holds combat on the feigned hunter. Concrete: hunter solo-pulls one mob,
  Feign Death — retail evades the mob to home; here it stays engaged on the prone hunter.
- Suggested fix: in resolve_combat, when a creature in `combat` has an empty/all-unattackable
  threat list and no in-range attackable `m_attacker`, route it through `evade(home)`.
- Resolution: the reset is now modelled event-driven. `creature_victim_lost` (`crates/world-core/src/world.rs`) takes the first still-live, non-suppressed enemy off `sim.threat_state.table` and, finding none, calls `evade_creature_home` -> `evade(creature, leash home)` - `Creature::SelectHostileTarget` returning false -> `EnterEvadeMode` -> `MoveTargetedHome` (Unit.cpp:9105-9131) - bailing to a plain `end_attack` for a player or player-controlled unit, which is the `GetCharmerOrOwnerPlayerOrPlayerItself` bail. It is reached from `resolve_combat`'s dead-victim branch, from the death path, and from `handle_feign_death`, which removes the feigner from every threat list (player arm) or zeroes and suppresses its references (NPC arm) and then routes every creature whose melee target was the feigner through it - so the finding's own concrete case, a solo pull plus Feign Death, now evades the mob home as Unit.cpp:9111-9131 does. Feign Death is genuinely reachable (aura 66 dispatched; the six 1.12 `spell_template` rows 1864/5223/5384/8226/8359/19822). Pinned by `a_resisted_feign_death_leaves_the_hunter_on_every_threat_list`, `an_npc_feign_keeps_its_hostile_references_and_only_zeroes_them`, `feign_death_interrupts_the_spells_aimed_at_the_feigner`, `lifting_one_of_two_feign_auras_does_not_lift_the_feign` (`cargo nextest run -p world-core --run-ignored all -E 'test(/feign/)'` green 2026-08-03). The half of `SelectHostileTarget` that has no combat event to hang off - the per-AI-tick sweep, its CC + empty-threat-list arm (Unit.cpp:9035-9045) and `CombatManager::StartEvadeTimer` for an unreachable victim (Unit.cpp:9086-9101) - is filed separately as F6 rather than left buried inside this finding.

## F5: AttackStop's player attack-swing-cancel message is not sent on stop [severity: minor]
- C++: Unit.cpp:6603-6604 `AttackStop` — `if (!clientInitiated && IsPlayer())
  SendAttackSwingCancelAttack()` so a server-side stop of a *player's* auto-attack tells that
  player's client to drop its swing animation/state.
- Rust: `end_attack` (world.rs:16245) broadcasts `SMSG_ATTACKSTOP` (update::attack_stop) to nearby
  observers but never sends the player-specific cancel; and `end_attack` is reached for players
  only via target-death/removal paths, not a distinct player-attack-stop with the cancel opcode.
- Difference: when the server stops a player's auto-attack for them (target died out from under a
  queued swing, GM despawn), the client isn't told to cancel its own swing, so the client may keep
  showing the attacking pose until it next reconciles. Minor and cosmetic.
- Suggested fix: on a non-client-initiated `end_attack` whose attacker is a player, send the
  attack-swing-cancel message to that player.
- Resolution: FIXED — `Unit::AttackStop` (`Unit.cpp:6603-6604`) sends `SendAttackSwingCancelAttack()`
  (`SMSG_CANCEL_COMBAT`, 0x014E) whenever `!clientInitiated && IsPlayer()`, and does so ABOVE the
  `if (m_attacking)` check. `WorldSession::HandleAttackStopOpcode` (`Combat/CombatHandler.cpp:61`,
  `AttackStop(false,false,false,true)`) is the ONLY `clientInitiated = true` call site in the tree.
  `end_attack` and a new `end_attack_client_initiated` both delegate to
  `end_attack_inner(attacker, client_initiated)` (`world.rs:27804-27845`); the CMSG dispatch at
  `world.rs:15759` uses the client-initiated form, and all ~40 other call sites keep `end_attack`,
  matching upstream's defaulted `false`. Pinned by
  `a_server_initiated_attack_stop_cancels_the_players_attack_swing`, seen RED.
- `stop_auto_attack_on_finish`'s doc comment claimed the port deliberately sent this once. It now
  sends twice — exactly as upstream does, since `Spell::finish` sends its own after `AttackStop()`
  already did. Comment corrected rather than left to mislead.

## F6: SelectHostileTarget is event-driven only — no per-tick sweep, no CC/empty-threat evade, no unreachable-victim evade timer [severity: minor]
- C++: `Unit::SelectHostileTarget` (Unit.cpp:9015-9131) is driven from the creature AI tick, so it
  re-evaluates every beat. Three of its arms have no combat event to hang off: (a) Unit.cpp:9035-9045 —
  a creature that `!AI()->CanExecuteCombatAction()` (crowd-controlled) while
  `IsInCombat() && getThreatManager().isThreatListEmpty() && IsCrowdControlled() &&
  !AI()->GetCombatScriptStatus()` evades immediately; (b) Unit.cpp:9086-9101 — when the chosen victim
  is unreachable (`!GetMotionMaster()->GetCurrent()->IsReachable()`) it arms
  `GetCombatManager().StartEvadeTimer()` (and for a lone flying target beyond
  `CREATURE_Z_ATTACK_RANGE_MELEE` wipes its threat by −101 % and evades outright), clearing it with
  `StopEvade()` once reachable again; (c) the tail's `m_attackers` loop (Unit.cpp:9114-9123) re-runs
  each beat, so a victim that is still alive but has become unattackable (`CanAttack` false —
  immunity, faction flip) or inaccessible resets the mob.
- Rust: `creature_victim_lost` (`crates/world-core/src/world.rs`) implements the evade only on
  discrete events — the victim died (`resolve_combat`'s dead-victim branch, the death path), the
  victim feigned (`handle_feign_death`), or Sanctuary dropped it. There is no per-tick
  re-evaluation, no crowd-control + empty-threat-list arm (`rg 'crowd_controlled'
  crates/world-core/src` shows the CC checks are all threat/attack gates, none of them an evade),
  and no `StartEvadeTimer`/`StopEvade` analogue — the leash/pursuit window is distance-based, not
  reachability-based.
- Difference: a mob whose whole threat list becomes unattackable without anyone dying or feigning
  holds combat instead of resetting; a crowd-controlled mob with an empty threat list never evades;
  a mob whose victim stands somewhere it cannot path to chases forever rather than arming the evade
  timer.
- Reachability: narrower than F4's Feign Death case — the common resets (death, feign, leash, kite,
  Sanctuary) are all covered, so this is the residual tail, not the main path.
- Suggested fix: give `resolve_combat` a per-tick sweep over creatures holding a `melee.state` entry
  that re-runs the `creature_victim_lost` decision when the current victim fails `can_attack`, plus
  the CC + empty-threat-list arm and a reachability-driven evade timer.
- Provenance: found while auditing `combat__Unit_target_selection#F4` on 2026-08-03; that finding's
  ledger row scoped this out explicitly ("RESIDUAL for a future sweep, not this finding"), so it is
  filed here rather than left to disappear when F4 closes.

- Resolution (2026-08-04): **arm (b) lands; `#F6` closes.** All three arms are now ported — (a) the
  CC/empty-threat evade, (c) the unreachable-attacker branch (which had already landed; the Status
  line calling it blocked on `cargo sqlx prepare` was superseded), and now (b).
  **`IsReachable()` is derived, not stored.** `ChaseMovementGenerator::IsReachable` is
  `!i_targetReached || m_reachable`, so a leg IN FLIGHT is reachable by definition, and `m_reachable`
  goes false only where the creature could not move AND its own current position is out of combat
  reach. This port never launches a leg that ends short — `nav-query`'s `route` discards partial
  corridors and `route_to_path` HOLDs rather than walking a long straight line — so "could not move"
  is exactly "no spline in flight", and two clauses reproduce the whole C++ state machine with no
  new field on the generator.
  **b.1's refutation was right about the mechanism and wrong about the consequence, and that matters
  for where the test goes.** `IsReachablePositionToTarget` is indeed pure geometry — but applying it
  to "the endpoint you actually launch to" is DEAD CODE here, because every launched endpoint is
  within reach by construction. The verdict can only come from the HOLD case, i.e. upstream's other
  arm: the creature's OWN position (`TargetedMovementGenerator.cpp:286`).
  **b.2 is solved, and it looked structural only because two different mechanisms shared a name.**
  `ThreatState::suppressed` is unit-keyed and map-global because it models
  `HostileRefManager::HandleSuppressed` — a school-immune unit is suppressed on everyone's list at
  once. `ThreatManager::SetTargetSuppressed` is the opposite: one reference, one creature. Reusing
  the global set would have made one mob's unreachable victim invisible to every mob on the map. A
  separate `(creature, target)` set, one new `ThreatCandidate` field and one tier in `select_victim`
  is the whole of it; the existing set's nine accesses are untouched.
  **And it had to be a DEMOTION, not a filter.** The port models the map-global suppression by
  skipping the candidate outright, but upstream sorts on `hostileState` and `selectNextVictim` takes
  the first reference sorting HIGHER than the current victim. Filtering instead would leave a
  creature whose only listed enemy is unreachable standing victimless rather than keeping it as the
  last resort.
  **The `AttackStart`-seeding divergence does bite this arm.** `EvadeTimerExpired`'s
  `threatList.size() == 1` is translated `len() <= 1`, and that is exact rather than a loosening:
  upstream seeds the victim at engage via `EngageInCombatWith` → `AddThreat`, this port's
  `begin_attack` does not, so its table is a strictly smaller set and a creature upstream sees
  holding exactly the seed is seen here holding zero. A literal `== 1` would expire into a no-op for
  every script-engaged mob and every puller whose swings all missed — the same divergence that gated
  arm (a).
  **The `chase_movement_suppressed` gate is not optional.** Upstream returns from
  `ChaseMovementGenerator::Update` before `HandleTargetedMovement`, so `m_reachable` is untouched
  while a mob is crowd-controlled. Without the gate every stunned or feared mob would read as
  unreachable and reset itself ten seconds later — a catastrophic live regression.
  Two more dead-code traps avoided and recorded: gating on tile residency via `LosView::height_at`
  would suppress the true positives (it answers `None` both for a missing tile and for the ledge the
  arm exists to catch), and the nav guard is `nav.is_some()` — upstream's `!m_navMesh` fail-open —
  and nothing finer. An unstreamed tile is absorbed by the window itself: the chase re-polls every
  250 ms and each poll warms the path, so ~40 load attempts must all fail before anything resets.
  Constants by number: `StartEvadeTimer` 10000 ms (`CombatManager.h:46`),
  `CREATURE_Z_ATTACK_RANGE_MELEE` 3 (`Creature.h:520`), `modifyThreatPercent(-101)` → 0.
  Pinned by `an_unreachable_victim_arms_the_evade_timer_and_then_resets_the_mob`. **The
  `with_los_occluders` seam is load-bearing**: `TestMap::new()` leaves `nav: None` and the sweep
  short-circuits on exactly that, so without it the test would be vacuous in the most literal way.
  The geometry (victim 25 yd out) is chosen so the leg exceeds `SHORT_LEG` and HOLDs while staying
  inside the leash radius, so neither confound fires. Mutation-checked: never arming the timer fails
  it, and treating a HOLD as reachable fails it. Workspace 4,140 passing.
  **NOT LIVE-VERIFIED, and this is a surface that wants eyes**: it can reset a mob mid-fight.
  Named residual, filed rather than silently omitted as `#F8`: `IsInEvadeMode()`'s damage immunity
  is not ported.

## F7: `IsMoving()` is split across two stores and no reader took the union [severity: major]
Filed and FIXED 2026-08-04 by a sweep for the "two paths compute the same quantity" shape, not by an
audit of this unit.
- C++: one `m_movementInfo`. `Unit::IsMoving` (`Unit.h:1803`) and `Unit::IsWalking` (`:1807`) both
  read its movement flags, so every consumer gets the same answer for a client-driven player and a
  server-driven creature alike. `Unit::CanReachWithMeleeAttack` (`Unit.cpp:791`) adds `MELEE_LEEWAY`
  when `IsMoving() && !IsWalking()` holds for BOTH parties.
- Rust: movement lives in two disjoint stores — `motion_state` (`arrivals`/`masters`/`walks_chase`,
  written by the generators) and `player_moving`/`player_walking` (written per movement packet) — and
  `unit_moving_not_walking` read only the first. **A human client-driven player never has a
  `MotionMaster`**; the only insertion sites are the flee/confuse/chase/move-to generators. So the
  predicate answered `false` for every human.
- Difference: `MELEE_LEEWAY` is `8.0/3.0` = **2.667 yd against a 5.0 yd `ATTACK_DISTANCE` floor —
  better than half the melee window** — and it never applied to a player's swing. A player meleeing
  while both parties run got `SWING_ERROR_NOT_IN_RANGE` where upstream lands the hit.
- Reachability, measured: **19,116 of 21,813 characters** have no `ai_playerbot_random_bots` row,
  i.e. are client-driven when logged in. Every melee swing they make is on this path
  (`resolve_combat`).
- Resolution: FIXED — `unit_moving_not_walking` is now the union of both stores, which is what
  upstream's single `m_movementInfo` gives for free. Pinned by
  `a_running_player_counts_as_moving_for_the_melee_leeway`, which asserts the client half (a running
  player counts, a walking one does not) AND that the server half still answers, so the union cannot
  regress into replacing one store with the other. Mutation-checked: reverting to the server-only
  read fails exactly one of world-core's 1,644 tests. 4122 workspace tests, clippy clean.
- **Three narrower readers of the same quantity are left as they are and are worth their own pass**,
  because each reads only ONE store and none is on the melee path: `MapData::unit_is_moving`
  (`world/map_data_reads.rs`, server store only) and the playerbot brain's `leader_moving` /
  snare-the-fleeing-target / `move style wait` readers, which see every human as motionless. The
  UnitCondition `is_moving` arm is hardcoded `false`.

## F8: a creature inside its evade window is still damageable [severity: minor]
Filed 2026-08-04 while landing `#F6` arm (b), whose timer this rides on.
- C++: upstream's evade timer does more than schedule a reset — `CombatManager::IsInEvadeMode()`
  makes the creature untouchable while it runs, consulted from `Unit::DealDamageMods`
  (`Unit.cpp:865`), `DealSpellDamage` (`:1868`), `SendAttackStateUpdate` (`:2179`) and
  `RollMeleeOutcomeAgainst`, which returns `MELEE_HIT_EVADE`.
- Rust: `melee.evade_timer` exists now and schedules the reset, but no damage path reads it, so a
  creature inside its 10 s window takes damage normally and its swings resolve normally.
- Difference: a player who has kited a mob somewhere it cannot follow can keep damaging it for the
  full window, where upstream shows `EVADE` on every swing. It is a small window and only opens on a
  mob that is already stuck, which is why it is minor rather than major — but it is the visible half
  of the mechanic, and the timer that gates it is now in place, so the cost is one predicate and its
  readers.
- Reachability: bounded by how often a mob is stuck at all, which this port cannot measure from
  stored data — stated as unmeasured rather than guessed.
- Suggested fix: a `MapState::is_in_evade_mode(creature)` over `melee.evade_timer` (present ⇒ true,
  matching `CombatManager::IsInEvadeMode`), read by the four damage/swing sites above. Note
  `IsEvadeRegen()` is a DIFFERENT predicate (`m_evadeTimer > 0 && <= 5000`) and gates the
  out-of-combat regen arm, not damage — do not conflate them.
- Owner slice: `crates/world-core/src/world.rs`.

- Resolution (2026-08-04): ported, all four consumers. `MapState::is_in_evade_mode` is
  `CombatManager::IsInEvadeMode()` over the `melee.evade_timer` that `#F6` arm (b) added, and it now
  gates: `DealDamageMods` (the whole hit is returned as absorb and none dealt),
  `RollMeleeOutcomeAgainst` (a new `MeleeOutcome::Evade` short-circuits the hit table before a die is
  thrown), `MagicSpellHitResult` (`SpellMissInfo::Evade`, ahead of the immunity checks as upstream
  has it), and the attack-state wire block, which now carries `VICTIMSTATE_EVADES` so the client
  renders the floating "Evade" rather than a silent nothing.
  Constants by number: `VICTIMSTATE_EVADES` **6** (`Unit.h:169`), `PROC_EX_EVADE` **0x80**
  (`SpellMgr.h:1721`), `HITINFO_MISS | HITINFO_SWINGNOHITSOUND` **0x10 | 0x00080000**
  (`Unit.h:181/:191`). Adding the `MeleeOutcome` variant cost three call sites, not the ripple its
  42 references suggested.
  **This also closes `DELTA_new_content_aqu_hint_scourge#F7`'s standing residual.** That finding
  ported two of `DealDamageMods`' three arms and recorded the third as having no port analogue —
  which was true, and stopped being true when arm (b) landed the timer. The stale comment at the
  call site saying so is replaced rather than left to mislead the next reader.
  Upstream's predicate is `m_evadeTimer > 0 || m_evadeState`; only the timer half exists here,
  because the port models the running-home phase with `melee.evading` plus the leash walk and
  `evading` is a transient re-entrancy guard rather than a persistent state — folding it in would
  make the flag flicker instead of latch. Noted at the predicate, along with the warning that
  `IsEvadeRegen()` is a DIFFERENT test (`> 0 && <= 5000`) that gates regen, not damage.
  Pinned by `a_creature_inside_its_evade_window_takes_nothing`, which first asserts the mob DOES take
  damage outside the window so the test cannot pass by some unrelated refusal. Mutation-checked:
  dropping the arm from the damage gate fails it. Workspace 4,142 passing.
  **NOT LIVE-VERIFIED** — the observable is "Evade" floating over a mob you have kited somewhere it
  cannot follow.

# Acknowledged divergences
- Architecture translation (intentional, matches the Combat partial-port note and ADR-style
  service model): `CombatManager` (per-unit object with `m_combatTimer`, `m_evadeTimer`,
  `m_evadeState`, `m_combatTick`, `m_lastRefreshPos`) is collapsed into the map-owned
  `Task::combat` map plus per-attacker `LeashState` (world.rs:157-181). The creature leash/pursuit
  window — `pursuit_ms` from `creature_template.pursuit` (15000 DB-wide), `LEASH_RADIUS` 30 yd,
  refresh-on-damage, hard `creature_template.leash` cap, the >150 yd kite→respawn — is faithful to
  CombatManager::Update + TriggerCombatTimer. The 1200 ms `COMBAT_MANAGER_TICK` cadence is folded
  into the per-tick resolve loop (no separate accumulator); behavior-preserving for leashing.
- `begin_attack` IsAlive/GM gates (world.rs:16191-16200) faithfully stand in for the
  Unit::Attack/AttackStart life and `Player::IsGameMaster` attackability checks.
- The IsNonCombatSpell interrupt-on-combat gate is present on the *cast* side (world.rs:14125,
  `SPELL_ATTR_NOT_IN_COMBAT` 0x1000_0000) rather than as an interrupt fired from SetInCombatState;
  same observable (a non-combat spell cannot proceed in combat).
- UNIT_FLAG_IN_COMBAT = 0x0008_0000 and UNIT_FLAG_PET_IN_COMBAT = 0x0000_0800 verified against
  Unit.h:485/:501; the one place the bit is used (triage.rs) has the correct value.
- Creature regen / wander / advance all correctly gate on `combat.contains_key` (world.rs:13573,
  evade snap-to-full :22414).

# Deferred (tracked)
None of F1–F5 appear under a "Missing — owners" entry in the Combat partial-port note; they are
faithfulness gaps in the implemented combat-state surface, not items KNOWN already defers.

# Ledger & tag discrepancies
- The Combat partial-port note (KNOWN) frames the shipped combat-state work as "UNIT_FLAG_IN_COMBAT
  set on aggro, cleared after the OOC timer." Reality: the flag is NEVER set on aggro (F2) and
  there is NO player OOC timer (F1). The ledger overstates the implemented surface; these two
  belong on its "Missing — owners" list (in-combat flag replication; player OOC timer) so the
  partial scope is accurate.
- No provenance tag points at `SelectHostileTarget`, `SetInCombatState`, `ClearInCombat`, or
  `AttackStop` anywhere in the tree (rg over `upstream:.*<symbol>` returns only CombatManager
  leash tags). The combat-state translation is real but untagged; the only combat-lifecycle
  upstream tags are the leash ones at world.rs:157/:165/:13910/:16207. RUST_HINT pointed at
  combat.rs, but combat.rs holds the *damage* math — the entire combat-state lifecycle lives in
  world.rs.

# Out of scope
- Eluna OnPlayerEnterCombat/OnPlayerLeaveCombat hooks (Unit.cpp:8299-8304/:8329-8334) — Do-NOT-port
  (Eluna).
- PvP-flag / contested-flag pulsing inside SetInCombatWithAggressor/Assisted/Victim
  (Unit.cpp:8069-8171) — the full PvP timer subsystem is a separate area; only its combat-timer
  side effect (the 5000 ms branch) is noted under F1.

# Coverage
- C++ symbols in slice: SelectHostileTarget, SetInCombatWith, SetInCombatWithAggressor/Assisted/
  Victim, SetInCombatState, SetInDummyCombatState, ClearInCombat, HandleExitCombat,
  EngageInCombatWith(Aggressor), AttackStop, CombatStop, IsInCombat, CombatManager::Update /
  TriggerCombatTimer / OnCombatStart / StopCombatTimer, UNIT_FLAG_IN_COMBAT/PET_IN_COMBAT (15
  symbols). Mapped via behavior to: begin_attack/end_attack/evade/resolve_combat/select_threat_
  targets/regen+taxi in-combat predicate. Faithful: creature leash/pursuit/evade. Diverging:
  player OOC timer (F1), wire in-combat flag (F2), pet→owner propagation (F3), empty-list evade
  (F4), player swing-cancel (F5).
- Delegated (wow_srp/gtker): none — combat-state is hand-rolled; SMSG_ATTACKSTART/SMSG_ATTACKSTOP
  go through update::attack_start/attack_stop (typed crate), not under this slice's audit.
- Tests run: none — no combat-state lifecycle tests exist (rg for leash/evade/in_combat/pursuit
  test fns is empty); TEST_CMD not run (read-only, no Rust change to validate).
- Status 2026-08-03: **PARTIAL — arm (a) landed, (b) and (c) deliberately not, and this finding's own
  premise is wrong.** "SelectHostileTarget is event-driven only — no per-tick sweep" is false:
  `resolve_combat` already sweeps `melee.state` every 500 ms. Only the three arms were missing.
- **(a) CC + empty-threat evade: DONE.** `sweep_crowd_controlled_evades` (`world.rs`).
  **Measured per-tick cost, in the worst realistic case** (nothing crowd-controlled, so every entry
  pays the filter's first term): **1.28 us at 100 concurrent fights, 6.59 us at 500, 27.6 us at
  2000** — about 14 ns per engaged fight, 0.006% of the 500 ms tick at 2000. That matters because the
  single-threaded per-map tick is this project's known scaling ceiling.
- **The divergence that gated (a), and it is worth knowing before touching threat anywhere:** upstream
  `AttackStart` → `EngageInCombatWith` → `AddThreat(enemy)` (`Unit.cpp:8310`) seeds a threat entry at
  engage; this port's `begin_attack` does **not** — `add_threat` is only reached from damage, heal or
  taunt. So the port's threat table is a strictly SMALLER set than upstream's threat list, and a
  literal `isThreatListEmpty()` translation would have evaded every script-engaged mob. Translated as
  "no threat entries AND no victim of its own", which is exact given that divergence. Porting
  `AddThreat` into `begin_attack` would reseat every threat table on a live server and belongs with
  `#F1`/`#F2` of this report.
- **(b) unreachable-victim evade timer: NOT done.** Needs `m_reachable` on the chase generator — the
  port's `ChaseGenerator` carries no reachability state and no `checkReachable` pathfinding step —
  plus `ThreatManager::SetTargetSuppressed` for `EvadeTimerExpired`. A wrong reachability predicate
  resets mobs mid-fight on a live server, so it is not something to approximate.
- **(c) the `m_attackers` tail: NOT done, and this finding describes it wrongly.** It reads it as "a
  victim that has become unattackable (`CanAttack` false) resets the mob". `CanAttack` in that loop
  applies to the **attackers**, and the loop is only reached when the threat manager yielded no victim
  at all — `updateOnlineStatus` (`ThreatManager.cpp:128`) keys online purely on `IsOfflineTarget`
  (feign), so an unattackable victim stays selectable. The real residue is `isInAccessablePlaceFor`,
  which needs `creature_template.inhabittype` — unported, and adding the column requires
  `cargo sqlx prepare`, which is banned in this repo. Live: 32 water-only and 16 air-only templates of
  10,384.
- Dead code woken by (a), and it has production history: the **`evade` <-> `group_evade` mutual
  recursion** that once caused a stack-overflow crash. `evade` (`world.rs:43627`) already carries the
  `melee.evading` re-entrancy guard, so the new caller is safe — but it newly reaches
  `fire_ai_event(EVADE)`, `on_evade` scripts, `map_script_on_creature_evade`, `LinkEvent::Evade`,
  `script_group_evade`, `AiTrigger::Reset` and the 150-yd kite-despawn for creatures that previously
  never evaded. Victims are deduplicated so two attackers on one CC'd mob run the reset once.
- Status 2026-08-03 (second pass): **arm (c) DONE, arm (b) still deferred and the reason is now
  sharper.** Both were re-examined rather than inherited.
- **(c) landed.** `is_in_accessible_place_for` ports `Unit::isInAccessablePlaceFor` (`Unit.cpp:4474`)
  verbatim, reading `creature_template.inhabittype` through a runtime `sqlx::query_as` — the blocker
  ("needs `cargo sqlx prepare`") had already dissolved when `RC-22` established that pattern. The map
  stores only the 1,485 templates that cannot both walk and swim; an absent key is ground+water. Live
  split of 10,384 templates: inhabittype 1 → 1,437, 2 → 32, 3 → 8,883, 4 → 16, 5 → 7, 7 → 9 — so the
  land arm bites for 48 templates and the water arm for 1,460.
- **A prerequisite bug had to be fixed first:** `end_attack_inner` never removed the attacker from its
  victim's attacker set, where upstream's `AttackStop` does `m_attacking->_removeAttacker(this)`
  (`Unit.cpp:6609`). `attacked_by` only ever grew, so the new guard would have suppressed evades
  forever. The control arm of the new test pins it.
- Measured cost: `has_engaged_attacker_in_reach` is 105/121/**167 ns** at 100/500/2000 concurrent
  fights and `_removeAttacker` 85/162/**313 ns**. **Steady-state per-tick cost is zero** — the sweep is
  untouched and the tail runs only on a lost-victim event. The pathological tick where all 2000 lose a
  victim at once costs 335 us, 0.067% of the 500 ms tick.
- **(b) still deferred, and the two blockers are structural rather than effort.**
  **(b.1) The port has no signal meaning "unreachable", and its nearest one means something upstream
  explicitly calls REACHABLE.** `IsReachablePositionToTarget` keys on `PathFinder`'s `PATHFIND_NOPATH`;
  the port's `route_to_path` returns `None` (HOLD) for "no route" AND for "a tile the query needs isn't
  resident" (`nav/backend_rust.rs:476`, documented fail-open). Upstream is the opposite —
  `PathFinder.cpp:165-174` treats a missing tile as `PATHFIND_NORMAL`, fully reachable. **Building the
  timer on the port's HOLD would reset mobs mid-fight whenever a nav tile merely had not streamed in.**
  **(b.2) `EvadeTimerExpired`'s second arm needs per-creature reference suppression this port cannot
  express.** `SetTargetSuppressed` suppresses ONE reference on ONE creature's threat manager; the
  port's `ThreatState::suppressed` is a `HashSet<ObjectGuid>` keyed on the unit, modelling
  `HostileRefManager::HandleSuppressed` and read that way by every creature's `select_threat_targets`.
  Reusing it would make one mob's unreachable victim unselectable by **every mob on the map**, and
  porting only the `size() == 1` arm would be the partial handler this repo bans.
- Status 2026-08-04: **blocker (b.1) is REFUTED — it misnames the mechanism, and the nav-level
  distinction it asks for is not needed.** `ChaseMovementGenerator::IsReachablePositionToTarget`
  (`TargetedMovementGenerator.cpp:679-705`) does **not** read `PathFinder` at all. Read in full, it is
  a pure geometric test: with `i_offset == 0` it compares the 2D squared delta from the candidate
  position to the target against `GetCombinedCombatReach(&target, true)` squared (exempting a falling
  target), plus a flying/Z arm gated on `CREATURE_Z_ATTACK_RANGE_MELEE`; with an offset it is a
  `DIST_CALC_COMBAT_REACH` distance against `i_offset`. `PATHFIND_NOPATH` appears one level up, in
  `DispatchSplineToPosition` (`:541-543`), where it only makes the dispatch FAIL — the decision that
  sets `m_reachable = false` is the geometric one, run either on the path's last point (`:553`, the
  `checkReachable` arm) or on the owner's own current position (`:286`) after a failed dispatch.
  So the question upstream actually asks is **"after doing my best to move, is my endpoint within
  combat reach of the target?"** — and that is answerable in this port from positions and
  `combined_combat_reach` (`world.rs:31482`) alone, with no change to `nav`.
  The fail-open equivalence falls out of the same reading rather than needing to be engineered: a
  missing tile gives upstream `PATHFIND_NORMAL | PATHFIND_NOT_USING_PATH` over a `BuildShortcut()`
  straight path (`PathFinder.cpp:169-174`), whose last point IS the requested contact point beside the
  target — so the geometric test passes and the creature is reachable. The port's `route_to_path`
  `None` → straight-leg fail-open lands the leg at the same contact point and therefore answers the
  same way. **The port never needs to distinguish HOLD from no-route**; it needs the predicate applied
  to the endpoint it actually launches to. This is only a correction of the blocker, not the work:
  (b) still wants `m_reachable` on `ChaseGenerator` (fed through `ChaseInput`, which is already the
  world-resolved-geometry seam), the 10 s `CombatManager::StartEvadeTimer`/`StopEvade`/
  `EvadeTimerExpired` machinery (`CombatManager.h:43-47` — the port has no `evade_timer` field at
  all, verified by grep), the `size() == 1` → `EnterEvadeMode` arm, and the
  `SelectHostileTarget` flying special case (`modifyThreatPercent(target, -101)`). **(b.2) stands as
  written** — the per-reference suppression is a second, `(creature, target)`-keyed set alongside the
  existing map-global `ThreatState::suppressed`, whose four readers/writers were re-confirmed at
  `threat_state.rs:565/598/657` and `world.rs:44626/44646/44819`.
- Named residual behind (c): a creature taking the new branch keeps its threat table and does not heal
  to full (both correct — upstream's `return false` does neither) and re-engages on the surviving
  attacker's next swing. If that attacker never acts again, nothing resets the mob, because the port
  has no creature-side out-of-combat timer (`CombatManager::Update`'s `HandleExitCombat`); only the
  player side was ported under `#F1`.
