---
area: movement (MovementHandler.cpp — handler behavior, relay, fall damage)
slice: HandleMovementOpcodes / ProcessMovementInfo / HandleMoverRelocation / VerifyMovementInfo / SynchronizeMovement / HandleMoveTimeSkippedOpcode / HandleMoveWorldportAck / HandleMoveTeleportAck / HandleFall / UpdateFallInformationIfNeed (MovementInfo byte layout EXCLUDED — see wire__MovementInfo.md)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: DIVERGENT
checked: 2026-06-14
---

# Summary
The relay path is faithful: a movement opcode is parsed in `crates/wire`, the seated
player is stood up on any moving-or-turning packet, aura/channel interrupts fire on the
real position/orientation delta, the deck-local transport offset is gated exactly like
`VerifyMovementInfo`'s 50/50/100 size check, and the client bytes are re-broadcast verbatim
behind the mover's packed guid to everyone-except-self — matching `HandleMovementOpcodes`'
`SendMessageToSetExcept(_player)` and the documented Do-NOT-apply stime restamp. The
moving-or-turning mask, the transport boarding/leaving transition, and the worldport/
teleport-ack flow all check out. Two real gaps stand out. First and most important: **fall
damage is not implemented at all** — `MSG_MOVE_FALL_LAND` is relayed but never invokes the
`HandleFall` curve, and the < -500 "under the map" void-kill in `HandleMoverRelocation` is
also absent. Neither is on the ledger's "Missing" list, so both are untracked gaps. Second,
`CMSG_MOVE_TIME_SKIPPED` is not handled (no stime/ctime accumulation, no relay). The
remaining differences (no `IsValidMapCoord` guard, no rooted/finalized-spline gate, no
`HandleEmoteState(0)`) are validation/anticheat-adjacent and either already deferred by
KNOWN or cosmetic.

# Findings

## F1: Fall damage (`Player::HandleFall`) is entirely missing [severity: major]
- C++: `src/game/MotionGenerators/MovementHandler.cpp:815-816` (`ProcessMovementInfo`)
  calls `plMover->HandleFall(movementInfo)` on `MSG_MOVE_FALL_LAND` for a non-taxi player;
  `src/game/Entities/Player.cpp:19737-19779` (`HandleFall`) applies the curve
  `damageperc = 0.018f * (z_diff - safe_fall) - 0.2426f` with the `z_diff >= 14.57f` floor,
  `RATE_DAMAGE_FALL` scaling, the max-health clamp, the Feather Fall / Safe Fall / hover /
  damage-immune / GM / on-transport exemptions, then `EnvironmentalDamage(DAMAGE_FALL, ...)`.
  `m_lastFallZ` is the fall-start Z fed by `UpdateFallInformationIfNeed` / `SetFallInformation`
  (`Player.cpp:19902-19905`, `Player.h:2058`).
- Rust: MISSING. `MSG_MOVE_FALL_LAND` (0x00C9) is in `movement_relay` and
  `is_movement_opcode`, so it is parsed and re-broadcast, but `move_player`
  (`crates/world-core/src/world.rs:29654`) never computes fall damage; there is no
  `m_lastFallZ`/`SetFallInformation`/`HandleFall` equivalent anywhere
  (tag searched: `upstream:.*HandleFall`, `fall_damage`, `DAMAGE_FALL`, `14.57`,
  `0.018`, `RATE_DAMAGE_FALL` — no hits).
- Difference: a player who jumps off a cliff takes zero damage. Concrete input: land with
  `z_diff` (last-fall Z minus landing Z) = 30, full health 1000 → C++ deals
  `(0.018*30 - 0.2426) * 1000 * 1.0 ≈ 297` damage; Rust deals 0. Also note KNOWN's "Fall
  damage — verify whether implemented and faithful": it is not implemented.
- Suggested fix: track per-player last-fall Z/time on the map task (updated like
  `UpdateFallInformationIfNeed`), and on the `MSG_MOVE_FALL_LAND` relay apply the
  `HandleFall` curve before broadcasting; add a unit test pinning the 14.57 floor and a
  mid-range damage value.

