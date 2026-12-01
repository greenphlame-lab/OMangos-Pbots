---
area: taxi
slice: taxi__Taxi — Taxi.cpp/Taxi.h, TaxiHandler.cpp, Player::ActivateTaxiPathTo/TaxiFlightResume, taximask helpers, SMSG_NEW_TAXI_PATH/SHOWTAXINODES/TAXINODE_STATUS/ACTIVATETAXIREPLY
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1 source-node existence/reach gate landed 2026-08-01)
checked: 2026-08-01
---

# Summary
The implemented taxi surface is faithful to the 1.12 reference. The upstream
runtime is a redesigned multi-route `Taxi::Tracker`/`Atlas` flight model; the
Rust port collapses it to a flat node chain driven by per-leg landing timers
that park at each leg node — exactly the architecture translation KNOWN
documents, with per-tick position carry and reputation fare discounts as
named deferrals. All four wire opcode numbers (0x1A9/0x1AB/0x1AE/0x1AF), the
`ActivateTaxiReply` enum values, the taximask bit math, the `MountCreatureID`
team indexing, and the `startingTaxiMask` column all match upstream byte-for-byte,
and the hand-serialized SMSG bodies are pinned by a passing golden test. Two
minor, untracked anti-cheat/fidelity gaps were found (omitted start-node
distance/existence guard; missing single-team mount-display fallback); neither
changes observable behavior for a legitimate client. No critical or major
findings.

# Findings

## F1: start-node distance / existence guard dropped on activation [severity: minor]
- C++: src/game/Entities/Player.cpp:17293-17321 (`Player::ActivateTaxiPathTo`) —
  looks up `nodes[0]` in `sTaxiNodesStore` (→ `ERR_TAXINOSUCHPATH` if absent),
  then, when the node carries a position, rejects with `ERR_TAXITOOFARAWAY` if
  the player is on another map or farther than `2*INTERACTION_DISTANCE` from it,
  and with `ERR_TAXIUNSPECIFIEDSERVERERROR` if a taxi-master activation hits a
  position-less node.
- Rust: crates/world-core/src/world.rs:21716-21800 (`activate_taxi`) — validates
  node-known, fare, alive/combat, not-already-flying, and that every leg route
  exists, but never checks the player's distance to `nodes[0]` and explicitly
  drops the npc (`let _ = npc;`). `ERR_TAXINOSUCHPATH` is only raised for a
  missing *route*, never a missing source *node*.
- Difference: a modified client could activate a flight whose first node it is
  not standing next to (or on a different map). A legitimate client always opens
  the flight map at the node it stands on, so no observable difference in normal
  play; the gap is anti-cheat hardening only.
- Suggested fix: before charging, look up `nodes[0]` position via
  `dbc.taxi_node_position`, reject far/cross-map with `ERR_TAXITOOFARAWAY`.
- Resolution (2026-08-01): `activate_taxi` now runs the source-node gate after the
  already-flying check and before the fare loop, through a new pure predicate
  `taxi_start_check(node, rider_map, rider_pos, taxi_master) -> TaxiStart`
  (`crates/world-core/src/world/taxi_state.rs:293`; call site `:372`; the stale
  `let _ = npc;` line is deleted). Missing `TaxiNodes.dbc` row → `ERR_TAXINOSUCHPATH`
  (2); wrong map or out of reach → `ERR_TAXITOOFARAWAY` (4); a position-less node on a
  taxi-master activation → `ERR_TAXIUNSPECIFIEDSERVERERROR` (1). All three reply codes
  read off `SharedDefines.h:1922-1936` by value. `npc != ObjectGuid::default()` stands
  in for upstream's `npc != nullptr` taxi-master case.
- **Suspected upstream bug (replicated):** upstream compares a **squared** distance
  against `(2 * INTERACTION_DISTANCE) * (2 * INTERACTION_DISTANCE) *
  (2 * INTERACTION_DISTANCE)` — the bound is **cubed** (1000), not squared (100), so
  the gate really admits `sqrt(1000) ≈ 31.6` yd instead of the 10 yd its name implies
  (`Player.cpp:17303-17310`). Kept bug-for-bug and pinned by
  `the_reach_test_keeps_upstreams_cubed_constant`.
