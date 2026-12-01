---
area: protocol / movement (MovementInfo serialization)
slice: Unit.cpp MovementInfo::Read / MovementInfo::Write; Object.h MovementFlags enum
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The hand-rolled `MovementInfo` read/write in `crates/wire/src/lib.rs` is byte-faithful
to the C++ `MovementInfo::Read`/`Write`: field order, sizes, the conditional ONTRANSPORT
/ SWIMMING / fallTime / JUMPING / SPLINE_ELEVATION blocks, the jump sub-field order
(zspeed, cosAngle, sinAngle, xyspeed), and — the documented incident — the ONTRANSPORT
block as a RAW u64 guid (Object.h `MOVEFLAG_ONTRANSPORT = 0x02000000`, verified against the
header line, not the tag). All flag constants in the slice match the upstream values. Two
issues: (1) a real behavioral divergence in the relay path — C++ `HandleMovementOpcodes`
re-serializes via `MovementInfo::Write`, which emits `stime` (server time stamped at Read),
whereas the Rust relay forwards the client's `ctime` verbatim; (2) the `fall_time` field is
modeled as f32 where C++ is uint32 (bit-identical on the wire, so layout-safe, but a type
mismatch). Golden byte tests exist and pass for the migrated layouts.

# Findings

## F1: relay forwards client ctime where C++ substitutes server stime [severity: minor]
- C++: `MotionGenerators/MovementHandler.cpp:386-389` (`HandleMovementOpcodes`) builds the
  observer packet as `data << mover->GetPackGUID(); movementInfo.Write(data);`. `Write`
  (`Unit.cpp:272-273`) emits `stime`, and `Read` (`Unit.cpp:226`) sets
  `stime = sWorld.GetCurrentMSTime()` — so the time field relayed to observers is the
  SERVER's monotonic time, never the originating client's `ctime` (which `Read` parses into
  the separate `ctime` field, `Unit.cpp:228`).
- Rust: `crates/wire/src/lib.rs:494-499` (`movement_relay_body`) prepends the packed mover
  guid and then appends `movement_bytes` verbatim; those bytes are captured unmodified from
  the inbound body (`ClientMessage.movement_bytes`, lib.rs:561-562) and relayed at
  `bin/vanilla-world-server/src/server.rs:2126`. The time slot therefore carries the sending
  client's `ctime`, not server time. `write_movement_info` (which would be the faithful
  re-serialization) is never invoked on the relay path.
- Difference: an observer receives a timestamp from a foreign client's clock epoch instead
  of the server's. The 1.12 client uses this field to interpolate/extrapolate the remote
  unit's position between updates; a mismatched epoch is exactly what CMaNGOS's `stime`
  substitution exists to prevent, and can surface as observer-side rubber-banding/jitter for
  fast movers. Concrete repro: two clients with clocks offset by N ms; client A's heartbeat
  (0x00EE) relays A's ctime to B, so B extrapolates A's motion against B's own clock skewed
  by the offset, rather than against a server-stamped time shared by all observers.
- Suggested fix: on the relay path, re-stamp the 4-byte time slot of `movement_bytes`
  (offset 4..8, after the u32 flags) with the server's current ms time before forwarding —
  i.e. mirror `MovementInfo::Read` setting `stime` then `Write` emitting it. Do NOT apply.
- Resolution: FIXED — `MovementInfo::Read` (`Unit.cpp:224-226`) stamps
  `stime = sWorld.GetCurrentMSTime()` and parses the client's `ctime` into a SEPARATE field;
  `Write` (`:270-273`) emits `stime` into that slot, so observers never see a foreign client's epoch.
  `movement_relay_body` now delegates to a pure `movement_relay_body_at(mover, bytes, server_ms)` that
  overwrites the 4-byte time word at block offset 4. The clock is `server_ms_time()` over a
  `LazyLock<Instant>` mirroring upstream's `GetApplicationStartTime()` function-local static
  (`Timer.h:25-31`) — same shape, same u32 wrap at ~49 days — pinned at boot by
  `start_application_clock()` at the top of `serve_until` rather than at the first relay.
  Keeping the existing signature fixed EVERY caller with no edits outside the batch's files, including
  `world/bot_ops.rs:2045`, whose bot jump relay was sending a literal `timestamp: 0`. Bodies too short
  for a movement block pass through untouched, and that guard is mutation-checked.
  RED: the existing golden test, unmodified, against the new writer — `64,226,1,0` in the old output is
  the client's ctime 123456, which is the proof.
  Reachability: all 24 relayed movement opcodes, i.e. the entire observed-movement stream.

## F2: fall_time modeled as f32, C++ is uint32 [severity: minor]
- C++: `Object.h:885` `uint32 fallTime;`, read via `data >> fallTime` (`Unit.cpp:247`) and
  written via `data << fallTime` (`Unit.cpp:292`).
- Rust: `crates/wire/src/lib.rs:106` reads it with `read_f32`, and `MovementInfo.fall_time`
  (gtker model) is f32; written at lib.rs:157 via `info.fall_time.to_le_bytes()`.
- Difference: NONE on the wire — both are 4 LE bytes and `f32::from_le_bytes`/`to_le_bytes`
  are bit-preserving, so read-then-write round-trips byte-identically (pinned by the
  `movement_info_round_trips` test). The divergence is purely semantic: any Rust-side code
  that reads `fall_time` as a float gets a reinterpreted bit pattern rather than the integer
  millisecond count C++ uses. Within the wire crate the value is only passed through, so
  no observable effect today.
