---
area: ai
slice: ai__CreatureAI_base — CreatureAI/UnitAI base contract (SelectHostileTarget, DoMeleeAttackIfReady, EnterEvadeMode, AttackStart/MoveInLineOfSight, victim hand-off, UpdateAI tick, HandleMovementOnAttackStart, leash/CanReachWithMeleeAttack, DoCastSpellIfCan gate, combat-reach)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F3/F4 resolved; F2 REOPENED 2026-08-03 — the player-over-non-player override
  shipped without upstream's threat-ordering guard, so it now fires in cases upstream never would)
checked: 2026-08-01
---

# Summary
The base AI contract is reimplemented as a map-owned tick (`tick` → `select_threat_targets`
→ `ai_tick` → `resolve_combat`) rather than as a 1:1 `UnitAI::UpdateAI` virtual, which is an
acknowledged architecture translation and is faithful in ordering (victim selection, then
spell/AI actions, then `DoMeleeAttackIfReady`). The implemented surface KNOWN claims — hostility
via FactionTemplate, aggro radius, chase, leash, evade, the 110%/130% victim-switch rule, taunt —
is present and largely correct. However the threat hand-off (`Unit::SelectHostileTarget` →
`ThreatContainer::selectNextVictim`) is missing two faithfulness-bearing sub-rules: the
**player-over-non-player** victim override and **taunt-state ordering** during re-selection. The
most pervasive divergence is **melee reach**: every melee-range test in the port uses a flat
`MELEE_RANGE = 5.0` constant where the C++ computes `GetCombinedCombatReach`
(`attacker_reach + victim_reach + 1.33`, clamped to a 5.0 floor, plus a moving-leeway of 2.667),
so the port under-reaches against large creatures and never applies the moving leeway. A `combat_reach`
helper already exists in the file but is wired only into spell range, not the melee/leash/victim-switch
paths. None of these are on the KNOWN "Missing — owners" list, so they are untracked gaps, not deferrals.

# Findings

## F1: melee reach is a flat 5.0 constant, not GetCombinedCombatReach [severity: major]
- C++: `src/game/Entities/Unit.cpp:785` (`CanReachWithMeleeAttack`) + `src/game/Entities/Object.cpp:1768`
  (`GetCombinedCombatReach`): reach = `GetCombatReach() + victim->GetCombatReach() + BASE_MELEERANGE_OFFSET(1.33)`,
  floored to `ATTACK_DISTANCE(5.0)`; **plus `MELEE_LEEWAY` (8/3 ≈ 2.667)** added when both units are
  moving and not walking (`Unit.cpp:791-792`). Player-controlled attackers test in 3D (incl. Z),
  creatures in 2D (`Unit.cpp:798-804`).
- Rust: `crates/world-core/src/world.rs:130` (`const MELEE_RANGE: f32 = 5.0`), used as the sole melee
  gate in `resolve_combat` (`:13502`), the leash refresh / victim-switch `in_melee` test (`:22497-22500`),
  and the chase contact point (`:13723`). A correct `combat_reach()` helper exists at `:33046` but is only
  used by spell range (`:13764`, `:29874`). Reach is `horizontal_distance` (2D) for both players and creatures.
- Difference: against any creature whose `combat_reach > ~3.67` (large models — most dungeon/raid bosses,
  e.g. a boss with combat reach 4–10), the C++ reach is `1.5 + reach + 1.33` (8–13 yd) while the port caps
  at 5.0, so the port reports "out of range" and chases when the C++ would already be swinging; conversely
  two small mobs both moving get +2.667 leeway in C++ that the port never grants. Concrete: player (reach 1.5)
  vs a boss with `combat_reach = 6.0` → C++ reach = 8.83 yd, port = 5.0 yd; a swing the client expects to land
  at 7 yd is rejected by the server. Player melee also uses 2D distance here where C++ uses 3D for
  player-controlled attackers.
- Suggested fix: replace the flat `MELEE_RANGE` melee/leash/victim-switch comparisons with the existing
  `combat_reach(attacker) + combat_reach(target) + 1.33` (floor 5.0), add the moving-leeway term, and use 3D
  distance when the attacker is player-controlled.
