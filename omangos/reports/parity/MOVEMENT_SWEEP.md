---
area: movement (player movement opcode relay, MovementInfo serialization, fall damage, speed acks) + transports (Transports.cpp passenger movement / path stepping / cross-map)
slice: MovementHandler.cpp (HandleMovementOpcodes/ProcessMovementInfo/HandleMoverRelocation/HandleForceSpeedChangeAckOpcodes/HandleMoveTimeSkipped/HandleMoveWorldportAck/HandleMoveTeleportAck); Unit.cpp MovementInfo::Read/Write + SetSpeedRate; Object.h MovementFlags; Player.cpp HandleFall/UpdateFallInformationIfNeed; Transports.cpp (Transport::Update, CalculateSegmentPos, AddPassenger/RemovePassenger, UpdatePassengerPosition, CalculatePassengerPosition/Offset, TeleportTransport, UpdateForMap)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY
checked: 2026-06-21
---

# Summary
The movement relay, MovementInfo byte layout, fall-damage curve, and the entire big-transport
(boat/zeppelin) passenger/path subsystem are faithful to the 1.12 oracle. The two findings from
the prior `movement__MovementHandler.md` audit that were rated MAJOR — fall damage entirely
missing, and the `z < -500` under-the-map void kill missing — are now BOTH IMPLEMENTED and
match the oracle math (`apply_fall_effects`/`handle_fall`/`fall_damage`, wired into
`move_player`). The MOVEFLAG_ONTRANSPORT=0x0200_0000 value and the CREATE_OBJECT-not-CREATE_OBJECT2
transport rule have NOT regressed (verified against Object.h and the create writer). The transport
timetable (clock advance, `CalculateSegmentPos` accel/brake physics, `CalculatePassengerPosition`
deck rotation, cross-map teleport-with-riders, visibility flip) is a faithful translation of
`Transport::Update`/`UpdateForMap` into the documented shared-epoch architecture. Remaining gaps
are small: `CMSG_MOVE_TIME_SKIPPED` is unhandled (untracked, minor), inbound moves still lack an
`IsValidMapCoord` corruption-safety guard (minor), the forced-speed-change order counter is a
constant 0 (anticheat-adjacent, dormant), and Safe Fall (SPELL_AURA_SAFE_FALL) height reduction
is not modeled (no <=12 aura applies it). The ctime->stime relay restamp and the fall_time-as-f32
type are already documented in `wire__MovementInfo.md` and are NOT re-reported here.

# Findings

## F1: CMSG_MOVE_TIME_SKIPPED is unhandled (untracked gap) [severity: minor] — ACTIVE
- C++: `MotionGenerators/MovementHandler.cpp:776-801` (`HandleMoveTimeSkippedOpcode`) reads
  `guid` + `timeSkipped`, accumulates `mover->m_movementInfo.stime/ctime += timeSkipped`, and
  relays `MSG_MOVE_TIME_SKIPPED` (packed mover guid + the u32) to set-except-self.
- Rust: MISSING. The opcode (0x2CE) is not in `movement_relay` (`bin/vanilla-world-server/src/server.rs:2935-2957`),
  has no dedicated arm, and is not in `is_movement_opcode` — it falls through to the gtker
  fallback parse and then the `"unhandled in-world opcode"` warn branch (server.rs:2885). No
  hit for `TIME_SKIPPED`/`time_skipped` in either crate.
- Difference: clients near a heavily-throttled (lagging) player never receive the time-skip
  relay, so their client-side extrapolation of that mover can drift. The stime/ctime
  accumulation is moot given the documented Do-NOT-apply restamp-skip, but the *relay* is a
  real observable gap, plus the warning is spammed once per lag burst. Not on KNOWN's
  "Missing — owners" list for any movement/protocol subsystem.
- Suggested fix: add a `CMSG_MOVE_TIME_SKIPPED` arm that relays `MSG_MOVE_TIME_SKIPPED`
  (packed mover guid + the u32) to nearby players; stime/ctime accumulation can be omitted with
  a note (the restamp is already skipped). Do NOT apply.
