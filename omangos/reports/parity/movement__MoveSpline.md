---
area: movement
slice: movement__MoveSpline (spline.cpp / MoveSpline.cpp / MoveSplineInit.cpp / packet_builder.cpp — Catmull-Rom math, initLengths, ComputePosition, SplineFlag bits, SMSG_MONSTER_MOVE body)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F3 all resolved; F1 re-verified against the oracle 2026-08-03)
checked: 2026-06-15
---

# Summary
The Catmull-Rom port in `crates/world-core/src/transports.rs` (basis matrix, virtual
endpoints, 3-step `SegLengthCatmullRom`, `initLengths`, `length_between`, `evaluate_percent`
/`evaluate_derivative`) is a faithful 1:1 reproduction of `Movement/spline.cpp` and is
golden-tested; the flying-leg hand-written wire body (`monster_move_flying_body`) reproduces
`WriteCommonMonsterMovePart` + `WriteCatmullRomPath` byte-for-byte, including the forced
`Runmode` bit, the full-vector point layout, and a golden test that pins it. One real
divergence exists on the implemented spline math: the ground one-shot legs
(`create_point_move` / `create_run_move` / `charge_move`) emit `SplineFlag(0)` in the
`SMSG_MONSTER_MOVE` flags word, whereas upstream `WriteCommonMonsterMovePart`
unconditionally OR-s `Runmode (0x100)` into that word for *every* monster move (the "fake
Runmode flag — client has strange issues without that flag"). Two minor duration-formula
deltas (missing `+1ms` `minimal_duration` base and the per-segment int truncation of
`CommonInitializer`) round out the findings.

# Findings

## F1: ground SMSG_MONSTER_MOVE omits the unconditionally-forced Runmode bit [severity: major]
- C++: `src/game/Movement/packet_builder.cpp`:68 (`WriteCommonMonsterMovePart`) —
  `data << uint32((splineflags & ~Mask_No_Monster_Move) | MoveSplineFlag::Runmode);`. The
  `Runmode (0x100)` bit is force-ORed into the wire flags word of EVERY `SMSG_MONSTER_MOVE`
  /`SMSG_MONSTER_MOVE_TRANSPORT`, including a *walking* creature (whose internal
  `splineflags.runmode` is false). The inline comment states the client misbehaves without it.
- Rust: `crates/world-core/src/update.rs`:1128 (`point_move_at`, used by `create_point_move`
  and `create_run_move`) and :2191 (`charge_move`) — both set
  `spline_flags: SplineFlag::new(0)`. The typed `SMSG_MONSTER_MOVE` then serializes the flags
  word as `0x00000000`, never `0x00000100`. (Tag searched: `upstream:.*WriteCommonMonsterMovePart`,
  `Runmode` — only the flying body at update.rs:1188 / wire/src/lib.rs:358 force-ORs it.)
- Difference: every ground spline leg the server sends carries flags `0x0` instead of the
  reference's `0x100`. Concrete input: `create_point_move(unit, from, to)` for a wandering
  guard produces a `SMSG_MONSTER_MOVE` whose flags dword is `00 00 00 00`; the 5875 client
  receives `00 01 00 00` from a real CMaNGOS server for the identical move. The reference
  considered this load-bearing enough to hardcode and comment it; the unit test at
  update.rs:2589 even asserts the (divergent) `SplineFlag::new(0)` as "a one-shot walk",
  pinning the wrong value.
- Suggested fix: OR `0x100` (Runmode) into the `spline_flags` of the three ground point-move
  builders (and the analogous transport variant if any), mirroring the flying body, and update
  the unit test's expectation to `0x100`.
- Resolution: FIXED — every ground `SMSG_MONSTER_MOVE` now force-ORs Runmode. `point_move_at` (the shared body of `create_point_move`/`create_run_move`/`create_run_move_at`) and `charge_move`, both in `crates/world-core/src/update/movement.rs`, set `spline_flags: SplineFlag::new(SplineFlag::RUN_MODE)`; the hand-built linear multi-point body writes `const RUN_MODE: u32 = 0x100;` in `crates/wire/src/lib.rs` (`monster_move_linear_body`). Values re-checked by number: `MoveSplineFlag::Runmode = 0x00000100` (`Movement/MoveSplineFlag.h:45`) and `wow_world_base` `SplineFlag::RUN_MODE = 0x100` (`spline_flag_vanilla_tbc.rs:335`) agree, matching `PacketBuilder::WriteCommonMonsterMovePart` (`packet_builder.cpp:67-68`, `(splineflags & ~Mask_No_Monster_Move) | MoveSplineFlag::Runmode`). The divergent unit-test expectation is corrected too: `builds_a_one_shot_point_move` (`crates/world-core/src/update.rs`) now asserts `SplineFlag::new(SplineFlag::RUN_MODE)`, and six wire goldens pin the `0x100` dword. `WriteCreate`'s unforced `MovementBlock_SplineFlag::new(0, None)` is correctly left alone. Pinned by `builds_a_one_shot_point_move`, `linear_monster_move_packs_interior_offsets_from_destination`, `linear_monster_move_drops_tiny_interior_offsets`, `linear_monster_move_single_leg_has_count_one`, `linear_monster_move_carries_a_facing_angle`, `linear_monster_move_carries_a_facing_spot`, `linear_monster_move_carries_a_facing_target` (`cargo nextest run -p world-core -p wire -E 'test(/builds_a_one_shot_point_move/) + test(/linear_monster_move/)'` — 6 wire + 1 world-core green 2026-08-03).

## F2: spline duration drops the +1ms minimal_duration base [severity: minor]
- C++: `src/game/Movement/MoveSpline.cpp`:92-102 (`CommonInitializer`) — `time` is seeded to
  `minimal_duration = 1` (line 89) before any segment is accumulated, so the reported
  `Duration()` = `1 + Σ(SegLength(i)*1000/velocity)`. This 1ms appears in the `duration` field
  of the wire packet.
- Rust: `crates/world-core/src/update.rs`:1122 (`point_move_at`:
  `distance/speed*1000`), :1183 (`taxi_flight_move`: `arc/32*1000 .max(1.0)`), :2220
  (`walk_leg_ms`). None add the `+1` base (the flying path floors at 1ms via `.max(1.0)`, which
  is the floor, not the base offset).
- Difference: every leg's broadcast duration is ~1ms shorter than the reference's. Sub-frame;
  not observable to a player. Listed for completeness because it is a literal value mismatch in
  the duration arithmetic the slice calls out.
- Suggested fix: add `+ 1` to the computed ms durations to match `minimal_duration`.
- Resolution: FIXED — `CommonInitializer(velocity) : velocityInv(1000.f/velocity), time(minimal_duration)`
  with `enum { minimal_duration = 1 }` (`MoveSpline.cpp:92-101`), and `Duration()` returns that
  accumulator. All four duration sites were missing the base. New `spline_duration_ms()` seeds at 1
  and accumulates `(time as f32) + (segment * velocity_inv)`, truncating back to i32 each step, used
  by `create_run_path`, `point_move_at`, `charge_move`, `taxi_flight_move` and `walk_leg_ms`.
  Deliberately NOT `mul_add`: the multiply must round to f32 before the add, as the C++ does.
  Pinned by three tests seen RED first (`left: 1428, right: 1429`; `left: 370, right: 371`;
  `left: 4000, right: 4001`). The stale assertion at `update.rs:1184` was updated with the reason.
  "Sub-frame / not observable" was not accepted as a skip reason.

## F3: taxi-flight duration uses one f64 divide, not the per-segment int-truncating accumulate [severity: minor]
- C++: `src/game/Movement/MoveSpline.cpp`:97-101 — `CommonInitializer::operator()` does
  `time += (SegLength(i) * velocityInv)` where `time` is `int32`; each segment's float
  contribution is truncated into the running int total, so the final duration is
  `Σ trunc(...)` rather than `trunc(Σ ...)`.
- Rust: `crates/world-core/src/update.rs`:1183 — `taxi_flight_move` computes one
  `length_between(first,last) as f32 / 32.0 * 1000.0` then a single `as u32` truncation.
- Difference: for an N-segment taxi arc the two can differ by up to ~N ms (each per-segment
  truncation discards <1ms; the single-divide form keeps the fractional sum). On the
  ~3378 yd Sepulcher↔Undercity arc this is a handful of ms against a ~100s flight — below the
  ~6s tolerance the code comment already documents against retail. Not player-observable.
- Suggested fix: if exactness is ever wanted, accumulate `seg_length(i)*1000/velocity` per
  segment into an i32 to reproduce the truncation order; otherwise leave as a documented
  simplification.
- Resolution: FIXED — upstream accumulates `int32 time += (s.SegLength(i) * velocityInv)`, an
  `int32 += float`, so truncation happens after EVERY segment; the port did one f64 divide over the
  whole arc with a single cast. Reimplemented as the per-segment accumulate via `length_between`
  (`CatmullRom::seg_length` is private to a file outside this batch's ownership).
  Pinned on TWO routes deliberately, because the difference lands on either side of the single divide
  and that is what rules out "it is just the +1 ms base": RED `left: 1811, right: 1810`; green gives
  1810 and 3640 where the single divide gives 1811 and 3639.

# Acknowledged divergences
- KNOWN: "Transports + taxi flight use a full Catmull-Rom port (basis matrix, virtual
  endpoints, 3-step arc lengths, initLengths) with golden byte tests." Verified:
  `transports.rs`:93 `CATMULL_ROM` matches `s_catmullRomCoeffs` (spline.cpp:63-67) row-for-row;
  `STEPS_PER_SEGMENT = 3` matches spline.h:58; `seg_length` (transports.rs:216) reproduces
  `SegLengthCatmullRom` (spline.cpp:161-179) including the `curPos=nextPos=p[1]` seed and the
  `1..=STEPS` loop; `init_lengths` (transports.rs:229) matches `initLengths` (spline.impl.h:79);
  `new()` virtual endpoints (`controls[0].lerp(controls[1],-1)` head, last-control tail) match
  `InitCatmullRom` (spline.cpp:266-267); `combine` uses `points[index-1..index+3]` exactly as
  `EvaluateCatmullRom`/`C_Evaluate` (spline.cpp:99-127). `weights_at`/`derivative_weights_at`
  reproduce the `tvec*matrix` of `C_Evaluate`/`C_Evaluate_Derivative`.
- KNOWN: "a flying spline writes ALL waypoints as full vectors (WriteCatmullRomPath) since the
  typed crate only emits the linear packed layout." Verified byte-for-byte:
  `wire/src/lib.rs`:342 `monster_move_flying_body` emits count=`points.len()` + full Vector3s,
  matching `WriteCatmullRomPath` (count=`getPointCount()-3`, append from `getPoint(2)`):
  `taxi_flight_move` (update.rs:1163) feeds `path.get(1..)` (the N controls minus the first,
  which rides in the packet head), and a non-cyclic spline of N controls has internal count
  N+2, so `N+2-3 = N-1` full points from index 2 = controls[1..N]. Equal. Golden test
  `flying_monster_move_carries_full_vectors` (wire/src/lib.rs:818) pins flags `0x300`.
- KNOWN: "Durations come from the Catmull-Rom ARC length, not chord sums." Verified:
  `taxi_flight_move` divides `length_between(first,last)` (the arc) by speed, with a comment
  citing `Spline::initLengths`; a unit test (update.rs:2800) asserts the arc exceeds the chord.
- KNOWN: "SplineFlag Flying=0x200/Runmode=0x100 verified." Confirmed against
  `MoveSplineFlag.h`:45-46 (`Runmode = 0x00000100`, `Flying = 0x00000200`); the flying body
  constants (wire/src/lib.rs:349-350) match.
- KNOWN: "Per-tick position carry along generic creature splines is KNOWN-simplified (one-tick
  server step)." Confirmed: ground legs are one-shot `SMSG_MONSTER_MOVE` with the client
  interpolating; the server does not run `MoveSpline::_updateState` per tick. Not a finding.