- **Resolution: OVERTAKEN (reach math) + PARTIAL (distance metric), verified 2026-08-01.** Every line
  number this finding cites is stale; the file has been rewritten around it. Re-verified against the
  oracle line by line rather than trusted:
  - `MapState::combined_melee_reach` (`crates/world-core/src/world.rs:59949`) is
    `combat_reach(target) + combat_reach(attacker) + BASE_MELEERANGE_OFFSET`, floored at
    `MELEE_RANGE` — an exact port of `WorldObject::GetCombinedCombatReach(pVictim, true, 0.0f)`
    (`Object.cpp:1763-1781`). Constants re-checked **by number** in the oracle, not by name:
    `BASE_MELEERANGE_OFFSET = 1.33f` (`Entities/Unit.h:65`) and `ATTACK_DISTANCE = 5.0f`
    (`Entities/ObjectDefines.h:26`) — both match.
  - `MELEE_LEEWAY` ships: `combat_math::melee_reach_with_leeway`
    (`crates/world-core/src/world/combat_math.rs:19`) adds `8.0/3.0` when both units are moving and
    neither is walking, matching `Unit.cpp:790-791`; the constant matches `ObjectDefines.h:27`.
  - It is wired into all four reach consumers the finding named: the swing gate
    (`world.rs:22395`, `melee_reach_with_leeway(combined_melee_reach(...), moving, moving)`), the
    chase contact point (`:27707`), the leash / victim-switch `in_melee` test (`:27750-27751`), and
    the script-context `me_is_in_melee_range` (`:3003`). The surviving `MELEE_RANGE` uses are all
    `spell_range_max(...).max(MELEE_RANGE)` floors — the same `ATTACK_DISTANCE` floor upstream
    applies to spell range — plus the `UnitCondition` melee predicates, not the melee gate.
  - **STILL DIVERGENT, escalated:** `Unit::CanReachWithMeleeAttack` (`Unit.cpp:797-804`) tests in
    **3D** (`dx²+dy²+dz² < reach²`) when `IsPlayerControlled()` and in 2D otherwise. The port's
    swing gate uses `horizontal_distance` (2D) for every attacker (`world.rs:22390`), so a
    player-controlled attacker directly above or below its victim swings at a distance vanilla
    rejects. Second, smaller: upstream's comparison is strict `<` on the squared distance while the
    port rejects on `distance > melee_reach`, so exactly-at-reach is IN range for the port and OUT
    upstream (measure-zero in float terms, but it is the opposite verdict).
  - Both remaining items are single expressions in `crates/world-core/src/world.rs:22390-22400`,
    which this pass does not own. **Escalated, not deferred** — no test was written for them because
    a RED test would have to live in the file that holds the fix.
- **Residual FIXED (world.rs pass, 2026-08-01).** `Unit::CanReachWithMeleeAttack` re-read at
  `Unit.cpp:785-805` before editing: the metric is `dx²+dy²+dz² < reach²` under
  `IsPlayerControlled()` and `dx²+dy² < reach²` otherwise, and both comparisons are strict `<`.
  Note the whole check is on the SQUARED distance — the port's `distance > melee_reach` was the
  opposite verdict at exactly-reach.
  - New pure helper `melee_reach_admits(attacker, victim, reach, player_controlled)`
    (crates/world-core/src/world.rs:616), consumed by the swing gate in `resolve_combat`
    (world.rs:22598). `player_controlled` is the existing `MapState::player_controlled`
    (world.rs:59205), the port's `UNIT_FLAG_PLAYER_CONTROLLED` stand-in.
  - The 2D `distance` local is retained for the `SET_RANGED_MODE` hold check only, which is a
    different upstream predicate.
  - Fail-first transcript (RED, helper removed):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(melee_reach_is_three)'
    error[E0425]: cannot find function `melee_reach_admits` in this scope
    error: could not compile `world-core` (lib test) due to 5 previous errors
    ```
  - GREEN:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(melee_reach)'
        PASS world::tests::melee_reach_is_three_dimensional_only_for_a_player_controlled_attacker
    ```
- Resolution: FIXED — reach math was overtaken earlier; the metric and comparison residual landed at
  crates/world-core/src/world.rs:616 (`melee_reach_admits`) and :22598 (the swing gate), pinned by
  `melee_reach_is_three_dimensional_only_for_a_player_controlled_attacker`.