- Resolution: FIXED — re-verified 2026-08-03. The opcode is dispatched at
  bin/vanilla-world/src/server.rs:2978 (the ledger's ~:2927 has drifted):
  `ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(skipped) => { map.move_time_skipped(player_guid,
  ObjectGuid::from_raw(skipped.guid.guid()), skipped.lag); }`.
  The relay body is `time_skipped_relay_body` at crates/world-core/src/world.rs:512 —
  `write_packed_guid(mover.raw(), &mut body); body.extend_from_slice(&skipped.to_le_bytes());` — and
  the handler `move_time_skipped` (world.rs:60003) returns early unless
  `mover == self.client_mover(player_guid)`, then sends `MSG_MOVE_TIME_SKIPPED` to
  `players_near_pos_except(mover, player_guid)`.
  Oracle checked side by side (MovementHandler.cpp:776-801):
  `if (mover == nullptr || guid != mover->GetObjectGuid()) return; ... WorldPacket
  data(MSG_MOVE_TIME_SKIPPED, 16); data << mover->GetPackGUID(); data << timeSkipped;
  mover->SendMessageToSetExcept(data, _player);` — so the port has the same mover guard, the same
  packed-guid + u32 body, and correctly centres the broadcast on the MOVER while excluding the
  sender.
  Opcode numbers verified BY NUMBER against Opcodes.h: inbound `CMSG_MOVE_TIME_SKIPPED` = 0x2CE
  (:756), relayed `MSG_MOVE_TIME_SKIPPED` = 0x319 (:831); the port carries 0x0319 at world.rs:428.
  Pinned twice: `move_time_skipped_is_dispatched` (bin/vanilla-world/src/server.rs:5152 — a
  source-text assertion on `in_world_dispatch_body()`, weak but present) and the stronger byte-level
  `time_skipped_relay_is_a_packed_guid_and_the_delta` (world.rs:70078), which asserts the packed-guid
  mask byte and the 0x0319 opcode. The dispatch test was green 2026-08-03.
  Two upstream statements are deliberately unported and documented at world.rs:59995-59998:
  `m_movementInfo.stime/.ctime +=` and `m_anticheat->TimeSkipped`, both dead in a stock build.

## F2: No IsValidMapCoord guard on inbound movement [severity: minor] — ACTIVE
- C++: `MovementHandler.cpp:684-713` (`VerifyMovementInfo`) rejects the packet when
  `MaNGOS::IsValidMapCoord(pos.x,y,z,o)` fails (and likewise the transport-relative sum) BEFORE
  any relocation, called from `ProcessMovementInfo` (line 808).
- Rust: only the transport-offset 50/50/100 size gate (`transport_offset_is_sane`,
  `server.rs:2896`) is ported. `move_player` (`crates/world-core/src/world.rs:54311`) writes any
  position via `update_position` with no finite/bounds check (no `is_finite`/`IsValidMapCoord`
  hit on the move path; the only `is_finite` in world.rs is in flight-time math at 56036).
- Difference: a NaN or out-of-bounds position from a malformed/hostile client is written
  straight into the entity and broadcast, where the oracle drops the packet. This is a
  corruption/DoS-safety backstop (network handler must not trust input), distinct from the
  speed/cheat heuristics that KNOWN/MAPPING defer to the out-of-scope anticheat. Concrete
  input: a movement packet with `pos.x = f32::NAN` is relocated and fanned out to observers.
- Suggested fix: reject the move when any of x/y/z/o is non-finite or outside map bounds before
  `update_position`, mirroring `IsValidMapCoord`. Do NOT apply.
- Resolution: FIXED in `bin/vanilla-world/src/server.rs` only — `world.rs` deliberately untouched,
  because the faithful home is `WorldSession::VerifyMovementInfo` (`MovementHandler.cpp:684-713`),
  which rejects on `MaNGOS::IsValidMapCoord` BEFORE the transport gate and again on the transport sum.
  The port had only the 50/50/100 size gate.
  Constants by number from `GridDefines.h`: `SIZE_OF_GRIDS 533.33333f` x `MAX_NUMBER_OF_GRIDS 64`,
  `MAP_HALFSIZE = MAP_SIZE/2`. The real predicate is `std::isfinite(c) && fabs(c) <= MAP_HALFSIZE - 0.5`;
  because `float * 64 / 2` is exact the bound is **17066.166015625**, compared in f64 to mirror C++'s
  float->double promotion on the `- 0.5`. Only x/y are bounded; z and o are finiteness-only.
- Extra faithfulness fix in the same function, found while porting: `transport_offset_is_sane` was
  spelled `x <= 50 && y <= 50 && z <= 100`, the INVERSE of upstream's `x > 50 || y > 50 || z > 100`.
  Those differ on NaN — upstream lets a NaN offset past the size gate and catches it on the
  `IsValidMapCoord` sum. Re-spelled as the rejection.
- Evidence: two RED transcripts (`left: Ok(()), right: Err(InvalidMapCoord)` for a NaN x, and for a
  deck-local offset whose SUM leaves the map); four green after.
- Bot hazard checked two independent ways, since a guard that rejects a legitimate bot coordinate
  would freeze the fleet. (1) Reachability: `handle_in_world` has exactly one caller, the TCP session
  loop; bots have no session and `bot_travel_exec.rs` drives movement through `MapAccess` inside
  world-core, never building a `ClientOpcodeMessage`, so the guard cannot see a bot coordinate.
  (2) Measured value range, not assumed: `max(abs(position_x/y))` is 16320.20 / 16243.60 over
  `vanilla.creature` and 14982.16 / 7882.46 over `vanilla.ai_playerbot_named_location` — every one at
  least 746 yards inside the bound. `real_world_and_bot_travel_positions_are_accepted` pins the dwarf
  start, a real travel target, and the furthest content spawn magnitudes plus their mirrors.

# Acknowledged divergences
- FALL DAMAGE now implemented and faithful (prior MAJOR finding, FIXED): `handle_fall` +
  `fall_damage` (`world.rs:53413`, `world.rs:55934`) reproduce
  `damageperc = 0.018*z_diff - 0.2426` with the `z_diff >= 14.57` floor, the single
  `(uint32)(damageperc * maxHealth * rate)` truncation, then the `min(maxHealth)` clamp —
  matching `Player::HandleFall` (`Player.cpp:19737-19779`) including ordering (truncate first,
  clamp after). Exemptions ported: GM, Feather Fall (105), Hover (106). Unit tests pin the
  14.57 floor, a mid-range value (30yd -> 297), and the rate fold. Apex tracking (`fall_apex`,
  `apply_fall_effects`) keeps the highest Z like `m_lastFallZ`/`UpdateFallInformationIfNeed`.
- UNDER-THE-MAP VOID KILL now implemented (prior MAJOR finding, FIXED): `apply_fall_effects`
  (`world.rs:53393-53397`) applies a max-health kill when `position.z < -500.0`, matching
  `HandleMoverRelocation`'s `z < -500.0f` `EnvironmentalDamage(DAMAGE_FALL_TO_VOID, maxHealth)`
  (`MovementHandler.cpp:739-767`).
- MovementInfo Read/Write byte layout: `read_movement_info`/`write_movement_info`
  (`crates/wire/src/lib.rs:88-174`) match `MovementInfo::Read/Write` (`Unit.cpp:224-306`):
  flags, ctime/pos/o, then the flag-gated blocks in order ONTRANSPORT (RAW u64 guid + Vec3 + o,
  NO timestamp) -> SWIMMING (pitch) -> fallTime -> JUMPING (zspeed,cosAngle,sinAngle,xyspeed)
  -> SPLINE_ELEVATION (u_unk1). Verified field-by-field on both sides this pass.
- MOVEFLAG_ONTRANSPORT = 0x0200_0000 (`lib.rs:37`) STILL matches `Object.h:775` exactly (the
  documented incident value) — NO regression. SWIMMING 0x00200000 (Object.h:770), JUMPING
  0x00002000 (Object.h:768), SPLINE_ELEVATION 0x04000000 (Object.h:776) all match.
- Transports use the RAW u64 deck guid in create blocks (CREATE_OBJECT path), not a packed guid
  / CREATE_OBJECT2 — `living_create_movement` reuses `write_movement_info` so the rider's create
  carries the raw deck guid; NO regression.
- Stand-up-on-move gate: `move_player` stands a SIT-family seated player up on a moving/turning
  packet, matching `ProcessMovementInfo`'s `MOVEFLAG_MASK_MOVING_OR_TURN` test; `moving_or_turning`
  (`server.rs:2905`) enumerates exactly the mask bits from `Object.h:782-787` (JUMPING correctly
  excluded).
- Relay audience excludes the mover (`players_near` filters out the mover guid), matching
  `SendMessageToSetExcept(_player)`; the relay re-emits the client movement bytes behind the
  packed mover guid, matching `HandleMovementOpcodes` re-serializing the identical layout.
- Transport-offset 50/50/100 skip (`transport_offset_is_sane`, server.rs:2896) faithfully ports
  `VerifyMovementInfo`'s `t_pos.x>50 || y>50 || z>100` gate, including the "absolute continent
  coords on zeppelin/lift leave" rationale.
- Transport boarding/leaving transition (`track_aboard`) reproduces `HandleMoverRelocation`'s
  AddPassenger / RemovePassenger+ClearTransportData state machine.
- CalculatePassengerPosition: `passenger_position` (`transports.rs:606`) matches the oracle's
  `x = transX + inx*cos(o) - iny*sin(o); y = transY + iny*cos(o) + inx*sin(o); z = transZ + inz;
  o = normalize(transO + o)` (Transports.cpp:567-576) — verified via mul_add expansion.
- Transport::Update clock + CalculateSegmentPos: `TransportClock::advance`/`segment_pos`
  (`transports.rs:807-887`) match the dock/sail while-loop (arrive_time/departure_time/
  next_arrive_time frame walk, teleport-frame jump) and the accel/brake physics
  (`time_since_stop`/`time_until_stop`, `0.5*accel*t^2` vs `accelDist + (t-accelTime)*speed`),
  including the `DepartureTime/1000` second conversion and the `atan2(dir.y,dir.x)+PI` facing.
- Cross-map teleport-with-riders + visibility flip (`tick_transports`, world.rs:17920) is the
  documented shared-epoch translation of `Transport::TeleportTransport` + `UpdateForMap`:
  riders far-teleport to the arrival node plus their rotated deck offset, riders are excluded
  from the deck's create/destroy fan-out (`UpdateForMap`'s `this != GetTransport()` skip), and
  the create carries the unwrapped elapsed-ms path-progress timestamp.