- Resolution: no change needed and none made — REFUTED, re-verified against today's tree
  2026-08-02. `crates/wire/src/lib.rs:134` still reads it with `read_f32` and `:185` writes
  `info.fall_time.to_le_bytes()`, and that is byte-identical to the C++ `uint32` on the wire because
  `f32::{from,to}_le_bytes` are bit-preserving. Pinned by `wire::tests::movement_info_round_trips`.
  Nothing in the tree reads `fall_time` as a NUMBER — the only other mention is a `0.0` initialiser
  at `lib.rs:1689` — so the semantic mismatch this finding describes has no consumer to mislead.
  Ledger state stays REFUTED, not FIXED: there was never a wire divergence.
- Suggested fix: none required for wire parity; if a consumer ever needs the value, treat
  it as u32 milliseconds (matching C++) rather than the f32 the typed model exposes. Do NOT
  apply.

# Acknowledged divergences
- ONTRANSPORT as a RAW u64 guid with NO trailing timestamp (the documented gtker field bug):
  `read_movement_info` (lib.rs:86-98) and `write_movement_info` (lib.rs:149-153) read/write a
  raw u64 + Vector3d + orientation, matching `data >> t_guid` / `data << t_guid` which use
  `operator>>(ByteBuffer&, ObjectGuid&)` (`ObjectGuid.cpp:80-83`, `buf.read<uint64>()`) — a
  raw uint64, not a packed guid. Verified, faithful.
- `MOVEFLAG_ONTRANSPORT = 0x0200_0000` (lib.rs:36) matches Object.h:775 exactly (NOT the
  0x200 the typed crate uses). Verified against the header line per the constant hard-rule.
- The reference-layout create writer (`living_create_movement`) reusing `write_movement_info`
  so a passenger's create carries the RAW u64 deck guid — pinned by
  `rider_create_block_matches_the_reference_layout`. Faithful.
- All flag constants in the slice match: SWIMMING 0x00200000 (Object.h:770 == lib.rs:39),
  JUMPING 0x00002000 (Object.h:768 == lib.rs:41), SPLINE_ELEVATION 0x04000000
  (Object.h:776 == lib.rs:43).

# Deferred (tracked)
None in this slice. (The "Protocol / opcodes / messages" KNOWN row lists unmigrated opcodes
falling back to gtker; the MovementInfo layout itself is on the migrated/implemented surface,
so it is under audit, not deferred.)

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:296-298 states the relay "now forward[s] the client's movement bytes
  verbatim behind the packed mover guid (`HandleMovementOpcodes` re-serializing the identical
  layout)." This conflates layout-identity with byte-identity: C++'s re-serialization
  (`movementInfo.Write`) substitutes `stime` for the relayed time field, so the bytes are NOT
  identical to the client's. The note overstates parity for the time field; see F1. Doc
  should note the deliberate (or to-be-fixed) `ctime`-vs-`stime` deviation.
- Provenance tags verified and correct: lib.rs:36 cites `Object.h MovementFlags` (correct —
  the enum is in Object.h, not Unit.h as the dispatch hint guessed); lib.rs:77/143 cite
  `Unit.cpp MovementInfo::Read/Write` (correct, lines 224/270); lib.rs:492 cites
  `HandleMovementOpcodes` (correct file/symbol). No mis-tags found.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat in this slice; the Anticheat
movement.cpp hits in the flag grep were not read).

# Coverage
- C++ symbols in slice: `MovementInfo::Read`, `MovementInfo::Write`, `MovementFlags` enum
  (incl. MASK aggregates), the relay caller `HandleMovementOpcodes`, and the ObjectGuid
  ByteBuffer operators that `>> t_guid` resolves to. All mapped via tags + read in full.
  Missing: none.
- Delegated (wow_srp/gtker): the `MovementInfo` STRUCT is gtker's, but the (de)serialization
  is hand-rolled in crates/wire precisely because gtker's transport block + ONTRANSPORT bit
  are wrong (per KNOWN); audited the hand-written code, not the crate internals. fall_time's
  f32 typing is the only gtker-model leakage (F2).
- Tests run: `cargo test -p wire` — 8 passed, 0 failed (boarding_movement_parses_the_raw_
  transport_guid, movement_info_round_trips, rider_create_block_matches_the_reference_layout
  cover this slice). No timestamp-substitution test exists (would catch F1 if relay re-stamped).

## Triage note — minor tail (2026-06-14)
**This note closes nothing for F1, and F1 deliberately carries no resolution bullet.** What it
records for F1 is an ACK — a knowingly-accepted divergence — not a fix, and its ledger row correctly
reads OPEN. Re-checked 2026-08-02: `wire::movement_relay_body`
(`crates/wire/src/lib.rs:756-761`) is still `write_packed_guid(mover, &mut out);
out.extend_from_slice(movement_bytes);` — the inbound bytes verbatim, so the relayed time slot still
carries the sending client's `ctime` where `MovementInfo::Write` emits the server's `stime`. F2 IS
closed (as REFUTED), and its evidence is a bullet in its own body.

F1 and F2 are intentionally NOT applied, honoring this report's own "Do NOT apply" guidance.
- **F1** (relay server stime vs client ctime): re-stamping the 4-byte time slot on every relayed movement packet is work on the hottest path for a minor observer-side jitter that only manifests with clock-skewed clients, and risks injecting a wrong epoch if the server ms-time base is not exactly what the client expects. The verifier marked it "Do NOT apply"; left as a documented divergence.
- **F2** (fall_time f32 vs u32): NONE on the wire — `f32::{from,to}_le_bytes` round-trips the four bytes bit-identically (pinned by `movement_info_round_trips`). Purely a semantic note for any future Rust-side consumer; nothing reads `fall_time` as a number today. No change.