## F2: Under-the-map void death (z < -500) is missing [severity: major]
- C++: `MovementHandler.cpp:739-767` (`HandleMoverRelocation`) — when the relocated
  position's `z < -500.0f` and the player is alive (and not handled by a BG hook), it
  applies `EnvironmentalDamage(DAMAGE_FALL_TO_VOID, GetMaxHealth())`, then
  `KillPlayer()`/`BuildPlayerRepop()` and `RepopAtGraveyard()`.
- Rust: MISSING. `move_player` applies the new position unconditionally with no
  -500 floor check and no environmental kill (searched `-500`, `void`, `under_map`,
  `EnvironmentalDamage`).
- Difference: a player who clips through the world geometry and falls below z = -500 keeps
  falling forever instead of dying and releasing to a graveyard. Reachable wherever terrain
  has a hole or the client is desynced below the floor.
- Suggested fix: in `move_player`, after `update_position`, if `position.z < -500.0` and the
  player is alive, apply a max-health environmental kill and repop-at-graveyard, mirroring
  the C++ branch. (Depends on the death/repop machinery already present for spirit healers.)

## F3: `CMSG_MOVE_TIME_SKIPPED` is unhandled [severity: minor]
- C++: `MovementHandler.cpp:776-801` (`HandleMoveTimeSkippedOpcode`) accumulates
  `mover->m_movementInfo.stime/ctime += timeSkipped` and relays `MSG_MOVE_TIME_SKIPPED`
  (packed guid + timeSkipped) to set-except-self.
- Rust: MISSING. No `TIME_SKIPPED`/`time_skipped` handler (searched both crates); the opcode
  is not in `movement_relay`, so it falls to the `"unhandled in-world opcode"` warn branch
  and is neither accumulated nor relayed.
- Difference: clients near a lagging player miss the time-skip relay. Observable impact is
  small because the relayed stime is already not applied (the Do-NOT-apply restamp), but the
  reference still forwards the packet, so observers' client-side prediction can drift on a
  heavily-throttled mover. Mostly a missing-relay + spammed-warning issue.
- Suggested fix: add a `CMSG_MOVE_TIME_SKIPPED` arm that relays `MSG_MOVE_TIME_SKIPPED`
  (packed mover guid + the u32) to nearby players; stime/ctime accumulation is moot given the
  documented restamp-skip, so it can be omitted with a note.

## F4: No coordinate-validity guard on inbound movement [severity: minor]
- C++: `MovementHandler.cpp:684-713` (`VerifyMovementInfo`) rejects the packet when
  `MaNGOS::IsValidMapCoord(pos.x, pos.y, pos.z, pos.o)` fails (and the transport-relative
  sum likewise), before any relocation.
- Rust: only the transport-offset size gate (`transport_offset_is_sane`) is ported;
  `move_player` applies any finite-or-not coordinate via `update_position` with no
  `IsValidMapCoord` check.
- Difference: a malformed/garbage (e.g. NaN or out-of-bounds) position from a hostile or
  buggy client is written straight into the entity and broadcast, where the C++ drops it.
  This sits at the boundary of "movement validation" (which KNOWN defers) but the coord
  sanity check is a crash/corruption backstop rather than a speed/cheat heuristic, so it is
  worth a guard.
- Suggested fix: reject the move if any of x/y/z/o is non-finite or outside the map bounds
  before applying, mirroring `IsValidMapCoord`.

# Acknowledged divergences
- Verbatim byte relay with NO stime restamp: `movement_relay_body`
  (`crates/wire/src/lib.rs:494`) re-emits the client's movement bytes behind the packed
  mover guid. `SynchronizeMovement`'s `stime = ctime + clientTimeDelay + 0`
  (`WorldSession.cpp:1251`, `MOVEMENT_PACKET_TIME_DELAY == 0`) is the documented Do-NOT-apply
  F1 in the wire note. Confirmed intentional and behavior-preserving (the C++ also writes
  `movementInfo` straight back; the only change is the server-clock stamp which the note keeps
  off).