## F2: SelectHostileTarget lacks the player-over-non-player victim override [severity: major]
- C++: `src/game/Combat/ThreatManager.cpp:371-375` (`selectNextVictim`): if the candidate ref targets a
  Player and the current victim is not a Player, the creature switches to it immediately (`found = true`),
  bypassing the 1.1×/1.3× threat comparison entirely.
- Rust: `crates/world-core/src/world.rs:22476-22506` (`select_threat_targets`) applies only the
  `1.1`/`1.3` threat-ratio test; there is no player-priority branch.
- Difference: a creature tanked by a player's pet/guardian (or a non-player NPC) will, in C++, snap to a
  player on the threat list as soon as one appears, even below 110% threat; the port keeps attacking the
  pet until the player out-threats it by 10/30%. Concrete: hunter pet holds aggro, hunter is on the threat
  list at 80% of pet threat — C++ switches to the hunter, port stays on the pet.
- Suggested fix: in the candidate loop, before the ratio test, switch unconditionally when the candidate is
  a player and the current victim is not.
- Status 2026-08-03: **the ledger marks this FIXED but the fix is OVER-BROAD and introduces the opposite
  divergence — escalating instead of closing.** What I checked: the branch the ledger cites does exist —
  `select_victim` (`crates/world-core/src/world/threat_state.rs`) has `if candidate.is_player &&
  !current.is_player { if better(player_override, candidate.guid, candidate.threat) { player_override =
  Some((candidate.guid, candidate.threat)); } continue; }` and returns `taunt_override.or_else(|| ...
  player_override.or(best) ...)`. It carries NO threat comparison against the current victim, so ANY player
  on the list displaces a non-player victim at any threat, including zero. Upstream does not do that. Read
  in full rather than by name: `ThreatContainer::selectNextVictim` (`ThreatManager.cpp:331-425`) walks a
  list that `ThreatContainer::update` (`:288-322`) has sorted DESCENDING by `(GetTauntState,
  [CanReachWithMeleeAttack when force], GetHostileState, getThreat)`, and its FIRST test in the loop body
  is `if (currentVictim == currentRef) { found = true; break; }` (`:353-362`). The player branch at
  `:371-375` is therefore only ever reached by references that sort STRICTLY ABOVE the current victim —
  for a creature owner (`isPlayer == false`, so the sort's player-first key is inactive) and equal taunt /
  hostile state, that means strictly HIGHER threat. Upstream's actual rule is "a player with more threat
  than a non-player victim takes over WITHOUT needing the 110%/130% margin", not "a player always takes
  over". The contrast inside the same function is the proof: the taunt branch at `:365-369` correctly needs
  no ordering guard because `GetTauntState` IS the primary sort key — and the port's `taunt_override` is
  correspondingly unconditional and correct (F3). `is_player` is not a sort key, so its branch needs the
  threat guard the port omits. What this breaks, and it is reachable: a hunter/warlock pet or guardian
  tanking with 1000 threat while its owner sits on 10 — upstream keeps the pet, the port hands the mob to
  the player. That is pet tanking inverted, on a server whose population is largely bots with pets. Missing
  to close this: a `candidate.threat > current.threat` (list-order) guard on the `player_override` arm, and
  a test pinning "a player BELOW a non-player victim's threat does not steal the victim slot" — no test
  covers the player-priority arm at all today (the threat_state suite pins taunt ordering and the NPC ratio
  switch, not this). Filed as a Status rather than a Resolution so the row stays open.
- Resolution: FIXED — exactly the guard the 2026-08-03 status specified, and nothing more. The
  `player_override` arm in `select_victim` (`crates/world-core/src/world/threat_state.rs`) now reads
  `if candidate.threat > current.threat && better(player_override, ..)`.
  **The direction matters and is why this must never be "fixed" back:** by the time it was reached the
  port had the OPPOSITE divergence to the one this finding describes. The override was present and
  UNCONDITIONAL, so implementing the finding's own suggested fix as written — "switch unconditionally
  when the candidate is a player and the current victim is not" — would have entrenched the bug rather
  than fixed it. The finding's premise had been overtaken by its own earlier fix.
  Upstream's rule is "a player with MORE threat than a non-player victim takes over without needing the
  110%/130% margin", not "a player always takes over". `selectNextVictim` breaks the walk the moment it
  reaches `currentVictim` (`ThreatManager.cpp:353-362`), so the player test at `:371-375` only ever sees
  references sorting above it; and `ThreatContainer::update` (`:288-322`) enables the player-first sort
  key **only when the list OWNER is a player** (`:294`, `isPlayer`). This port's threat table stores no
  player as a holder, so for every list this function serves the key below taunt is
  `(hostileState, threat)` — hence the threat guard. The contrast inside the same function is the proof
  the guard belongs only here: `taunt_override` is correctly unconditional because `GetTauntState` IS
  the primary sort key, and it was left alone.
  RED first, with the concrete case the status named: a 1000-threat pet tanking while its owner sits on
  10 — `left: Some(ObjectGuid(2)) / right: None`, i.e. the port handed the mob to the player. The test
  carries a control arm raising the same player to 1001, which still fires the override, proving the
  branch stays live and that the fix is not simply a disable; 1001 clears the victim's threat but is far
  short of the 1100 the melee ratio would demand of a non-player. Mutation-checked — removing the guard
  fails exactly one of world-core's 1,630 tests. `cargo clippy -p world-core --all-targets -D warnings`
  clean.

## F3: victim re-selection ignores threat-list ordering and taunt-state tie-break [severity: minor]
- C++: `selectNextVictim` walks a **threat-sorted** list (highest first) with deterministic insertion-order
  tie-break, and honors `GetTauntState()` ordering (`ThreatManager.cpp:365-369`) when choosing among refs.
- Rust: threat is `HashMap<ObjectGuid, HashMap<ObjectGuid, f32>>` (`world.rs:9714`); `select_threat_targets`
  iterates in HashMap order and keeps a candidate only on strictly-greater threat (`:22501-22504`), so the
  pick among exactly-equal-threat candidates is non-deterministic. Taunt is modeled as a direct victim force
  at cast time (`:14962-14980`) rather than a re-selection-time state, which is acceptable, but the post-taunt
  tie-break ordering is not reproduced.
- Difference: rarely observable (equal f32 threat is uncommon), but two adds that produce identical threat can
  pick different victims run-to-run; C++ is deterministic.
- Suggested fix: iterate candidates in descending-threat order (sort the borrowed entries, or use an ordered
  container) so ties resolve deterministically.
- Resolution: FIXED — equal-threat candidates now resolve deterministically. `select_victim` (`crates/world-core/src/world/threat_state.rs`) ranks with `let better = |a: Option<(ObjectGuid, f32)>, cand, threat| a.is_none_or(|(g, t)| threat.total_cmp(&t).then_with(|| cand.raw().cmp(&g.raw())).is_gt())` — descending threat, then descending guid — applied to both the ratio winner (`best`) and the player-priority slot, so two adds at identical f32 threat pick the same victim run-to-run where the port previously iterated `HashMap` order and kept only strictly-greater threat. The taunt half the finding described as "acceptable" is now genuinely ported as well: `ThreatCandidate.taunt` is derived per selection pass by `taunt_states` (aura-application order, `STATE_TAUNTED + n`) and a higher taunt state wins outright ahead of both the player branch and the 110%/130% ratio — which is the correct shape, because `GetTauntState` is the PRIMARY key of `ThreatContainer::update`'s sort (`ThreatManager.cpp:288-322`), so a taunted reference always precedes the current victim in the list `selectNextVictim` walks. Pinned by `a_taunt_outranks_threat`, `a_taunted_victim_cannot_be_displaced`, `the_latest_taunt_wins`, `taunt_states_number_the_taunters_in_aura_order`, `a_creature_switches_to_a_higher_threat_npc_victim` (`cargo nextest run -p world-core -E 'test(/taunt/) + test(/a_creature_switches_to_a_higher_threat_npc_victim/)'` green 2026-08-03). No test pins the guid tie-break itself.

## F4: combat tick granularity quantizes swing/leash/victim timing to 500 ms [severity: minor]
- C++: `UnitAI::UpdateAI(diff)` (`UnitAI.cpp:1089`) runs per world update with the real frame diff;
  `DoMeleeAttackIfReady` (`UnitAI.cpp:296`) fires via `UpdateMeleeAttackingState` the instant the attack
  timer elapses.
- Rust: `TICK_INTERVAL = 500 ms` (`world.rs:98`); `resolve_combat`, `select_threat_targets`, and leash
  pursuit all evaluate once per 500 ms tick.
- Difference: a swing due at T resolves up to 500 ms late and the effective swing cadence is rounded to the
  tick; victim switches and leash-home likewise lag up to half a second. This is the accepted server-tick
  architecture translation, not a logic bug, but it does mean attack-timer fidelity is coarser than the C++
  per-frame contract — worth noting for any future DPS-timing parity check.
- Suggested fix: none required if the 500 ms tick is the intended cadence; if swing fidelity matters, drive
  per-attacker timers off `now` deltas (already partly done via `next_swing_at`) at a finer sub-tick.
- Status 2026-08-02: **no code change, and a costed decision is now on the table.** The premise as filed
  is partly misleading: the tick is not one loop. `world.rs:15780-15791` already runs THREE cadences —
  the 500 ms world tick, a 200 ms bot beat, and a **50 ms locomotion loop** whose comment names
  `WORLD_SLEEP_CONST` = 50 ms as the faithful cadence. Movement is therefore already at upstream
  frequency; what is quantised to 500 ms is the COMBAT/AI beat — swing, leash, victim re-selection.
  A FAITHFUL fix means running the AI/combat beat at 50 ms alongside locomotion: a 10x increase in
  per-creature AI work on the loop that is already this project's documented scaling ceiling (per-map
  single-threaded tick, ~2000 bots). That is an ADR, not a patch — it needs a measured budget, probably
  time-sliced AI, and it would invalidate the `tick_metrics` latency baselines.
  A PARTIAL fix (swing fidelity only) is cheap and mostly built: `MeleeState.next_swing_at` is already a
  real `Instant` and three sites already compare against it, so moving the swing-due scan onto the
  existing 50 ms locomotion loop — leaving leash, victim selection and spell lists on 500 ms — removes
  up to 500 ms of jitter from every swing at roughly one `Instant` comparison per engaged unit per
  50 ms, with no new state. **This is the recommended option.**
  Either way, "accepted server-tick architecture translation" appears in NO porting doc today, so
  whatever is decided must be written into `docs/porting/M4I_AUDIT.md` — the 500 ms beat currently reads
  as an unrecorded divergence rather than a decision.

