---
area: world_state
slice: WorldState.cpp — AQ War Effort + Scourge Invasion state machines, persistence, worldstate broadcasts
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check majors batch 3, 2026-10-20)
checked: 2026-06-15
---

# Summary
The two state machines KNOWN claims as "ported" are faithfully modelled at the
pure-logic layer: the AQ phase enum, resource totals, the gather→transport→gong→war
roll, the Silithus boss bitmask, the SI zone/city tables, the necropolis-clear victory
counting, and the defended-zone milestone tiers all match the C++ values and ordering,
and the 15 unit tests pass. The constants I spot-checked against the upstream headers
(zone ids, NPC ids, game-event ids 17/90–99/120–127, worldstate ids 2113/2219/2260/2279,
resource totals) are all correct. **However, the player-facing worldstate broadcast — the
entire reason these counters exist — is not wired up: `SMSG_INIT_WORLD_STATES` is sent with
an empty `states` vector and `SMSG_UPDATE_WORLD_STATE` does not exist in the codebase.** A
player will never see the AQ resource bars, the days-left counter, or the Scourge
necropolis/victory UI. Two further gaps: the AQ Phase-2 tiered resource-caravan GO
spawning is entirely unported, and SI in-progress necropolis counts are dropped on restart
(contradicting "complete + persistent"). Several smaller ordering/timer divergences are
listed below.

# Findings

## F1: worldstate values are never sent to the client [severity: critical]
- C++: WorldState.cpp:1668-1733 (`FillInitialWorldStates`) fills `SMSG_INIT_WORLD_STATES`
  per capital zone with the AQ totals + per-resource counters (Phase 1), the AQ days-left
  (Phase 2), and (whenever SI != disabled, every zone) the six `WORLD_STATE_SCOURGE_*`
  on/off flags, the six `_NECROPOLIS_*` counts, and `_BATTLES_WON`. WorldState.cpp:547-561,
  634-678, 1249-1283 push `SMSG_UPDATE_WORLD_STATE` (`Player::SendUpdateWorldState`) on every
  resource turn-in, on the Phase-2 transition, and on the SI 10s broadcast tick.
- Rust: `crates/world-core/src/session.rs:151-156` sends `SMSG_INIT_WORLD_STATES { states:
  Vec::new() }` — always empty. No `SMSG_UPDATE_WORLD_STATE` opcode is used anywhere
  (`rg UPDATE_WORLD_STATE crates/ bin/` → 0 hits). No `FillInitialWorldStates` equivalent,
  no per-turn-in / per-tick push, and the C++ `HandlePlayerEnterZone`/`HandlePlayerLeaveZone`
  capital-tracking lists (`m_warEffortWorldstatesPlayers`) have no Rust counterpart.
- Difference: a player in Silithus during Phase 1, or anywhere during a live invasion, gets
  no AQ resource UI, no "days remaining" readout, and no Scourge zone/necropolis/victory
  indicators. The server-side state advances correctly but is invisible. Concrete: turn in a
  War Effort quest (e.g. quest 8511 light leather) → `war_effort_progress` updates the tally
  and persists, but no `SMSG_UPDATE_WORLD_STATE(2313, n)` reaches any client; the resource bar
  never moves. Likewise `.scourge on` arms everything but `WORLD_STATE_SCOURGE_AZSHARA`
  (2260) is never sent.
- Suggested fix: port `FillInitialWorldStates` into the `SMSG_INIT_WORLD_STATES` builder
  (keyed on the entered zone) and add a `SendUpdateWorldState` fan-out invoked from
  `war_effort_progress`, the AQ transition, and a SI broadcast tick. Requires reinstating the
  capital-zone player tracking the C++ keeps in `m_warEffortWorldstatesPlayers`.
