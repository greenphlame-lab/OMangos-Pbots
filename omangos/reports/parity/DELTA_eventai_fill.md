---
area: ai (EventAI event/action fill, round R10)
slice: commit cc4f4325 — events 15/17/23/25/32/34/36 + actions 3/13/14/17/33/40/48/59/29/51; SUMMONED repeat-timer indices
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F5 resolved; F6/F7 filed 2026-08-03 — the AURA/MISSING_AURA disarm-on-aggro and the missing KILL/TARGET_CASTING arm of `GetRepeatTimers`)
checked: 2026-06-25
---

# Summary
The action fill (MORPH/THREAT_SINGLE/THREAT_ALL_PCT/SET_UNIT_FIELD/KILLED_MONSTER/SET_SHEATH/
CHANGE_MOVEMENT/SET_FACING/RANGED_MOVEMENT/PAUSE_WAYPOINTS) is param-faithful: every union field
index, the `resolve_ai_target` TARGET_T_* constants (0/1/5/6/11/14, verified against the header),
and the threat-percent / writable-field math match the C++ for the rows that actually exist in
`vanilla.creature_ai_scripts`. The hook-driven events SUMMONED_UNIT(17), SUMMONED_JUST_DIED(25) and
SPELLHIT_TARGET(34) fire correctly through `fire_ai_event_matching`. **But the four new
timer-executed events — FRIENDLY_IS_CC(15), AURA(23), SELECT_ATTACKING_TARGET(32) and
TARGET_NOT_REACHABLE(36) — are dead code: their per-event timer is never armed, so the `due` gate in
`ai_tick` is never satisfied and the condition bodies never run** (16 DB rows across these types,
including 11 TARGET_NOT_REACHABLE rows on dungeon/raid casters). Two smaller divergences: the
SUMMONED_* repeat cooldown reads the wrong param index, and FRIENDLY_IS_CC reads its radius from the
wrong param (would still misbehave once armed). SET_UNIT_FIELD is visual-only (no server-side field
persistence).

# Findings

## F1: Events FRIENDLY_IS_CC(15)/AURA(23)/SELECT_ATTACKING_TARGET(32)/TARGET_NOT_REACHABLE(36) never fire — timer never armed [severity: major]
- C++: `CreatureEventAI.cpp:1607-1618` (EnterCombat arms FRIENDLY_IS_CC + SELECT_ATTACKING_TARGET
  with `UpdateRepeatTimer(repeatMin,repeatMax)`), `:1932-1959` (`UpdateEventTimers`: AURA and the
  others are `IsTimerExecutedEvent` and are checked whenever `!holder.timer`; the holder's timer
  starts at 0 so they are eligible immediately; **TARGET_NOT_REACHABLE is special-cased at the top
  of the loop — `CheckAndReadyEventForExecution` runs every update with no timer gate at all**).
- Rust: condition bodies exist at `crates/world-core/src/world.rs:54105` (AURA), `:54119`
  (FRIENDLY_IS_CC), `:54145` (SELECT_ATTACKING_TARGET), `:54155` (TARGET_NOT_REACHABLE), but they sit
  behind the `due` gate `world.rs:53828-53837` (`timer.next_at.is_some_and(...)`). `AiState::arm`
  (`crates/world-core/src/ai.rs:598-669`) has **no match arm for event types 15/23/32/36**, and the
  hook firers (`fire_ai_event_matching`) are never called for them. So `next_at` stays `None`
  forever → `due` is always false → the arms are unreachable.
- Difference: every row of these four events is inert. Concretely: creature 11102/11447/16378 (11
  TARGET_NOT_REACHABLE rows, action `CAST 26229/22951/...`) never cast their "I can't reach you"
  nuke; the SELECT_ATTACKING_TARGET row on 14720 never picks a ranged victim; AURA row on 7726
  (spell 19030) never sets phase; the 3 FRIENDLY_IS_CC rows never react. In C++ all of these fire.
- Suggested fix: add arming for these to `AiState::arm` (FRIENDLY_IS_CC + SELECT_ATTACKING_TARGET on
  Aggro using params[2]/[3]; AURA on Reset/Aggro armed to `Some(now)` like MISSING_AURA), and route
  TARGET_NOT_REACHABLE through an always-checked path (mirror the C++ `continue` special case so it
  is evaluated each tick independent of `next_at`). Do not apply.
- Resolution: FIXED — none of the four had a match arm in `AiState::arm`, so `timer.next_at` stayed `None` and the `due` gate never opened. `AiState::arm` in `crates/world-core/src/ai.rs` now arms `event::FRIENDLY_IS_CC | event::SELECT_ATTACKING_TARGET | event::TARGET_NOT_REACHABLE` on `AiTrigger::Aggro` and `event::AURA` on `AiTrigger::Reset` to `timer.next_at = Some(now); timer.spent = false;`, with mirror-image disarm arms on the opposite trigger. The condition bodies in the per-event match of `MapState::ai_tick` (`crates/world-core/src/world.rs`, arms `ai::event::AURA` / `FRIENDLY_IS_CC` / `SELECT_ATTACKING_TARGET` / `TARGET_NOT_REACHABLE`) are consequently reachable and carry the self-gates `CreatureEventAI::CheckEvent` applies (`if (!m_creature->IsInCombat()) return false` for FRIENDLY_IS_CC at CreatureEventAI.cpp:392-395; the victim/combat-movement guards for TARGET_NOT_REACHABLE; the stack-amount test for AURA at :472-478). Upstream's TARGET_NOT_REACHABLE special case — `CheckAndReadyEventForExecution(*i); continue;` ahead of the timer decrement in `UpdateEventTimers` (CreatureEventAI.cpp:1934-1939) — is modelled as arm-to-`Some(now)`-and-stay-eligible-until-fired, the idiom MISSING_AURA already used. The report's Rust line numbers (54105/54119/54145/54155, ai.rs:598-669) are stale; located by symbol 2026-08-03. No named test pins the arming. Residual filed as F6: AURA is disarmed on `AiTrigger::Aggro`, so it still cannot fire in combat, where upstream's `IsTimerExecutedEvent` list checks it every update regardless of combat.