- Safe Fall (SPELL_AURA_SAFE_FALL = 144) height reduction is intentionally not modeled
  (`handle_fall` comment) — no <=12 content aura applies it; the oracle's `safe_fall` term is 0
  for every spell in scope, so behavior is identical.
- ctime->stime relay restamp (Do-NOT-apply) and fall_time modeled as f32: both already
  documented as findings F1/F2 in `wire__MovementInfo.md`; not re-reported here.

# Deferred (tracked)
- ElevatorTransport (GAMEOBJECT_TYPE_TRANSPORT — Deeprun Tram, instance lifts) is on KNOWN's
  "Missing — owners" list ("with that type's slice"; UPSTREAM_SYNC.md ~line 372-375). The
  `Transport::ElevatorTransport::Update` animation-node path and `track_aboard`'s
  non-MO_TRANSPORT early-out are this deferred surface — not findings.
- Ferry mid-course client-refresh quirk for paths 303/293 (`keyFrames[12].Update`): same owner
  ("with that type's slice").
- Logout mid-ride is not persisted (KNOWN, Protocol note ~line 407): upstream saves
  transguid+offsets and restores the rider at login; our aboard state is session-only —
  "with a characters-schema slice".
- Charm/possess mover (`_player->GetMover()` being a creature): the charmed-creature relocation
  branch (`HandleMoverRelocation:769-773`) is part of the unported charm/possess surface.