- `monster_move_stop_body` (wire/src/lib.rs:382) reproduces the bespoke Stop layout
  (`pos, splineId, uint8(MonsterMoveStop=1)`) from `MoveSplineInit::Stop` (MoveSplineInit.cpp:167-169),
  intentionally bypassing the typed crate's over-long Stop variant. Correct.
- The creature-create in-flight spline block (`update.rs`:1048,
  `MovementBlock_SplineFlag::new(0, None)`) matches `PacketBuilder::WriteCreate`
  (packet_builder.cpp:148-180), which writes `splineFlags.raw()` WITHOUT the forced Runmode —
  so flags `0` for a walk leg is correct *there* (the forced-Runmode rule is specific to
  `WriteCommonMonsterMovePart`, not `WriteCreate`). Not a finding.

# Deferred (tracked)
None. The cyclic-spline paths (`init_cyclic_spline`, `WriteCatmullRomCyclicPath`,
`Enter_Cycle` first-vertex erase in `_updateState`), the `Falling`/parabolic elevation
(`FallInitializer`, `computeFallElevation`), and `Final_Facing` byte selection in
`WriteCommonMonsterMovePart` are not exercised by the implemented ground/flight surface and
are outside the implemented spline math KNOWN describes; for LEDGER_STATUS=partial they are
not audited as gaps.