## F2: SUMMONED_UNIT(17)/SUMMONED_JUST_DIED(25) repeat cooldown reads params[2]/[3] instead of params[1]/[2] [severity: minor]
- C++: `CreatureEventAI.cpp:557-570` (`GetRepeatTimers`) — for `EVENT_T_SUMMONED_UNIT` /
  `EVENT_T_SUMMONED_JUST_DIED` / `..._DESPAWN` the repeat window is `raw.params[1]`/`raw.params[2]`
  (event_param2 / event_param3), *not* the default params[2]/[3]. Union: `summoned{creatureId,
  repeatMin, repeatMax}` (CreatureEventAI.h:722-730).
- Rust: `crates/world-core/src/ai.rs:673-683` (`AiState::fired`) always uses `event.params[2]` /
  `event.params[3]` for the repeat reschedule, with no special case for the summoned event family.
- Difference: SUMMONED_JUST_DIED rows are `EFLAG_REPEATABLE` (creature 4852: params [3560,3000,5000,0];
  5650: [8179,8000,10000,0]). C++ re-arms the cooldown to `urand(3000,5000)` / `urand(8000,10000)`.
  Rust re-arms to `range_ms(params[2]=5000, params[3]=0)` → a fixed 5000ms (resp. 10000ms) — wrong
  range and no randomization, so the event re-triggers less often than upstream. The first firing is
  correct (timer starts unarmed → due); only the post-fire cooldown diverges. Affects 4 rows.
- Suggested fix: make `fired` (and any GetRepeatTimers analogue) select params[1]/[2] for event
  types SUMMONED_UNIT/SUMMONED_JUST_DIED/SUMMONED_JUST_DESPAWN. Do not apply.
- Resolution: FIXED — `AiState::fired` in `crates/world-core/src/ai.rs` now selects the repeat window per event type: `let (min, max) = match event.event_type { event::SUMMONED_UNIT | event::SUMMONED_JUST_DIED => (event.params[1], event.params[2]), _ => (event.params[2], event.params[3]) };` then `timer.next_at = Some(now + range_ms(min, max, rng))` — matching the "1st and 2nd index" arm of `GetRepeatTimers` (CreatureEventAI.cpp:564-567) and the `summoned { creatureId, repeatMin, repeatMax }` union (CreatureEventAI.h:59, 722-730). SUMMONED_JUST_DESPAWN(26) is absent because the port carries no `event::` constant for it at all (a confirmed 0-row data block); if it is ever ported its constant must join this arm. Live DB check 2026-08-03: `vanilla.creature_ai_scripts` holds 4 event-25 rows (all `EFLAG_REPEATABLE`) and 1 event-17 row. `one_shot_events_spend_and_repeatable_reschedule` (`cargo nextest run -p world-core` green 2026-08-03) exercises only the default arm, not the summoned one. NOTE: `GetRepeatTimers`'s OTHER special arm — `EVENT_T_KILL` and `EVENT_T_TARGET_CASTING` at `raw.params[0]`/`[1]` (CreatureEventAI.cpp:562-563) — is still missing from this same `match`, and is filed as F7.

## F3: FRIENDLY_IS_CC reads radius from param1 (dispelType) instead of param2; missing self-in-combat gate [severity: minor]
- C++: union `friendly_is_cc{dispelType /*param1*/, radius /*param2*/, repeatMin, repeatMax}`
  (CreatureEventAI.h:705-712); `CheckEvent` requires **self** in combat
  (`CreatureEventAI.cpp:392-405`: `if (!m_creature->IsInCombat()) return false`) then scans friends
  within `radius` regardless of the friend's combat state.
- Rust: `world.rs:54119-54143` — `let radius = to_f32_count(event.params[0]...)` reads param1
  (`dispelType`), and gates each candidate on `self.combat.contains_key(&friend.guid)` (the **friend**
  in combat), with no check that the creature itself is in combat.
- Difference: real rows have `dispelType` in param1 (creature 12339: param1=0,param2=15; 9450:
  0,30; 14825: 1,15). So Rust computes radius=0 (or 1) instead of 15/30 — even once F1 is fixed the
  scan finds nobody. The combat-gate polarity is also inverted (requires the friend, not self, to be
  fighting). Compounds with F1 (currently moot because the event never fires).
- Suggested fix: read radius from `params[1]`; gate on the creature's own combat state, not the
  friend's. Do not apply.
- Resolution: FIXED, both halves. The radius now reads param2 — `let radius = to_f32_count(event.params[1].unsigned_abs() as usize);` in the `ai::event::FRIENDLY_IS_CC` arm of `crates/world-core/src/world.rs` — matching the `friendly_is_cc { dispelType /* p1, commented "unused ?" */, radius /* p2 */, repeatMin, repeatMax }` union (CreatureEventAI.h:705-712) and `DoFindFriendlyEligibleDispel((float)event.friendly_is_cc.radius)` (CreatureEventAI.cpp:397). The inverted combat gate is corrected too: the scan is wrapped in `in_combat.then(|| …)` where `in_combat` is the CREATURE's own melee state, and the friend candidate is filtered on alive + radius + `self.cc_or_immobilized(friend.guid)` with no friend-combat requirement — matching `if (!m_creature->IsInCombat()) return false;` followed by an unfiltered friend scan (CreatureEventAI.cpp:392-405). An in-code comment now spells the union out. Live rows re-measured 2026-08-03: creature 12339 (p1=0, p2=15), 9450 (0, 30), 14825 (1, 15) — all three would still have scanned a 0/1-yard radius before the fix. No named test pins it.