- Movement validation / anticheat (rooted-mover rejection, `movespline->Finalized()` gate, the
  speed-ack cheat kick in `HandleForceSpeedChangeAckOpcodes`): KNOWN defers "movement
  validation/anticheat"; anticheat is also out of scope by MAPPING.md.

# Ledger & tag discrepancies
- `movement__MovementHandler.md` (dated 2026-06-14, baseline 2137d99) lists F1 (fall damage)
  and F2 (void death) as MISSING/MAJOR. Both are now implemented (`apply_fall_effects`/
  `handle_fall`/`fall_damage`, wired in `move_player`). That report's verdict is stale and
  should be downgraded to PARITY for those two items; F3 (TIME_SKIPPED) and F4 (coord guard)
  remain valid and are carried forward here as F1/F2.
- KNOWN's Movement / Death notes refer to "Fall damage — verify whether implemented and
  faithful"; this audit confirms it IS implemented and faithful (modulo the unmodeled Safe
  Fall term, which is a no-op in scope). The ledger can mark that item resolved.

# Out of scope
- Anticheat order-counter / SpeedChangeAck / TimeSkipped checks (`m_anticheat->*` calls in
  MovementHandler.cpp) — MAPPING.md "Do NOT port" (Anticheat). Note: the Rust
  `SMSG_FORCE_RUN_SPEED_CHANGE` sends a constant `move_event: 0` order counter
  (`world.rs:49481`) rather than the oracle's monotonic `GetOrderCounter()`/
  `m_forced_speed_changes` (Unit.cpp:8832-8844). The client only echoes the counter, so a
  constant 0 is benign for it; the counter's role is purely the un-ported anticheat's ack
  matching. DORMANT, not a finding.