- Stand-up-on-move gate: `move_player`'s `if moving && stand_state != 0 { set_stand_state(0) }`
  matches `ProcessMovementInfo`'s `MOVEFLAG_MASK_MOVING_OR_TURN` test, and `moving_or_turning`
  (`server.rs:2174`) enumerates exactly the mask bits from `Object.h:786-787`
  (FORWARD|BACKWARD|STRAFE_L/R|PITCH_UP/DOWN|FALLINGFAR|SPLINE_ELEVATION|TURN_L/R, JUMPING
  correctly excluded). Constant/mask verified against the header.
- Transport boarding/leaving: `track_aboard` + the aboard tuple reproduce
  `HandleMoverRelocation`'s AddPassenger / RemovePassenger+ClearTransportData transition; the
  `MOVEFLAG_ONTRANSPORT = 0x02000000` value is verified in `Object.h:775` (consistent with the
  recorded incident).
- Transport-offset 50/50/100 gate: `transport_offset_is_sane` (`server.rs:2165`) is a
  faithful port of `VerifyMovementInfo`'s `t_pos.x>50 || y>50 || z>100` skip, including the
  "absolute continent coords on zeppelin/lift leave" rationale.
- Relay audience excludes the mover: `players_near(guid)` filters out `guid`
  (`world.rs:30072`), matching `SendMessageToSetExcept(_player)`.
- Aura/channel interrupt on the real delta (not the packet): `move_player` compares old vs new
  coords/orientation and fires MOVING|TURNING vs TURNING, matching `Player::SetPosition`'s
  interrupt semantics.
- `CMSG_MOVE_SET_CAN_FLY_ACK` correctly absent — there is no such opcode in 1.12 (TBC+ only);
  the C++ file has no handler for it either.
- `CMSG_MOVE_FALL_RESET`: the C++ routes it to `HandleMovementOpcodes` and early-returns
  without relay (`MovementHandler.cpp:383-384`). In Rust it is not a movement opcode and not in
  `movement_relay`, so it is not relayed either — same observable no-broadcast outcome.

# Deferred (tracked)
- Movement validation / anticheat (`VerifyMovementInfo`'s rooted-mover rejection at
  `MovementHandler.cpp:694-696`, `movespline->Finalized()` gate at line 811, speed-ack cheat
  kick in `HandleForceSpeedChangeAckOpcodes`): KNOWN lists "movement validation/anticheat" and
  "swim/fly flags" under **Missing** for the Movement / nav / LoS subsystem. Anticheat is also
  out of scope by MAPPING.md. (F4's coord guard is split out because it is corruption-safety,
  not a cheat heuristic.)
- ~~Charm/possess mover (`_player->GetMover()` being a creature)~~: **CLOSED 2026-08-05.**
  `MapCommand::Move` now carries the *controlling player* and the map resolves the mover with
  `client_mover` (`Player::GetMover`); a possessed creature takes `HandleMoverRelocation`'s creature
  branch (`MovementHandler.cpp:769-773`) — relocation and relay only — and the relay audience is
  `MapState::relay_mover_movement`, a port of `Unit::SendMessageToAllWhoSeeMeMove` (upstream
  `3b08b4d55`). Tests: `a_possessed_players_movement_skips_the_possessor_and_reaches_the_possessed`,
  `a_possessed_creature_is_the_mover_and_the_driver_is_skipped`,
  `a_self_moving_player_is_still_never_sent_its_own_movement`. Still open in the same area: the
  possessor's camera is not moved to the possessed unit (`Camera::SetView`), so visibility is still
  computed from the possessor's own position; and `MoveSplineInit`'s
  `SendMessageToAllWhoSeeMeMove(data, ObjectGuid())` (upstream `ead2f062b`) is unported, so a
  SERVER-splined player still misses its own `SMSG_MONSTER_MOVE`.

# Ledger & tag discrepancies
- UNTRACKED GAP (feeds a ledger update): the UPSTREAM_SYNC.md Movement note's **Missing** list
  ("movement validation/anticheat, swim/fly flags, creature LoS on its own casts, transports")
  does NOT mention fall damage (F1) or the under-map void death (F2). KNOWN even asks to
  "verify whether [fall damage is] implemented" — it is not. Both should be added to the
  Movement Missing list (or implemented).
- `CMSG_MOVE_TIME_SKIPPED` (F3) is likewise not noted as missing in the ledger.
- No tag points at a nonexistent or wrong file for this slice; `transport_offset_is_sane`,
  `moving_or_turning`, and `movement_relay_body` tags all resolve to the correct C++ symbols.