- Status 2026-08-02, second attempt: **the partial fix is LANDED and the decision is recorded.**
  `resolve_combat`'s swing gauntlet is extracted into `MapState::try_melee_swing(attacker, now)` —
  the range/facing/CC/cast/pacify/melee-enabled gates and the two swings — deliberately free of the
  fight-management side effects (`end_attack`, `evade`, `creature_victim_lost`, the flee-expiry
  rally), which stay in `resolve_combat` on the 500 ms beat. A new
  `MapState::resolve_melee_swings(now)` scans the engaged set for a due
  `next_swing_at`/`next_offhand_at` and runs the gauntlet for those; it is driven from the existing
  50 ms locomotion arm of `run_map`'s `select!`, immediately after `update_motion` so positions are
  current. No new state — `MeleeState.next_swing_at` was already a real `Instant`.
  `resolve_combat` is unchanged apart from calling `try_melee_swing` where its inline tail used to
  be (re-reading `state`/positions, which is equivalent: nothing between the two points mutates
  them).
- **Swing-scan cost, measured 2026-08-02.** Micro-benchmark of the scan alone, over the same
  container shape (`HashMap<ObjectGuid, MeleeState>` with `foldhash`, release build, ~1 in 40
  attackers due per frame):

  | engaged units | scan | per unit | share of one core at 20 Hz |
  | --- | --- | --- | --- |
  | 100 | 0.22 us | 2.2 ns | 0.0004 % |
  | 500 | 1.72 us | 3.5 ns | 0.0034 % |
  | 1000 | 3.47 us | 3.5 ns | 0.0069 % |
  | 2000 | 6.98 us | 3.5 ns | 0.0140 % |
  | 5000 | 15.96 us | 3.2 ns | 0.0319 % |

  At the documented scaling ceiling (~2000 units on the single-threaded per-map tick) the added scan
  costs **0.014 % of a core**. The swings themselves are not new work — they were already resolved,
  just late. They do land slightly MORE often now, because the old beat effectively rounded every
  swing interval up to a multiple of 500 ms (a 1.5 s weapon swung every 2.0 s); that correction is
  the point, and it moves melee DPS toward the reference.