- Playerbots-only `SendTeleportToObservers` / `m_movementInfo.ChangePosition` arms in the
  teleport-ack handlers (`#ifdef ENABLE_PLAYERBOTS`) — out of scope.

# Coverage
- C++ symbols in slice: HandleMovementOpcodes, ProcessMovementInfo, HandleMoverRelocation,
  VerifyMovementInfo, HandleForceSpeedChangeAckOpcodes, HandleMoveTimeSkippedOpcode,
  HandleMoveWorldportAck, HandleMoveTeleportAck, MovementInfo::Read/Write, MovementFlags enum,
  HandleFall, UpdateFallInformationIfNeed, SetSpeedRate; Transport::Update, CalculateSegmentPos,
  GenericTransport::AddPassenger/RemovePassenger/UpdatePassengerPosition/CalculatePassengerPosition/
  CalculatePassengerOffset, Transport::TeleportTransport, UpdateForMap, MoveToNextWayPoint
  (~24 symbols). Mapped via tags / behavior: all except the deferred ElevatorTransport arm.
  Missing/untracked: CMSG_MOVE_TIME_SKIPPED (F1), IsValidMapCoord guard (F2).
- Delegated (wow_srp/gtker): MovementInfo layout is hand-written in `crates/wire` (the gtker
  vanilla model is KNOWN-broken for the ONTRANSPORT block); golden byte tests pin the migrated
  MSG_MOVE_* layouts and the rider-create block (`wire__MovementInfo.md` confirms pass). Not
  re-run this pass (no code change).
- Tests run: none (read-only audit). Existing world-core fall_damage unit tests
  (`fall_damage_floors_then_scales_with_height`, `fall_damage_folds_the_rate_into_a_single_truncation`)
  and transports tests (`waypoints_carry_monotonic_clocks`, `the_clock_docks_then_sails`,
  `catmull_rom_passes_through_its_controls`) read and judged faithful.