- Resolution: ported `FillInitialWorldStates` as `WorldState::fill_initial_world_states(zone_id)`
  + `ScourgeInvasion::world_state_entries` (world_state.rs); the full worldstate-id tables
  (2020/2021…, 2113, 2219/2259-2284) live there. `SMSG_INIT_WORLD_STATES` is now built by
  `session::init_world_states_packet` (session.rs) and sent populated from the world registry's
  Login handler right after `handle.enter` (world.rs ~5342), keyed on the entered zone — the
  capital-zone gate (AQ_CAPITAL_ZONES) replaces `m_warEffortWorldstatesPlayers`. `SMSG_UPDATE_WORLD_STATE`
  fan-out added via `WorldCommand::UpdateWorldStates` + `broadcast_world_states`/`send_world_states_to_capitals`
  (world.rs), invoked from `war_effort_progress` (per resource turn-in → capitals), the Phase-2
  transition (days-left → capitals, in both `war_effort_progress` and the ticker), and the SI
  broadcast tick in `orchestrate_scourge_invasion` (→ every player) plus on enable/disable.
  Shared-file gap (NOT fixed, see below): the far-teleport path in `bin/vanilla-world-server/src/server.rs:623`
  still sends an empty INIT (it predates this and lies outside ALLOWED_FILES).