- Test: `world::tests::a_due_swing_lands_off_the_fine_cadence_without_the_world_ticks_fight_management`.
  Labelled a **GREEN-ON-ARRIVAL PIN** — no red is obtainable, because before this change there was no
  sub-tick swing pass to call. Mutation-checked instead: removing the `try_melee_swing` call from
  `resolve_melee_swings` fails it —
  ```
  thread 'world::tests::a_due_swing_lands_off_the_fine_cadence_without_the_world_ticks_fight_management'
  panicked at crates/world-core/src/world.rs:73515:9:
  a due swing resolves off the fine cadence and rearms its timer
  ```
  Recorded honestly in the test's own doc comment: the `now >= next_swing_at` pre-filter is a pure
  cost optimisation (removing it changes nothing observable, because `try_melee_swing` re-checks the
  timer) — which is exactly the property that makes the fine-cadence scan safe.
- The residue — leash-home, victim re-selection and the creature spell lists still on the 500 ms beat
  — is written up as a recorded decision in `docs/porting/M4I_AUDIT.md` under "Intentional
  divergences" ("AI/combat beat granularity: swings at 50 ms, leash/victim/spell lists at 500 ms"),
  with the cadence table, the measurement above, the observable consequence, and the exact
  instructions for taking strict parity instead. That closes this finding's other half: "accepted
  server-tick architecture translation" now appears in a porting doc as a decision instead of reading
  as an unrecorded divergence.