## F4: SET_UNIT_FIELD(17) is visual-only — the field is broadcast, not persisted server-side [severity: minor]
- C++: `CreatureEventAI.cpp:873-886` — `target->SetUInt32Value(field, value)` writes the field into
  the unit's value array (server state) and rides it out on the update mask.
- Rust: `world.rs:54174-54186` resolves the target and calls
  `broadcast_raw_near(target, &[(index, value)])`. `broadcast_raw_near` (`world.rs:38240-38249`)
  only sends a transient `values_update` packet to currently-nearby players; it does not mutate the
  entity, so the server keeps the old value and players entering range afterward get the original.
- Difference: 5 rows. Most set `UNIT_NPC_FLAGS`(147) to 0/3 on SELF — server-side gossip/questgiver
  logic still sees the pre-event flags, and the visual reverts for late arrivals. Power(23)/field
  37 likewise do not stick. Param mapping itself (field=p1, value=p2, target=p3, writable bounds
  `[OBJECT_END=6, UNIT_END=188)`) is correct.
- Suggested fix: route SET_UNIT_FIELD through whatever owns the creature's value array so the write
  persists, then broadcast. Do not apply.
- Resolution: FIXED — `persist_ai_unit_field(target, index, value)` before the broadcast, so the field
  is server-side state rather than visual-only.
  Indices verified BY NUMBER off `Entities/UpdateFields.h`: `UNIT_FIELD_POWER1` = `0x11 + OBJECT_END` =
  23, `UNIT_VIRTUAL_ITEM_SLOT_DISPLAY` = `0x1F + 6` = 37 (the finding's unnamed third field), and
  `UNIT_NPC_FLAGS` = `0x8D + 6` = 147. All three the DB rows use are modelled.
  The reference's flat `m_uint32Values` is a per-index dispatch here (ADR 0001), so any OTHER writable
  index still rides the broadcast plus a one-shot warn (`Simulation.unpersisted_unit_fields`) — a new
  row cannot land silently.
  RED via mutation: `left: 0 / right: 3`, the NPC flags never reaching the creature.

## F5: the dbscript `TEMP_SPAWN_CREATURE` step always passes `ooc_only`, so 184 rows despawn on arrival [severity: major]
Filed 2026-08-02 while surveying `entities__WorldObject_summon#F6`, and FIXED in the same commit.
Recorded because it is a distinct, measured, high-reachability defect that no finding covered.
- C++: `ScriptMgr.cpp:2041` picks the spawn type as
  `despawnDelay ? TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN : TEMPSPAWN_DEAD_DESPAWN` — i.e. the
  out-of-combat TIMED behaviour applies only when a despawn delay was actually given.
- Rust: the command-10 arm passed `ooc_only = true` unconditionally.
- Difference: with `datalong2 = 0` that yields `temp_summon_expiry(now, true, 0, ZERO) == Some(now)` —
  **due on arrival**. `tick_temp_summons` reaps the summon on the first tick it is not in melee, so the
  creature is effectively never seen.
- Reachability, measured against `ClassicDB_1_12_1_z2815`: **184 of 758 command-10 rows carry
  `datalong2 = 0`** — 146 in `dbscripts_on_relay`, 21 in `on_creature_movement`, 13 in `on_event`.
- Resolution: FIXED — `dbscript_spawn_is_ooc_timed(step.datalong[1])`, a named helper carrying the
  upstream ternary. Touches no loot, adds no type enum, and is not a partial matrix. Test is a labelled
  PIN (the state is moved into the off-task load and is not harness-observable), mutation-checked:
  forcing the helper to `true` fails it with `left: Some(Instant{..}) / right: None`.

## F6: `EVENT_T_AURA`(23) is disarmed on aggro, so it cannot fire in combat [severity: minor]
Filed 2026-08-03 while verifying F1's fix. F1's defect (the timer was never armed at all) is genuinely closed; this is the residue of HOW it was armed.
- C++: `EVENT_T_AURA` is in `CreatureEventAI::IsTimerExecutedEvent` (CreatureEventAI.cpp:182), so `UpdateEventTimers` checks it on EVERY update pass where `holder.enabled && !holder.timer`, in combat or out (CreatureEventAI.cpp:1943-1959). Its `CheckEvent` arm has NO combat gate whatsoever — `SpellAuraHolder* auraHolder = m_creature->GetSpellAuraHolder(event.buffed.spellId); if (!auraHolder || auraHolder->GetStackAmount() < event.buffed.amount) return false;` (CreatureEventAI.cpp:472-478). Neither `EnterCombat` (:1595-1621) nor anything else disables it.
- Rust: `AiState::arm` in `crates/world-core/src/ai.rs` arms `event::AURA` only on `AiTrigger::Reset` and explicitly sets `timer.next_at = None` for it on `AiTrigger::Aggro`, so the `due` gate can never open while the creature is fighting. `event::MISSING_AURA`(27) sits in the same two arms and has the same (pre-existing) problem — upstream's `EVENT_T_MISSING_AURA` (CreatureEventAI.cpp:184, :489-495) is likewise combat-agnostic.
- Difference, on live data: creature 7726 Grimtotem Naturalist (`vanilla.creature_ai_scripts` ids 772601-772609) is driven entirely by this pair — row 772603 casts Bear Form 19030 on MISSING_AURA, 772604 sets **Phase 2** on AURA(19030), and 772602 sets Phase 1 back on MISSING_AURA. Rows 772607/772608 (Demoralizing Roar 15727, Maul 12161) carry `event_inverse_phase_mask = 3`, so they only run in phase 2. Upstream re-evaluates the phase every update mid-fight — including row 772609's "Remove Bear Form and Flee at 15% HP", after which MISSING_AURA drops it back to phase 1. In the port both events are dead from the moment it aggroes, so the phase is frozen at whatever it was on pull and the creature can be stuck casting bear-form abilities out of bear form (or never entering phase 2 if it was pulled un-buffed).
- Reachability: 1 AURA row (creature 7726) and the `EVENT_T_MISSING_AURA` rows sharing the arm; `vanilla.creature_ai_scripts` measured 2026-08-03.
- Suggested fix: model the `IsTimerExecutedEvent` semantics for the combat-agnostic events rather than the Aggro/Reset arming pair — arm AURA and MISSING_AURA once (`AiTrigger::Spawned`, like TIMER_GENERIC) and leave them eligible across both triggers, letting the empty `CheckEvent` body be the only gate. Fixing AURA without MISSING_AURA would leave 7726 half-driven, so both belong in one change.
- Owner slice: `crates/world-core/src/ai.rs`.
- Resolution: fixed. `AiState::arm` (`crates/world-core/src/ai.rs:697,729`) no longer disarms
  `EVENT_T_AURA`(23) and `EVENT_T_MISSING_AURA`(27) on aggro, so they can fire in combat — which is
  the only time they are meant to. Premise confirmed against `CreatureEventAI::CheckEvent` `:469-475`
  and `:486-492`: both are pure `GetSpellAuraHolder`/stack tests with no combat gate, and
  `EnterCombat` never disables them.
- **The finding undercounted.** It said "the rows sharing the arm"; the real figure, measured against
  `vanilla.creature_ai_scripts`, is **122 rows across 119 creatures** — AURA(23) exactly 1
  (creature 7726), MISSING_AURA(27) the other 121.
- Dead code woken, and this one is a genuine wake rather than a suppression — 122 rows that have never
  once fired in combat now do. Action mix: **117 × `ACTION_T_CAST`**, **4 × `SET_PHASE`**,
  **1 × `SET_RANGED_MODE`**; all three handlers exist, so nothing lands on a debug skip. The 117 are
  self-buff recasts (Lightning Shield 12550/20545/19514/25020/15507, Frost Armor 12544) that now
  re-apply mid-combat when dispelled or expired — AV mine explorers, Frostwolf Shaman, Spitelash
  Witch, Lord Lakmaeran, Hoary Templar.
  **The second-order wake is the hazard worth watching:** creature **7726** now flips phase mid-fight
  for the first time, which arms rows 772607/772608 (Demoralizing Roar 15727, Maul 12161,
  `event_inverse_phase_mask = 3`) — two casts that have never executed in this port. **Mor Grayhoof
  (16080)** gets the same on two phase-reset rows.
  Rows 772602-772604 carry `RepeatMin/Max = 0`, so they re-evaluate every AI tick; that is upstream's
  behaviour too (`UpdateRepeatTimer(0,0)` → `timer = 0`) and was left alone.
- RED: `own_aura_events_stay_armed_through_combat` — *"AURA stays eligible in combat"*,
  `left: None, right: Some(..)`.
- Deliberately NOT widened: upstream's `EnterCombat` re-arms `FRIENDLY_HP`, `FRIENDLY_IS_CC`,
  `FRIENDLY_MISSING_BUFF` and `SELECT_ATTACKING_TARGET` with their repeat window rather than
  disarming them. That is a separate divergence on the same line and is filed as `#F8` rather than
  folded in.

## F7: `GetRepeatTimers`' KILL(5) / TARGET_CASTING(13) arm is missing, so 59 repeatable rows re-arm to ~0 ms [severity: major]
Filed 2026-08-03 while verifying F2's fix. F2 added the SUMMONED arm to the very `match` this is missing from.
- C++: `GetRepeatTimers` (CreatureEventAI.cpp:557-570) has THREE arms, not two — `// 0th and 1st index / case EVENT_T_KILL: case EVENT_T_TARGET_CASTING: repeatMin = holder.event.raw.params[0]; repeatMax = holder.event.raw.params[1]; return;` comes before the summoned arm and the default. The unions agree: `kill { repeatMin, repeatMax, playerOnly }` (CreatureEventAI.h:646-652, header comment `EVENT_T_KILL = 5, // RepeatMin, RepeatMax, PlayerOnly (1)`) and `target_casting { repeatMin, repeatMax }` (CreatureEventAI.h:690-695, `EVENT_T_TARGET_CASTING = 13, // RepeatMin, RepeatMax`).
- Rust: `AiState::fired` in `crates/world-core/src/ai.rs` matches only `event::SUMMONED_UNIT | event::SUMMONED_JUST_DIED => (event.params[1], event.params[2])` and sends everything else — KILL and TARGET_CASTING included — to `_ => (event.params[2], event.params[3])`.
- Difference: for these two event types params[2]/[3] are `playerOnly`/unused and unused/unused, so `range_ms` is handed near-zero bounds and `timer.next_at = Some(now + ~0)` — the event becomes due again on the very next AI tick instead of after its authored cooldown. Measured against the live DB 2026-08-03: `vanilla.creature_ai_scripts` has **44 repeatable TARGET_CASTING rows** (the largest group is `params = [8000, 12000, 0, 0]`, 7 rows; also `[11000,15000,0,0]` ×6, `[13000,18000,0,0]` ×4, `[15000,20000,0,0]` ×3, `[6000,10000,0,0]` ×3 …) and **15 repeatable KILL rows** (`[5000,5000,1,0]` ×5, `[0,0,1,0]` ×5, `[5000,5000,0,0]` ×2, `[10000,10000,1,0]`, `[120000,120000,1,0]`, `[0,0,0,0]`). Concretely: a creature whose TARGET_CASTING row is an interrupt (Kick / Counterspell-shaped) re-runs its action every tick for as long as the victim is casting, where upstream fires it once per `urand(8000, 12000)` ms.
- Related, same function: the port arms KILL and TARGET_CASTING to `Some(now)` on `AiTrigger::Aggro` (immediately eligible), where upstream's `ResetEvent` — `IsTimerBasedEvent` includes both (CreatureEventAI.cpp:220, :225) — sets `UpdateRepeatTimer(repeatMin, repeatMax)`, i.e. an initial delay drawn from the same params[0]/[1] window.
- Suggested fix: add `event::KILL | event::TARGET_CASTING => (event.params[0], event.params[1])` to the `match event.event_type` in `AiState::fired`, and give the same pair the same window in `AiState::arm` instead of `Some(now)`.
- Owner slice: `crates/world-core/src/ai.rs`.
- Resolution: fixed. `AiState::fired` (`crates/world-core/src/ai.rs:751`) now reads KILL(5) and
  TARGET_CASTING(13) repeat windows from `params[0]/params[1]`, which is where their unions put them
  (`CreatureEventAI.h:645-651` `kill { repeatMin, repeatMax, playerOnly }` and `:688-692`
  `target_casting { repeatMin, repeatMax }`), instead of falling to the generic
  `_ => (params[2], params[3])` arm. upstream: `CreatureEventAI::GetRepeatTimers` `:561-563`.
- The bug in one line: a live `KILL [5000, 5000, 1, 0]` row re-armed **+1 ms instead of +5 s**,
  because `playerOnly = 1` was being read as the repeat minimum.
- Live count re-derived against `vanilla.creature_ai_scripts`, and it confirms the filed 59: KILL
  15 of 21 repeatable rows, TARGET_CASTING 44 of 48. Two TARGET_CASTING rows carry
  `[20000, 30000, 22000, 24000]` — upstream reads 20-30 s and **ignores** the 22-24 s pair; replicated
  rather than reconciled. Five `KILL [0,0,1,0]` rows and one `[0,0,0,0]` genuinely re-arm to 0 ms
  upstream too, and were left bug-for-bug.
- Resolution: neither is an upstream bug, so no code changed. `target_casting` and `kill` have no
  third or fourth field in their unions, so the `22000, 24000` pair is stray row data no reader was
  ever meant to see; and a `[0, 0]` repeat window re-arms at once because that is what those rows
  author, on both cores.
- **The finding's "Related" clause DOES NOT HOLD and was not acted on.** It claimed upstream's aggro
  arms these via `UpdateRepeatTimer(repeatMin, repeatMax)`. `ResetEvent` is called only from
  `ProcessEvent` (`:610`, `:657`) — after firing, never on aggro — and `EnterCombat` (`:1592-1622`)
  falls to `default: break` for both types, leaving them at the `timer = 0` `Reset()` set. The port's
  `Some(now)` on aggro is therefore already correct; changing it would have INTRODUCED a divergence.
- RED: `kill_and_target_casting_repeat_from_the_first_two_params` — *"KILL repeats on
  RepeatMin/RepeatMax, not on playerOnly"*. Re-verified independently by mutation: deleting the
  `event::KILL | event::TARGET_CASTING` arm fails that test alone.
- Wakes nothing; it stops 44 TARGET_CASTING interrupts re-running every tick.

## F8: `EnterCombat` disarms four friendly/target events upstream re-arms with their repeat window [severity: minor]
Filed 2026-08-03 while fixing `#F6`. Same line of code, different divergence — kept separate so `#F6`'s
red set stays readable.
- C++: `CreatureEventAI::EnterCombat` (`:1592-1622`) re-arms `EVENT_T_FRIENDLY_HP`,
  `EVENT_T_FRIENDLY_IS_CC`, `EVENT_T_FRIENDLY_MISSING_BUFF` and `EVENT_T_SELECT_ATTACKING_TARGET` by
  calling their `UpdateRepeatTimer(repeatMin, repeatMax)`, so each starts its combat life on its own
  configured cooldown.
- Rust: `AiState::arm` disarms or zeroes them on aggro instead, so their first in-combat evaluation is
  not on the configured window.
- Difference: the four event types fire at the wrong initial cadence in combat — too eagerly where the
  port zeroes, never where it disarms.
- Note: `#F6` fixed the AURA/MISSING_AURA pair on this same line because those genuinely have no
  combat gate at all upstream. These four DO have one; they just re-arm rather than disarm, which is
  why they are a separate fix and not a wider sweep of the same edit.
- Owner slice: `crates/world-core/src/ai.rs`.
- Resolution: fixed, and each of the four was checked individually against
  `CreatureEventAI.cpp:1611-1618` rather than assumed symmetric with `#F6` — whose own "Related"
  clause had turned out to be refuted. They were not even wrong the same way: FRIENDLY_HP and
  FRIENDLY_MISSING_BUFF were **disarmed**, FRIENDLY_IS_CC and SELECT_ATTACKING_TARGET were **zeroed**.
  All four now re-arm on their `UpdateRepeatTimer(repeatMin, repeatMax)` window.
- RED reproduced the report exactly: `left: [None, Some(t0), None, Some(t0)]`,
  `right: [Some(t0+35.8s), Some(t0+30s), Some(t0+30s), Some(t0+25s)]`.
- **An adjacent bug was found and fixed with it, and fixing only the filed arm would have made things
  worse.** `EVENT_T_FRIENDLY_HP` opens with `if (!m_creature->IsInCombat()) return false;`
  (`CheckEvent:381`) and the port had no such gate. Combined with the disarm-on-aggro, all 185 rows
  fired **only out of combat — the one state upstream forbids — and never in it.** Repairing the
  re-arm alone would have left them firing in both. RED: *"FRIENDLY_HP is combat-only; an idle healer
  never notices"*.
- Live counts, measured: FRIENDLY_HP **185**, FRIENDLY_IS_CC **3**, FRIENDLY_MISSING_BUFF **34**,
  SELECT_ATTACKING_TARGET **1**. Zero rows have `param4 < param3`, so upstream's `UpdateRepeatTimer`
  error path (which disables the event) is unobservable here.
- **Dead code woken, and this is the load-bearing risk of the batch: 1,690 live creature spawns across
  155 entries** gain behaviour that has never run on this server — 184 FRIENDLY_HP rows carrying
  `ACTION_T_CAST` (creature heals), 1 carrying `FORCE_DESPAWN`, and the 32 `inCombat = 0`
  FRIENDLY_MISSING_BUFF rows. Expect in-combat healing and buffing from those entries where there was
  none. Worth watching live.
- Deliberately NOT done, named: the port disarms HP/MANA/RANGE/TARGET_*/FRIENDLY_IS_CC/
  SELECT_ATTACKING_TARGET on `Reset` where upstream's `Reset()` sets `enabled = true; timer = 0` for
  everything but TIMER_IN_COMBAT/TIMER_GENERIC/AGGRO — out of `#F8`'s scope, which is `EnterCombat`.
  And the port's FRIENDLY_HP/FRIENDLY_MISSING_BUFF friend search has no friendliness check where
  upstream's `DoSelectLowestHpFriendly` does; filed as `#F9`.

## F9: the friendly-event search has no friendliness check [severity: minor]
Filed 2026-08-03 while landing `#F8`. Adjacent to that edit, kept separate.
- C++: `DoSelectLowestHpFriendly` filters candidates on friendliness before picking the lowest-health
  one, so `EVENT_T_FRIENDLY_HP` and `EVENT_T_FRIENDLY_MISSING_BUFF` can only ever act on an actual
  friend.
- Rust: the port's equivalent search omits that filter.
- Difference: a creature can heal or buff a unit it is not friendly to. Latent until `#F8` — those
  events could not fire in combat at all — so this becomes reachable on the same 1,690 spawns `#F8`
  woke.
- Owner slice: `crates/world-core/src/ai.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed. `MostHPMissingInRangeCheck` (`GridNotifiers.h:842`) and
  `FriendlyMissingBuffInRange{In,Not}CombatCheck` (`:956`) both gate on `i_obj->CanAssist(u)`; for
  creature→creature that reduces to `!UNINTERACTIBLE && GetReactionTo >= REP_FRIENDLY`, which is what
  the port's `can_assist_spell` already computes. Live: 185 rows event 14, 34 rows event 16, 3 rows
  event 15.
- **A green test beside this one was pinning the bug.**
  `friendly_hp_fires_only_in_combat_and_only_after_its_repeat_window` — added earlier today — spawned
  both creatures at `test_zeroed()`'s `faction = 0` against an empty faction store, which reads NEUTRAL
  and therefore NOT assistable. It passed only because the check was missing. Its fixture now carries a
  real shared faction template; its own subject (combat gate + repeat window) is unchanged. That is
  the third green test today found to be asserting nothing.
- RED: *"FRIENDLY_HP: `CanAssist` refuses a hostile candidate, so the search finds nobody"*.
- **Four further defects in the same arm, filed not fixed** (`#F11`): `FRIENDLY_HP` ignores
  `isPercent`; it hardcodes `targetSelf = false` where `CreatureEventAI_EventComputedData` defaults it
  to **true**, so a wounded creature cannot heal itself; it picks the FIRST match rather than the
  lowest-HP one; it uses `>=` where `MostHPMissingInRangeCheck` uses `>`; and the check is constructed
  with `onlyInCombat = true`, so the hurt friend must itself be in combat — the port's comment claims
  the opposite. Same for `FRIENDLY_MISSING_BUFF`'s friend-side in-combat requirement across all 34 live
  rows.

## F11: four defects in `DoSelectLowestHpFriendly`'s port, and the friend-side in-combat gate [severity: minor]
Filed 2026-08-03 while fixing `#F9`. All in the same arm; separated so `#F9`'s red set stays readable.
- C++: `DoSelectLowestHpFriendly` takes `percent` from `event.friendly_hp.isPercent` (selecting
  `MostHPPercentMissingInRangeCheck`) and `targetSelf` from `CreatureEventAI_EventComputedData`, which
  **defaults to `true`** unless an `ACTION_T_CAST` at `TARGET_T_EVENT_SPECIFIC` uses a
  `SPELL_ATTR_EX_EXCLUDE_CASTER` spell (`CreatureEventAIMgr.cpp:1084-1092`). The check is also
  constructed with `onlyInCombat = true`, and it selects the LOWEST-HP match with a strict `>`.
- Rust: `isPercent` ignored; `targetSelf` hardcoded false via `friend.guid != creature`, so **a wounded
  creature cannot heal itself**; the FIRST match is taken rather than the lowest-HP one; `>=` is used
  where upstream uses `>`; and the friend-side in-combat requirement is absent — the port's comment
  claims the opposite of upstream here.
- Same friend-side in-combat gate is missing for `FRIENDLY_MISSING_BUFF`; all 34 live rows are mode 0,
  where it also applies (`DoFindFriendlyMissingBuff`'s inverted `inCombat` argument selects
  `FriendlyMissingBuffInRangeInCombatCheck`).
- Reachable on the 1,690 spawns `#F8` woke today.
- Owner slice: `crates/world-core/src/ai.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed, all five — `isPercent` honoured, `targetSelf` defaulting to **true** unless an
  `ACTION_T_CAST` at `TARGET_T_EVENT_SPECIFIC` uses a `SPELL_ATTR_EX_EXCLUDE_CASTER` spell, the
  LOWEST-HP match rather than the first, strict `>`, and the friend-side in-combat gate where upstream
  actually has it.
- **Two of this finding's premises were wrong and were corrected rather than implemented.**
  (1) "All 34 `FRIENDLY_MISSING_BUFF` rows are mode 0, where the friend-side in-combat gate also
  applies" — wrong twice. Live data is **32 mode 0 + 2 mode 2** (Crimson Sorcerer 10422, Crimson
  Inquisitor 10426), not 34/0; and mode 0 hands `DoFindFriendlyMissingBuff` a literal `false`, which
  selects `FriendlyMissingBuffInRangeNotInCombatCheck` — **no friend-side gate at all**. Adding one to
  mode 0 would have been a divergence. The real defect is **mode 2**, which demands the creature be OUT
  of combat and then passes literal `true`, so the friend must be fighting (`UnitAI.cpp:746-757`).
  (2) The description omitted that upstream's `self` argument defaults to `true` for
  `DoFindFriendlyMissingBuff` too (`UnitAI.h:445`); the port excluded self there as well.
- Reach measured: 185 event-14 rows over **1,498 spawns**, 34 event-16 rows over 220 — **1,690 distinct
  spawns**, matching the figure `#F8` woke. **2 of 185** rows set `isPercent`; **14 of 185** cast an
  `EXCLUDE_CASTER` spell at `TARGET_T_EVENT_SPECIFIC`, so the hardcoded `targetSelf = false` was wrong
  for **171 rows across 1,425 spawns**.
- **The two pre-existing tests here were pinning the bug** — both put only the healer in `melee.state`,
  mirroring a production comment that claimed the opposite of upstream, so applying the fix broke them
  first. That is the fourth green test this session found to be asserting the defect beside it. Both
  fixtures corrected; their own subjects unchanged.
- **A fixture trap worth naming:** the first invoker tests passed green while asserting nothing.
  `flag_aura_spell` leaves both implicit-target slots at `TARGET_NONE`, and
  `split_effects_by_caster_target` then falls back to `default_effect_target(APPLY_AURA)` =
  `TARGET_UNIT_CASTER` — so the aura landed on the CASTER, not the unit the event picked, and the
  self-heal case passed either way. Replaced with a `rejuvenation()` fixture built from the live row
  for 12160, with the hazard documented on the helper.
- Upstream bug replicated: mode 2 requires the creature out of combat and the friend in it — an idle
  sorcerer buffing a fighting neighbour.
- Resolution: no longer replicated, and no longer upstream's behaviour either: upstream `94e6e4d23`
  swapped the two literals, and the port follows it (17ae6703) — mode 0 takes the in-combat check,
  mode 2 the not-in-combat one, pinned by
  `missing_buff_gates_the_friend_on_combat_only_in_mode_zero_and_admits_the_creature`. That commit's
  own mode-1 call passes `spawnGroupId` into the `bool self` slot; the port does not copy it, and it
  is now filed in `docs/porting/UPSTREAM_BUGS.md` (A mode-1 missing-buff row never buffs its own
  caster).
- Deliberately NOT fixed, filed as `#F12`: `DoFindFriendlyMissingBuff` ignores the event radius
  entirely and searches at `CalculateSpellRange(spellInfo)` (`UnitAI.cpp:745`); the port uses the event
  radius. Real on all 34 rows, but the delta is unmeasurable without `SpellRange.dbc`, which is not in
  the DB.

## F12: `DoFindFriendlyMissingBuff` searches at the spell's range, not the event radius [severity: minor]
Filed 2026-08-03 while fixing `#F11`. Real on all 34 live rows; separated because its delta cannot be
measured from the database alone.
- C++: `UnitAI.cpp:745` ignores the event's radius entirely and searches at
  `CalculateSpellRange(spellInfo)`.
- Rust: the port searches at the event radius.
- Difference: the buff search covers a different area than upstream on every `FRIENDLY_MISSING_BUFF`
  row — wider or narrower depending on the spell.
- **Why it is filed rather than fixed:** the size of the divergence needs `SpellRange.dbc`, which is
  not in the database, so it cannot be measured the way every other reach number in this campaign was.
  Whoever takes it should read the DBC directly, as the Talent.dbc parse did for
  `entities__Player_talents#F4`.
- Owner slice: `crates/world-core/src/world.rs` + `crates/dbc/**`.
- Resolution: fixed. Premise confirmed at the oracle **header**, not the call site: `UnitAI.h:445`
  declares `DoFindFriendlyMissingBuff(float range, uint32 spellId, bool inCombat, bool self = true)`
  and `UnitAI.cpp:737-740` forwards to the 3-arg overload **without `range`**, which recomputes
  `CalculateSpellRange(spellInfo)` at `:745`. The `range` parameter is dead — an upstream bug,
  replicated bug-for-bug.
- **The delta was measured by parsing `data/dbc/SpellRange.dbc` directly** (WDBC, 28 records, 22 fields,
  88-byte records), because it is not in the database: indices 4 → 30 yd, 5 → 40 yd, 7 → 10 yd,
  13 → 50000 yd. Joined against all 34 live event-16 rows: **21 unchanged, 11 widened, 2 narrowed.**
  Widest: creature 10605 searching 8 yd where upstream searches 30 (+22). The two narrowings are 9197
  and 10423, both 40 → 30.
- `Dbc::push_spell_range` added as a documented test seam, because `Dbc::empty()` answers `0.0` from
  `spell_range_max` — indistinguishable from "self/melee", which is precisely the trap the two
  pre-existing missing-buff tests fell into: they spawn every creature at the origin, so the radius
  under test was never exercised, and one never registers its spell at all. They stayed green through
  this change while proving nothing about it.
- Deliberately NOT touched: `MapState::spell_list_range` applies a `.max(MELEE_RANGE)` floor that
  `CalculateSpellRange` does not have. Different path, out of this finding's slice, and removing a
  floor from other call sites is the exact failure mode that bit `maps__visibility#F7`. Flagged.
- Resolution: the dead `range` parameter is no longer mirrored. The missing-buff search uses the
  event row's radius again, as `doc/EventAI.txt` documents and vMaNGOS does. Upstream bug filed as
  U115 in `docs/porting/UPSTREAM_BUGS.md`; fixed in eaa793b2.

# Acknowledged divergences
- MORPH(3): param map (creatureId=p1, modelId=p2, 0/0=DeMorph) faithful; the single real row uses
  creatureId 11284 → `transform_unit` which persists. VERIFIED.
- THREAT_SINGLE(13): value=p1, target=p2, isDirect=p3 correct; all 6 real rows are isDirect=0
  (percent) with target 1/5, both resolved correctly; `threat_percent_factor` matches
  `modifyThreatPercent`. The "direct add only modifies an already-listed target" gap is documented
  in-code and exercised by no real row. VERIFIED for live data.
- THREAT_ALL_PCT(14): the -100% row wipes the list to zero via factor 0.0. VERIFIED.
- KILLED_MONSTER(33), SET_SHEATH(40), CHANGE_MOVEMENT(48), SET_FACING(59), RANGED_MOVEMENT(29),
  PAUSE_WAYPOINTS(51): param indices verified against the header union; target types used by real
  rows (0/6/11) are all handled by `resolve_ai_target`. The RANGED_MOVEMENT angle and the SET_FACING
  live turn-spline are documented gaps, not behavioral divergences for these rows.
- SUMMONED_UNIT/SUMMONED_JUST_DIED/SPELLHIT_TARGET hook wiring: fired from the correct
  JustSummoned/SummonedCreatureJustDied/SpellHitTarget call sites with the entry-match / spell-id +
  school-mask predicates matching C++. First-fire behavior correct (see F2 for the cooldown).
- `spell_hit_event_matches` and `set_unit_field_writable` constants (OBJECT_END=6, UNIT_END=188,
  UNIT_FIELD_DISPLAYID=131) verified against UpdateFields.h ranges. TARGET_T_* constants verified
  against CreatureEventAI.h:163-189.

# Deferred (tracked)
None new — this slice is part of the "no deferrals" R10 fill; SUMMONED_JUST_DESPAWN(26),
SEND_TAXI_PATH(30)/SET_DATA_64(49)/ZONE_PULSE(50)/SET_STRING_ID(55)/PLAY_MOVIE(19) are confirmed
0-row data-blocks per the commit message and the DB counts.

# Ledger & tag discrepancies
- `crates/world-core/src/ai.rs:7-15` module doc lists FRIENDLY_IS_CC(15), AURA(23),
  SELECT_ATTACKING_TARGET(32) and TARGET_NOT_REACHABLE(36) as "implemented events", but they are
  effectively unimplemented (F1 — never armed). The doc over-claims the working surface.
- The commit message claims SELECT_ATTACKING_TARGET(32) "random attacker in a [min,max] range" and
  TARGET_NOT_REACHABLE(36) "victim cannot be pathed to" are ported with faithful behaviour; the
  condition code exists but is unreachable, so the behavioural claim is not met (F1).

# Out of scope
None (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols touched; the `#[cfg(feature = "plugins")]`
Eluna hooks adjacent to the new hook calls were not audited).

# Coverage
- C++ event symbols in slice: FRIENDLY_IS_CC, SUMMONED_UNIT, AURA, SUMMONED_JUST_DIED,
  SELECT_ATTACKING_TARGET, SPELLHIT_TARGET, TARGET_NOT_REACHABLE — all mapped; 4 of 7 found
  non-functional (F1).
- C++ action symbols in slice: MORPH, THREAT_SINGLE, THREAT_ALL_PCT, SET_UNIT_FIELD, KILLED_MONSTER,
  SET_SHEATH, CHANGE_MOVEMENT, SET_FACING, RANGED_MOVEMENT, PAUSE_WAYPOINTS — all mapped & param-
  checked against CreatureEventAI.h union + ProcessAction; SET_UNIT_FIELD persistence gap (F4),
  others faithful for live rows.
- DB sizing: `vanilla.creature_ai_scripts` queried for every in-scope type. Event rows: 36×11,
  25×4, 15×3, 17/23/32/34 ×1. Action rows: 13×6, 17×5, 48×3, 33/40/59 ×2, 3/14/29/51 ×1. Param
  values traced per row.
- Delegated (wow_srp/gtker): none.
- Tests run: none executed (read-only audit). The new pure-helper unit tests
  (`threat_percent_factor_*`, `set_unit_field_*`, `spell_hit_event_matches_*`) cover the helpers but
  not the F1 arming gap — no test fires events 15/23/32/36 end-to-end, which is why the dead-code
  regression slipped through.