# Out of scope
- Anticheat hooks (`m_anticheat->Movement/OrderAck/TimeSkipped/SpeedChangeAck/Teleport/...`)
  throughout the handlers — MAPPING.md "Do NOT port" (Anticheat).
- PlayerBot blocks (`#ifdef ENABLE_PLAYERBOTS`: `SendTeleportToObservers`, bot motion
  interrupt/reset in `HandleMoveTeleportAckOpcode`) — MAPPING.md "Do NOT port" (PlayerBot).

# Coverage
- C++ symbols in slice: HandleMovementOpcodes, ProcessMovementInfo, HandleMoverRelocation,
  VerifyMovementInfo, SynchronizeMovement, HandleMoveTimeSkippedOpcode,
  HandleMoveWorldportAckOpcode, HandleMoveTeleportAckOpcode, HandleFall,
  UpdateFallInformationIfNeed/SetFallInformation, plus the moving-or-turn mask and
  MOVEFLAG constants — all read. Mapped via tags / located in Rust: relay, mask, transport
  gate, boarding, worldport ack, teleport ack. Missing: HandleFall (F1), void-death branch of
  HandleMoverRelocation (F2), HandleMoveTimeSkipped (F3), IsValidMapCoord guard (F4).
  Validation/charm paths deferred (see Deferred). Out-of-scope: anticheat, playerbot.
- Delegated (wow_srp/gtker): MovementInfo byte layout delegated to `crates/wire`'s
  hand-rolled reader, audited separately in wire__MovementInfo.md — not re-audited here per
  the EXCLUDE; golden tests pass (see below).
- Tests run: `cargo test -p wire` → 8 passed, 0 failed (incl.
  `boarding_movement_parses_the_raw_transport_guid`, `movement_info_round_trips`).
  `SQLX_OFFLINE=true cargo test -p world-core --lib` → 175 passed, 7 ignored, 0 failed. No
  test exercises fall damage / void death (consistent with F1/F2 being unimplemented).

## Fix history — fall / void damage (2026-06-14)
This note closes F1 and F2 only, via the `**F1 FIXED**` / `**F2 FIXED**` markers below, and its
closing line is right: **F3 and F4 are still open and deliberately carry no resolution bullet.**
Re-checked 2026-08-02 — both are ledgered DUP because `MOVEMENT_SWEEP.md` says outright that this
report's F3/F4 "remain valid and are carried forward here as F1/F2", so
`MOVEMENT_SWEEP#F1` (`CMSG_MOVE_TIME_SKIPPED` unhandled) and `MOVEMENT_SWEEP#F2` (no
`IsValidMapCoord` guard on inbound movement) are the canonical carriers. Fix them once, there.

- **F1 FIXED**: `move_player` now tracks each player's airborne apex Z (`m_lastFallZ`) in a
  `fall_apex` map — seeded on the first falling packet (`MovementInfo` `get_jumping()`/`get_fallingfar()`,
  threaded through `move_to`/`MapCommand::Move` as a `falling` flag) and cleared when grounded. On the
  `MSG_MOVE_FALL_LAND` (0x00C9) relay it applies `Player::HandleFall`: `fall_damage(z_diff, max_health)`
  = `(0.018·z_diff − 0.2426)·maxHealth` with the 14.57-yard floor, clamped to max health, gated by the
  Feather Fall (105) / Hover (106) / GM exemptions. Damage is self-inflicted via `apply_damage` (routes
  death → `kill_player`/repop). Safe Fall (144) reduction and the dedicated `SMSG_ENVIRONMENTALDAMAGELOG`
  packet are not modeled (noted). Test: `world::tests::fall_damage_floors_then_scales_with_height`.
- **F2 FIXED**: `apply_fall_effects` kills a living player whose landing Z drops below −500 with a
  full-max-health environmental hit (→ `kill_player`/repop), mirroring `HandleMoverRelocation`'s
  `DAMAGE_FALL_TO_VOID` branch.
- Still open: F3 (`CMSG_MOVE_TIME_SKIPPED`), F4 (coordinate-validity guard).