- Resolution: FIXED for swing fidelity, with the residue recorded as a decision in
  `docs/porting/M4I_AUDIT.md` under "Intentional divergences" — the second entry that file has ever had.
  The premise as filed was misleading: the tick is not one loop. `run_map`'s `select!` already runs three
  cadences, and the 50 ms locomotion loop's own comment names `WORLD_SLEEP_CONST` = 50 ms as the faithful
  one. Movement was ALREADY at upstream frequency; only the combat beat was quantised.
  `try_melee_swing` was extracted from `resolve_combat` (no fight-management side effects) and
  `resolve_melee_swings` drives it from the existing 50 ms loop, after `update_motion`. Leash, victim
  re-selection and creature spell lists stay on the 500 ms beat — moving those too is a 10x increase in
  per-creature AI work on the single-threaded per-map tick that is this project's documented scaling
  ceiling, which is why it is a recorded decision rather than a silent one.
- Cost MEASURED rather than asserted (release micro-benchmark): 0.22 us at 100 engaged, 3.47 us at 1000,
  **6.98 us at 2000 — 0.014 % of one core at 20 Hz** — 15.96 us at 5000. Roughly 3.5 ns per unit,
  flat.
- Consequence worth stating: swings now land slightly MORE often, because the old beat rounded every
  swing interval up to a multiple of 500 ms — a 1.5 s weapon swung every 2.0 s. That correction moves
  DPS toward the reference rather than away from it.
- Labelled green-on-arrival PIN, mutation-checked, with an honest note in the test doc that the
  pre-filter is a pure optimisation (`try_melee_swing` re-checks the timer), which is exactly what makes
  the scan safe.

# Acknowledged divergences
- Manager singleton → map-owned `tick`/services: `UnitAI::UpdateAI` decomposed into `select_threat_targets`
  + `ai_tick` + `resolve_combat`; ordering preserved (MAPPING idiom).
- `EnterEvadeMode` (UnitAI.cpp:113 / CreatureAI.cpp:66): port `evade` (`world.rs:21617`) clears threat, fires
  Reset/Evade AI + linking + group-evade fan-out, full-heals, and walks the creature to its leash home —
  the observable behavior the KNOWN note claims (chase/leash/evade) is present.
- `AttackStart`/`EngageInCombatWith` (UnitAI.cpp:283 / CreatureAI.cpp:73): `begin_attack` (`world.rs:15631`)
  gates on alive/GM/already-in-combat, broadcasts `SMSG_ATTACKSTART`, fires Aggro + group/linking — faithful
  to the React-state and alive gates.