- Reachability (measured, not estimated): `data/dbc/TaxiNodes.dbc` holds 85 rows, of
  which **3 carry no position** (ids 50, 51, 81) and so hit the server-error/allow
  arm. Joining the other 82 against the 61 live `creature` spawns whose
  `creature_template.npcflags & 8` (FLIGHTMASTER): **every flight master stands within
  7.1 yd of the node it serves** (max 7.1, none above 10). The gate therefore refuses
  no legitimate activation — including the bot travel executor's, which only calls
  `activate_taxi` with a master inside `INTERACTION_DISTANCE` (5 yd), i.e. ≤ 12.1 yd
  from the node. Had the "obvious" 10 yd radius been used instead of upstream's cubed
  constant, that margin would have been a live behaviour change.
- Fail-first transcript (the predicate stubbed to today's ungated behaviour,
  `cargo nextest run -p world-core -E 'test(taxi_state)'`):

  ```
  FAIL [0.003s] (1/4) world::taxi_state::tests::boarding_away_from_the_source_node_refuses_the_flight
  FAIL [0.003s] (2/4) world::taxi_state::tests::an_unknown_source_node_refuses_the_flight
  FAIL [0.003s] (3/4) world::taxi_state::tests::a_position_less_node_only_flies_without_a_flight_master
  FAIL [0.004s] (4/4) world::taxi_state::tests::the_reach_test_keeps_upstreams_cubed_constant
  Summary [0.005s] 4 tests run: 0 passed, 4 failed, 1169 skipped
  ```

  After the fix:

  ```
  PASS [0.003s] (1/4) world::taxi_state::tests::boarding_away_from_the_source_node_refuses_the_flight
  PASS [0.003s] (2/4) world::taxi_state::tests::the_reach_test_keeps_upstreams_cubed_constant
  PASS [0.003s] (3/4) world::taxi_state::tests::a_position_less_node_only_flies_without_a_flight_master
  PASS [0.003s] (4/4) world::taxi_state::tests::an_unknown_source_node_refuses_the_flight
  Summary [0.004s] 4 tests run: 4 passed, 1173 skipped
  ```
- Resolution: FIXED — re-verified 2026-08-03, INCLUDING the load-bearing suspected-upstream-bug
  detail, which is the only part that could have made this a wrong close.
  THE CUBE-VS-SQUARE BUG IS REAL AND WAS READ IN THE ORACLE, not inferred. `Player::ActivateTaxiPathTo`
  (Player.cpp:17236), at :17306-17310:
  `if (node->map_id != GetMapId() || (node->x - GetPositionX())*(node->x - GetPositionX()) +
  (node->y - GetPositionY())*(node->y - GetPositionY()) + (node->z - GetPositionZ())*(node->z -
  GetPositionZ()) > (2 * INTERACTION_DISTANCE) * (2 * INTERACTION_DISTANCE) * (2 *
  INTERACTION_DISTANCE))` — a SQUARED distance compared against a CUBED bound. With
  `INTERACTION_DISTANCE = 5.0f` (ObjectDefines.h:25) the bound is 1000, so the effective radius is
  sqrt(1000) ~= 31.6 yd, not the 10 the constant reads as. "Correcting" it to a literal 10 yd would
  have been the behaviour change.
  The surrounding ladder matches too: a missing node -> `ERR_TAXINOSUCHPATH` (Player.cpp:17297-17301),
  a position-less node that still has an `npc` -> `ERR_TAXIUNSPECIFIEDSERVERERROR` (:17317-17321).
  Port reproduces it bug-for-bug: `taxi_start_check` at
  crates/world-core/src/world/taxi_state.rs:307 with `reach * reach * reach` at :329; call site
  :386-396 mapping the three outcomes to codes 2 / 4 / 1 (constants at :349-352). Four tests:
  `an_unknown_source_node_refuses_the_flight` (:482), `boarding_away_from_the_source_node_refuses_the_flight`
  (:492), `the_reach_test_keeps_upstreams_cubed_constant` (:511) and
  `a_position_less_node_only_flies_without_a_flight_master` (:528).
  Measurements re-derived 2026-08-03: TaxiNodes.dbc has 85 rows of which exactly THREE are
  position-less — nodes 50, 51 and 81, matching the doc comment at taxi_state.rs:524 — and there are
  61 flight masters, all within 7.1 yd of their nearest same-map positioned node (51 of them within
  5 yd; the max is Ariena Stormfeather at 7.1). So the widened radius refuses nothing legitimate.
  ONE LEDGER CORRECTION: the flight-master count in the row cannot be reproduced with `npcflag &
  8192` — that is the TBC+ bit and yields 46 here. Vanilla's `UNIT_NPC_FLAG_FLIGHTMASTER` is
  0x00000008 (SharedDefines.h:513); `npcflags & 8` gives 61 spawns over 61 distinct entries, which is
  the figure the row quotes.