# Ledger & tag discrepancies
- update.rs:2589 unit test `builds_a_one_shot_point_move` asserts
  `mm.spline_flags == SplineFlag::new(0)` and labels it "a one-shot walk" — this pins the F1
  divergence (should be `0x100`). The test, not just the production constant, needs updating
  once F1 is fixed; flagged so the doc/test pass catches it.
- All `upstream:` tags inspected (transports.rs:92/100/129/193/202/215/228/238,
  update.rs:1160-1161, wire/src/lib.rs:339-340) point at the correct files/symbols and the
  cited constant VALUES (`0x100`, `0x200`, `STEPS_PER_SEGMENT=3`, the basis-matrix rows) match
  the upstream lines. No mis-tagged constants found.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: SplineBase Init/Evaluate/SegLength/initLengths/computeIndex,
  Spline::length, MoveSpline::ComputePosition/init_spline/Initialize/Duration,
  MoveSplineInit::Launch/Stop, WriteCommonMonsterMovePart, WriteLinearPath,
  WriteCatmullRomPath(/Cyclic), WriteCreate, MoveSplineFlag enum. ~16 in scope;
  mapped via tags: the Catmull-Rom math + flying/stop wire bodies (transports.rs, wire); the
  ground one-shot legs (update.rs). The cyclic/falling/facing variants are unimplemented and
  out of the partial surface (see Deferred).
- Delegated (gtker): `SMSG_MONSTER_MOVE` linear single-point layout routes through
  `wow_world_messages` `MonsterMoveSplines` (count + first full vector + packed offsets); for
  the single-destination ground legs this equals `WriteLinearPath`. Golden test: the typed
  path has no bespoke golden in-repo, but the only divergence-bearing flags word is F1 above;
  the flying/stop layouts that the typed crate gets wrong ARE hand-written and golden-tested
  (wire/src/lib.rs:818, plus transports golden tests in transports.rs:917-999).
- Tests run: `cargo nextest run -p world-core -p wire` — 306 + 8 passed, 8 skipped, 0 failed
  (incl. `flying_monster_move_carries_full_vectors`, `catmull_rom_passes_through_its_controls`,
  `waypoints_carry_monotonic_clocks`).