- Reopened: DEEP_W0b 2026-10-19 — SMSG_INIT_WORLD_STATES is sent only from the login/worldport path. Rust zone_update never calls fill_initial_world_states or init_world_states_packet. A player who crosses into a capital on foot or by flight during the AQ War Effort, or into any zone during a Scourge Invasion, gets no initial readouts. Upstream re-inits on every real zone change. Event-gated, so minor. Proof: `reports/parity/deep_proofs/w0/world_state__WorldState_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b3-dbscripts-ai @f247f4172, merged to main): zone_update sends SMSG_INIT_WORLD_STATES (fill_initial_world_states) on a real zone change, ahead of the outdoor-pvp enter. Commit 2c3ae9d5. Test: world::tests::a_zone_change_into_a_capital_sends_its_init_world_states (RED before, GREEN after).

## F2: AQ Phase-2 tiered resource-caravan GO spawning unported [severity: major]
- C++: WorldState.cpp:730-924 (`SpawnWarEffortGos`, `ChangeWarEffortGoSpawns`,
  `ChangeWarEffortPhase2Tier`, `DespawnWarEffortGuids`, the `warEffortSpawns` table with
  `WAR_EFFORT_DB_GUID_PREFIX = 155000`, `GetResourceTier`) and the `m_phase2Tier` /
  `m_spawnedDbGuids` members. As resources fill, tiered caravan GOs (5 tiers × 5 groups ×
  2 factions) are spawned per `GetResourceTier` (10/30/50/70/90 % thresholds); during Phase 2
  the visible caravan shrinks one tier per remaining day (Update lines 513-518 +
  `ChangeWarEffortPhase2Tier`).
- Rust: MISSING. `crates/world-core/src/world_state.rs` `AhnQiraj` has no `phase2Tier`,
  no `spawnedDbGuids`, and `tick` (lines 300-312) only counts the timer down — no per-day
  tier change. `rg "phase2|WAR_EFFORT_DB_GUID|ChangeWarEffortGo|155000" crates/` → 0 hits
  (tag search: `upstream:...ChangeWarEffortGoSpawns`). The `m_phase2Tier`/`m_killedBosses`
  persistence note in the migration is partially honoured (killed bosses yes, phase2Tier
  never existed).
- Difference: the War Effort resource-progress and the transport countdown have no visible
  in-world caravan; the gather phase shows none of the scaling supply GOs and the 5-day
  transport phase doesn't visibly wind down. Observable for any live AQ event.
- Suggested fix: port the `warEffortSpawns` table + tier computation and drive GO
  spawn/despawn from `add_progress` and a Phase-2 day-tier tick; persist `phase2Tier`.
- Resolution: ported the full state machine in world_state.rs — `WAR_EFFORT_SPAWNS` (50 props,
  WAR_EFFORT_DB_GUID_PREFIX=155000), `resource_tier` (10/30/50/70/90 % via GetResourceTier),
  `resource_info`/`group_resources` (GetResourceInfo/teamResourcesMap), `change_war_effort_go_spawns`,
  `spawn_war_effort_gos`, `change_phase2_tier`, `tick_phase2_caravan`, plus the `phase2_tier` and
  `spawned_db_guids` members. `add_progress` now returns `WarEffortProgress { transition, spawned }`.
  Persisted `phase2_tier` via new migration `crates/db/migrations/characters/0028_world_event_phase2_tier.sql`
  (column added; ahn_qiraj save/load updated). Driven from `war_effort_progress` (new props) and the
  Phase-2 day-tier tick in the world-state ticker (despawns). GO placement routes through
  `WorldHandle::spawn/despawn_war_effort_go` → `WarEffortGo` map command → `Map::war_effort_go`
  (activate/deactivate by db-guid). DATA BLOCK (documented, not a logic gap): the caravan spawn rows
  (db-guid 155000+) are CMaNGOS world-DB content absent from this deployment's extracted world DB, and
  there is no spawn-by-arbitrary-db-guid API outside ALLOWED_FILES, so `Map::war_effort_go` no-ops
  until that data lands — bug-for-bug faithful (upstream's `WorldObject::SpawnGameObject(dbGuid)` would
  likewise no-op on a missing row). The tier/spawned-set bookkeeping and persistence are fully ported
  and unit-tested.
- Resolution: the `remainingDays = m_timer % DAY` modulo recorded under "Suspected upstream bug"
  below is no longer replicated. `tick_phase2_caravan` divides by a day, and entering
  TransportingResources arms `phase2_tier` at tier 5, so the caravan sheds one tier per transport
  day. Upstream bug filed as U121 in `docs/porting/UPSTREAM_BUGS.md`; fixed in cec1c2f9.
- Resolution: the missing-row no-op above is not an upstream bug. Spawning a game object whose
  spawn row is absent can only do nothing; it is a data gap, not code to fix. No UPSTREAM_BUGS entry.

## F3: SI in-progress invasions are not resumed across restart [severity: major]
- C++: WorldState.cpp:186-210 (Load) restores `m_remaining[]` per zone; lines 217-221 call
  `StartScourgeInvasion(false)` whose `OnEnable` (1589-1598) calls `ResumeInvasion`
  (1417-1445) for any zone with `remaining > 0`, re-summoning the same necropolis count —
  the invasion continues where it left off.
- Rust: `crates/world-core/src/world.rs:4039-4050` restores SI with `remaining: &[]`
  (always empty) and calls `enable()`, which re-arms *fresh* staggered timers. The
  per-zone necropolis counts are deliberately not persisted (snapshot doc at 3977-3989).
- Difference: a restart mid-invasion silently abandons every standing necropolis and starts
  the rotation over. KNOWN claims SI is "complete end-to-end + persistent"; the persistence
  is partial — battles-won and last-attack-zone survive, but live attacks do not. Player
  impact: a zone that was 2/3 cleared resets; no victory is credited for the lost progress.
- Suggested fix: persist `m_remaining[]` (the migration's `counters[]` column is free for
  the scourge row) and resume on load, or document this as an accepted reduction and update
  KNOWN to "persistent except in-progress attacks".
- Resolution: the scourge row's `counters` column now stores the six `m_remaining` necropolis
  counts (`SiSnapshot.remaining`, `spawn_scourge_invasion_save`/`load_world_state` in world.rs).
  `ScourgeInvasion::restore` is fed the loaded counts; on enable the staggered timers re-arm AND a
  resume pass (`ScourgeInvasion::zones_to_resume`) re-summons the Mouth of Kel'Thuzad for any zone
  with remaining > 0 once its continent is live, tracked one-shot via `si_resumed_zones` in
  `orchestrate_scourge_invasion` — mirroring `OnEnable`→`ResumeInvasion`.

## F4: last-attack-zone is recorded at invasion *start*, not at *clear* [severity: minor]
- C++: WorldState.cpp:1348-1359 `StartNewInvasion` only *reads* `GetLastAttackZone()` as a
  guard; `SetLastAttackZone(zoneId)` is called at WorldState.cpp:1532 inside
  `HandleActiveZone`, i.e. when the zone's last necropolis falls and the victory is banked.
- Rust: `world_state.rs:654-662` `start_invasion` sets `self.last_attack_zone = zone.zone_id`
  at spawn time.
- Difference: the "don't attack the same zone twice in a row" anti-repeat keys off the most
  recently *opened* zone in Rust vs the most recently *defeated* zone in C++. With multiple
  simultaneous invasions the two can differ, changing which zone the rotation refuses next.
  A constructible case: zones A and B both open (A then B); A is cleared. C++ now has
  lastAttackZone=A (refuses re-opening A); Rust has lastAttackZone=B (refuses B). Different
  next-attack eligibility.
- Suggested fix: move the `last_attack_zone` assignment from `start_invasion` into
  `necropolis_destroyed`'s clear branch.
- Resolution: moved (world_state.rs). `start_invasion` no longer sets `last_attack_zone`;
  `necropolis_destroyed`'s last-necropolis branch now sets it from `INVASION_ZONES[index].zone_id`,
  matching `SetLastAttackZone` in `HandleActiveZone`. Tests updated
  (`an_invasion_arms_three_necropolises_and_clears_for_a_victory` now asserts last-attack-zone is 0
  before clear and 440 after).

## F5: zone re-attack cadence is 6h vs upstream 45–60 min [severity: minor]
- C++: scourge_invasion.h:281-284 `ZONE_ATTACK_TIMER_MIN/MAX = 45..60 min` (and city
  `CITY_ATTACK_TIMER_MIN/MAX = 45..60 min`), used by `HandleActiveZone` (1515-1516) and
  `StartNewCityAttackIfTime` (1343).
- Rust: `world.rs:4645` `SI_NEXT_ATTACK_MS = 6 * 60 * 60 * 1000` (6 hours) for the zone
  re-arm, and `world.rs:4651` `SI_CITY_ATTACK_MS = 52 min` for cities (the city value is in
  range; the doc comment even admits the zone value is "unconfirmed"). The per-tick fixed
  cadence also replaces the C++ `urand(MIN, MAX)` randomisation.
- Difference: cleared zones re-attack six times slower than retail and with no jitter.
  Observable pacing change across a full invasion. (City cadence is fine.)
- Suggested fix: set the zone re-arm to a `rand_range(45*60_000 .. 60*60_000)` window to
  match `ZONE_ATTACK_TIMER_MIN..MAX`.
- Resolution: replaced `SI_NEXT_ATTACK_MS = 6h` with `si_next_attack_ms()` =
  `rand::rng().random_range(45*60_000..=60*60_000)` (world.rs), used by `si_necropolis_destroyed`'s
  clear branch — matching `urand(ZONE_ATTACK_TIMER_MIN, ZONE_ATTACK_TIMER_MAX)`. City cadence
  (`SI_CITY_ATTACK_MS`) left as-is (already in range).

## F6: Silithus boss-dead game events not fired on entering the 10-hour war [severity: minor]
- C++: WorldState.cpp:698-706 `StartWarEffortEvent` for `PHASE_4_10_HOUR_WAR` starts
  `GAME_EVENT_ASHI_DEAD`/`REGAL_DEAD`/`ZORA_DEAD` (125/126/127) for each colossus already in
  `m_killedBosses`, so an already-killed colossus stays dead when the war phase spawns; and
  `SetSilithusBossKilled` (926-937) fires the matching event immediately on kill.
- Rust: `world.rs:1661-1668` `set_silithus_boss_killed` only sets the bit + persists; it
  never `set_event_active`s the 125/126/127 events, and `toggle_aq_phase_events` (4770-4778)
  only swaps the 120-124 phase events. The 125/126/127 ids are absent.
- Difference: a colossus killed before the war re-spawns alive when Phase 4's DB spawns load
  (the boss-dead event that would suppress it never starts). Edge-case, but a real
  state/visual divergence for the ten-hour war.
- Suggested fix: fire the per-boss dead event in `set_silithus_boss_killed` and re-assert
  the set in the Phase-4 arm of `toggle_aq_phase_events`.
- Resolution: `SilithusBoss::dead_event` (125/126/127), `::all`, `::killed_in` added (world_state.rs).
  `set_silithus_boss_killed` now `set_event_active`s the boss's dead event on kill (world.rs).
  `toggle_aq_phase_events` gained a `killed_bosses` arg: entering Phase 4 re-asserts the dead event
  for each killed colossus; leaving Phase 4 stops all three — mirroring
  `Start`/`StopWarEffortEvent`'s `m_killedBosses` arms. All four callers updated to pass the mask.

# Suspected upstream bug
- `WorldState::Update`'s Phase-2 arm computes `remainingDays = m_timer % (DAY * IN_MILLISECONDS)`
  using modulo, not division — so it is the *sub-day remainder in ms*, not the day count, that is
  compared against `m_phase2Tier` and passed to `ChangeWarEffortPhase2Tier`. This looks like it
  should be `/`. Replicated verbatim in `AhnQiraj::tick_phase2_caravan` (world_state.rs) with a
  comment; not "fixed" — bug-for-bug per the porting contract.

Resolution: no longer replicated; `tick_phase2_caravan` divides by a day. Filed as U121 in
`docs/porting/UPSTREAM_BUGS.md`; fixed in cec1c2f9.

# Shared-file change needed (outside ALLOWED_FILES — dispatcher to apply)
- `bin/vanilla-world-server/src/server.rs:623` (`worldport_packets` far-teleport caller) still emits
  an *empty* `SMSG_INIT_WORLD_STATES` in the before-add burst. The login path now sends the populated
  INIT from the world registry's Login handler, but a far teleport does not pass through that handler.
  To close it faithfully, the teleport path should also send the populated INIT after the destination
  map enter — e.g. route it through the same registry mechanism, or have `WorldHandle` expose an async
  `fill_initial_world_states(zone)` query the teleport caller awaits. This is a pre-existing gap (the
  INIT was already empty) and is not a regression introduced here.

# Acknowledged divergences
- SI necropolis kill credited event-driven in `necropolis_destroyed` rather than via the
  C++ self-cast `SPELL_ZAP_NECROPOLIS` HP/armor model (scourge_invasion.rs:135-168, world.rs
  comment 1670-1678) — same outcome (3 shards → zone -1 necropolis → victory at 0). Verified.
- SI `enable()` staggered 5-min timer ladder replaces C++'s `std::shuffle` of invasion-point
  order (StartScourgeInvasion 1044-1054). Both achieve "don't start every zone on the same
  tick"; the observable randomness differs but the note doesn't claim shuffle fidelity. OK.
- `active_zones()` = count of `remaining > 0` vs C++ `GetActiveZones` = pending + live-mouth
  count. Functionally equivalent for the `> 1` guard. OK.
- Resource Horde-copy index→total mapping (`index - 5`) matches C++ exactly
  (world_state.rs:158-168 vs WorldState.cpp:417-419, 645-646, 653, 985). Verified.
- Per-AI cosmetics KNOWN flags as omitted (Pallid storm weather, doom-saying yells, guard
  LoS auto-aggro) confirmed omitted with comments in scourge_invasion.rs. OK.
- Emerald Dragons + Love-Is-In-The-Air are in WorldState.cpp but out of this slice's scope
  (not AQ/SI); not audited beyond noting they are also unported (see coverage gaps).

# Deferred (tracked)
None — KNOWN lists no "Missing — owners" items for AQ/SI; it asserts both complete, so the
gaps above are findings against the completeness claim, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC/KNOWN says SI is "complete end-to-end + persistent"; F1 (no client
  broadcast) and F3 (in-progress attacks not persisted) contradict "complete" and
  "persistent" respectively. The migration `0019` header documents `phase2Tier` persistence
  ("phase = state, killed_bosses = battles won…") but no `phase2Tier` field exists in the AQ
  model (F2) — the comment overstates what is stored.
- KNOWN says AQ War Effort is "complete + persistent"; the resource→gong→gate *stage logic*
  is, but the visible caravan GO machinery (F2) and the client UI (F1) are not — "complete"
  should be qualified to the state machine, not the full event.
- All provenance tags I checked point at the right symbols/files; constant *values* verified
  against WorldState.h / WorldStateDefines.h / scourge_invasion.h (no MOVEFLAG-style
  mis-copied constants found in this slice).

# Out of scope
- Eluna/PlayerBot/SOAP/AHBot/etc.: none encountered.
- Emerald Dragons (WorldState.cpp:571-630) and Love-Is-In-The-Air (280-335, 480-488,
  1706-1718): in-file but outside the AQ/SI slice; both appear unported in Rust
  (`m_emeraldDragons*`, `m_loveIsInTheAir*` have no counterpart). Noted as non-AQ/SI coverage
  gaps per the dispatch, not findings.

# Coverage
- C++ symbols in slice (AQ + SI): AQ — Load/Save arms, AddWarEffortProgress,
  HandleWarEffortPhaseTransition, Start/StopWarEffortEvent, SpawnWarEffortGos,
  ChangeWarEffortGoSpawns, ChangeWarEffortPhase2Tier, DespawnWarEffortGuids,
  GetResourceTier/Info/CounterAndMax, SetSilithusBossKilled, AhnQirajData::GetData/
  GetDaysRemaining, FillInitialWorldStates(AQ). SI — SetScourgeInvasionState,
  Start/StopScourgeInvasion, ScourgeInvasionData ctor/Reset/GetData, AddBattlesWon,
  HandleDefendedZones, StartZoneEvent, StartNew{Invasion,CityAttack}{,IfTime}, ResumeInvasion,
  HandleActiveZone, OnEnable/OnDisable, GetActiveZones, GetTimerIdForZone, the SI Update arm,
  BroadcastSIWorldstates, FillInitialWorldStates(SI), the SI Load/Save arms.
  Mapped via tags/clear counterparts: the pure state machines (world_state.rs), the drivers
  (world.rs orchestrate_scourge_invasion / si_necropolis_destroyed / toggle_aq_phase_events /
  apply_scourge_defended_zones / load_world_state / spawn_*_save / spawn_world_state_ticker),
  and the content AI (war_effort.rs, scourge_invasion.rs).
  Missing: FillInitialWorldStates + SendUpdateWorldState (F1), the Phase-2 GO tier machinery
  (F2), ResumeInvasion persistence (F3), the 125-127 boss-dead events (F6); plus
  HandlePlayerEnter/LeaveZone capital tracking (subsumed by F1).
- Delegated (wow_srp/gtker): none in this slice. `SMSG_INIT_WORLD_STATES` /
  `SMSG_UPDATE_WORLD_STATE` are gtker typed messages; no golden test needed for layout, but
  the INIT body is sent empty (F1) and UPDATE is never sent.
- Tests run: `cargo nextest run -p world-core world_state` → 15 passed, 0 failed. The
  implemented surface (phase rolls, resource totals, milestone tiers, restore round-trips,
  timer firing) is well covered; no test exercises client broadcast (consistent with F1) or
  Phase-2 GO tiers (consistent with F2).