- Resolution: the cubed bound is kept, but it is no longer described as a mirrored upstream bug.
  vMaNGOS ships the same bound, and a literal 10 yd radius would refuse legitimate boards from a
  master standing up to 7.1 yd from its node. Comments reworded in 8f0be012. No UPSTREAM_BUGS entry.

## F2: taxi-mount display has no other-team fallback [severity: minor]
- C++: src/game/Globals/ObjectMgr.cpp:6496-6531 (`GetTaxiMountDisplayId`) — for
  ALLIANCE uses `MountCreatureID[1]` and falls back to `[0]` when zero (and the
  mirror for HORDE), then resolves the creature through `creature_template` →
  `Creature::ChooseDisplayId` → `GetCreatureModelRandomGender`.
- Rust: crates/dbc/src/lib.rs:370-378 (`taxi_mount_creature`) reads only the
  player's own team slot and returns `None` when it is zero — no cross-team
  fallback — and crates/world-core/src/world.rs:21769-21780 reads `displayid1`
  straight from `creature_template` (no `ChooseDisplayId`/gender model
  resolution).
- Difference: at a node that only defines the *other* team's `MountCreatureID`,
  the rider flies with no mount model (`mount_display == 0` → no mount update),
  where upstream would still mount them. Real vanilla taxi nodes generally
  populate both team slots, so this is rarely reachable; the `displayid1`
  simplification is cosmetic (taxi mounts use a single fixed display id).
- Suggested fix: in `taxi_mount_creature`, fall back to the opposite team's slot
  when the player's slot is zero.
- Resolution: FIXED — re-verified 2026-08-03. Both halves are present, and the index convention
  was checked against the oracle because an off-by-one here is a silent wrong-mount bug.
  `ObjectMgr::GetTaxiMountDisplayId` (ObjectMgr.cpp:6504-6515) is
  `if (team == ALLIANCE) { mount_entry = node->MountCreatureID[1]; if (!mount_entry) mount_entry =
  node->MountCreatureID[0]; } else if (team == HORDE) { mount_entry = node->MountCreatureID[0]; if
  (!mount_entry) mount_entry = node->MountCreatureID[1]; }` — so index **1 is Alliance**, index **0
  is Horde**, each falling back to the other when zero.
  The port maps that correctly: crates/dbc/src/lib.rs:812-824 does `let team = usize::from(alliance);`
  so Alliance = 1 -> `pick(1).or_else(|| pick(0))` and Horde = 0 -> `pick(0).or_else(|| pick(1))`,
  with `pick` filtering a zero entry (`.filter(|&m| m != 0)`) to mirror the `if (!mount_entry)` guard.
  NO OFF-BY-ONE. Spot-checked against the DBC itself: node 2 (Stormwind) has
  `MountCreatureID = [0, 541]` and node 17 (Hammerfall) `[2224, 0]` — an Alliance-only and a
  Horde-only node respectively, consistent with that convention.
  Display roll: the `wow_dbc` field is misnamed `mount_creature_display_info` but holds a creature
  ENTRY, and the port treats it as one — taxi_state.rs:432-433 and :459-461 both pass it to
  `entities::fetch_rolled_display_id` (crates/world-core/src/entities/creature_stats.rs:815), which
  does the weighted `displayid1..4` pick plus the gender roll, matching the oracle's
  `Creature::ChooseDisplayId` + `GetCreatureModelRandomGender` tail (ObjectMgr.cpp:6518-6528). No
  direct `displayid1` read remains in taxi_state.rs. This also closes the taxi half of
  world__ObjectMgr_gameplay_helpers#F3.

# Acknowledged divergences
- Multi-route `Tracker`/`Atlas`/`Roadmap` machinery (Taxi.cpp, Taxi.h) modeled
  as a flat `TaxiFlight { from, nodes, leg_end, leg_ms }` with per-leg landing
  timers (world.rs:21804-21931). KNOWN documents this; the observable behavior —
  fly the node chain as one-shot Catmull-Rom splines, dismount/persist/refresh on
  landing — is preserved.
- Fare charged as the summed total up-front (world.rs:21753-21796) vs upstream's
  per-leg `m_cost` accumulation charged at `Prepare`; identical total. KNOWN
  acknowledges this.