- `MoveInLineOfSight` already-in-combat guard (UnitAI.cpp:77 `who->GetVictim() && !IsDungeon()`): `acquire_targets`
  skips creatures already in `self.combat` (`world.rs:13390`); REACT < DEFENSIVE skip via react_states (`:13395`),
  LOS check at `:13422`, stealth-distance gate at `:13413`. Faithful for the non-dungeon path.
- `DoCastSpellIfCan` IsNonMeleeSpellCasted gate (UnitAI.cpp:160) → the `pending_casts` swing suppression in
  `resolve_combat` (`world.rs:13524`) and the cast-while-casting block; CanExecuteCombatAction gating present.
- Taunt: `Spell::EffectTaunt`/`tauntApply` set-to-highest-then-force-victim reproduced exactly
  (`world.rs:14962-14980`, helper `highest_threat` `:35281`), with unit tests.
- `swing_interval` haste compounding (UnitAI/Unit ApplyAttackTimePercentMod): multiplicative per-aura scaling
  matches (`world.rs:33488-33494`).

# Deferred (tracked)
- CombatAI casting from `creature_spell_list` (`UnitAI::UpdateSpellLists`, ChooseTarget, ranged-mode
  distancing — UnitAI.cpp:1186-1362): KNOWN "foundations on demand = CombatAI casting". The whole
  `m_rangedMode`/`SetRangedMode`/`DistanceYourself`/`UpdateSpellLists` machinery is intentionally absent;
  not a finding.
- Melee-range random-target filtering / `SELECT_FLAG_IN_LOS` on random attacker select: KNOWN engine-wide gap.

# Ledger & tag discrepancies
- KNOWN says "110%/130% victim-switch rule … shipped" but the rule as shipped omits the player-over-non-player
  override and taunt-state ordering of `selectNextVictim` (F2, F3). The ledger's completeness claim for the
  victim hand-off is slightly overstated; F1/F2/F3 are untracked gaps not on the "Missing — owners" list.
- The melee reach gap (F1) is not reflected anywhere in KNOWN; `combat_reach()` exists and is correct for
  spells, so the doc could note that melee/leash still use the flat constant.
- Provenance: the leash comment at `world.rs:137-139` tags `LEASH_RADIUS = 30.0` to
  `World.cpp setConfig(CONFIG_FLOAT_LEASH_RADIUS, "LeashRadius", 30.f)`. That config key/symbol does **not**
  exist in this 1.12 tree (no `CONFIG_FLOAT_LEASH_RADIUS` / "LeashRadius" in `src/game/World/`); the C++
  leash logic lives in CombatManager pursuit + `creature_template` fields. Value (30.0) is reasonable but the
  cited symbol is fabricated — wrong tag, no constant-value parity claim to verify against it.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: ~12 (CreatureAI ctor/Reset/EnterCombat/EnterEvadeMode/AttackStart/HandleSpawnGuard;
  UnitAI MoveInLineOfSight/EnterEvadeMode/AttackStart/DoMeleeAttackIfReady/HandleMovementOnAttackStart/
  DoCastSpellIfCan/CheckForHelp/DetectOrAttack/CanExecuteCombatAction; Unit::SelectHostileTarget;
  Unit::CanReachWithMeleeAttack; WorldObject::GetCombinedCombatReach; ThreatContainer::selectNextVictim).
  Mapped via tags/structure: all located in crates/world-core/src/world.rs (tick / acquire_targets /
  ai_tick / begin_attack / resolve_combat / evade / select_threat_targets / combat_reach / swing_interval).
  Missing as logic: player-over-non-player override (F2), taunt-state ordering (F3), GetCombinedCombatReach
  in melee path + moving leeway + 3D player reach (F1).
- Delegated (wow_srp/gtker): none in this slice — AI is hand-written, not a wire layout. No golden tests apply.
- Tests run: `cargo nextest run -p world-core --no-run` → Finished (compiles clean). Existing unit tests for
  taunt threat (`taunt_sets_the_taunter_to_the_current_top_threat_not_above_it`,
  `taunt_on_an_empty_threat_list_leaves_the_taunter_at_zero`) present and relevant.