- `CMSG_MOVE_SPLINE_DONE` read and ignored (server.rs:2112-2117) mirrors
  `HandleMoveSplineDoneOpcode`'s "TODO" no-op.
- taximask bit math `(node-1)/32`, `1<<((node-1)%32)` (world.rs:1972-1982)
  matches `IsTaximaskNodeKnown`/`SetTaximaskNode` (Player.h:761-777); persisted as
  eight LE words; fresh-char seeding from `startingTaxiMask` (col 14, world.rs
  :34580-34597) matches `PlayerTaxi::InitTaxiNodes`.
- First-contact learn → `SMSG_NEW_TAXI_PATH` + `SMSG_TAXINODE_STATUS(1)`
  (world.rs:21677-21708) matches `SendLearnNewTaxiNode`; later contact →
  `SMSG_SHOWTAXINODES` matches `SendTaxiMenu`+`AppendTaximaskTo`.
- Resume-at-login from persisted `taxi_path` (world.rs:34567-34578, disconnect
  capture 34844-34860) reflects `LoadFromDB`'s resume + `ContinueTaxiFlight`,
  parking the saved position at the current leg's source node.
- Opcode dispatch for `CMSG_ACTIVATETAXI` (2-node) and `CMSG_ACTIVATETAXIEXPRESS`
  (node list) both route through `activate_taxi`, whose `.all(taxi_known)` check
  matches the express handler's per-node `ERR_TAXINOTVISITED` reject.

# Deferred (tracked)
- Per-tick position carry along the spline (flight parks at leg nodes rather than
  interpolating) — KNOWN "Missing — owners (DEFERRED)".
- Reputation fare discounts (`GetReputationPriceDiscount`, applied in
  `ActivateTaxiPathTo`/`Tracker::AddRoute` via `discountMulti`) — KNOWN
  "Missing — owners (DEFERRED)". Rust sums undiscounted leg prices.

# Ledger & tag discrepancies
- None material. Provenance tags spot-checked against upstream and correct:
  `taxi_flight_move`'s `TAXI_FLIGHT_SPEED = 32.0` matches MoveSplineFlag.h /
  PathMovementGenerator; spline `Flying = 0x200`, `Runmode = 0x100`
  (crates/wire/src/lib.rs:349-350) match MoveSplineFlag.h:45-46; SMSG opcode
  numbers match Opcodes.cpp:453-459; `ActivateTaxiReply` constants in
  `activate_taxi` match SharedDefines.h:1922-1937; `startingTaxiMask` is
  ChrRaces column 14 (DBCStructure.h) as the tag claims.

# Out of scope
- src/modules/PlayerBots/playerbot/strategy/actions/TaxiAction.cpp,
  RememberTaxiAction.cpp (PlayerBot — MAPPING.md "Do NOT port").
- LuaEngine taxi methods (Eluna — "Do NOT port").

# Coverage
- C++ symbols in slice: TaxiHandler (HandleTaxiNodeStatusQuery, SendTaxiStatus,
  HandleTaxiQueryAvailableNodes, SendTaxiMenu, SendLearnNewTaxiNode,
  SendActivateTaxiReply, HandleActivateTaxi/Express, HandleMoveSplineDone);
  Taxi::Tracker (Save/Load/SetState/AddRoute(s)/Prepare/Clear/UpdateRoute/Trim);
  Player::ActivateTaxiPathTo(x2)/TaxiFlightResume/TaxiFlightInterrupt/
  OnTaxiFlight*; PlayerTaxi taximask helpers; ObjectMgr::GetNearestTaxiNode/
  GetTaxiPath/GetTaxiMountDisplayId — all located via `upstream:` tags + RUST_HINT.
  Mapped: all handlers + helpers; the Tracker internals are intentionally
  collapsed (acknowledged architecture translation), not 1:1 symbols.
- Delegated (wow_srp/gtker): SMSG bodies are hand-serialized in crates/wire (the
  typed flying-spline writer is unusable for taxi — documented); golden test
  `wire::tests::taxi_bodies_match_the_reference_layout` covers
  TAXINODE_STATUS/SHOWTAXINODES/ACTIVATETAXIREPLY and PASSED;
  `flying_monster_move_carries_full_vectors` covers the spline body and PASSED.
- Tests run: `cargo nextest run -p wire` → 8/8 passed; `cargo nextest run -p
  world-core` → 298/298 passed (8 skipped).
