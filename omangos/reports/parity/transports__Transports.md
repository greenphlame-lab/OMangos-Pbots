---
area: transports
slice: transports__Transports — GenerateWaypoints, Transport::Update/CalculateSegmentPos, UpdatePassengerPositions/CalculatePassengerPosition, MO_TRANSPORT create block, AddPassenger/RemovePassenger, inter-map teleport hand-off
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY
checked: 2026-06-15
---

# Summary
The ported waypoint pipeline, Catmull-Rom spline math, runtime keyframe clock, and
passenger-carry math are a faithful, step-for-step translation of the C++ reference. The
Catmull-Rom basis matrix, STEPS_PER_SEGMENT, virtual-endpoint padding (both the
SplineRawInitializer/`raw` orientation spline and the per-leg `init_spline`/`new`),
`initLengths`, segment-length sampling, all six phases of `GenerateWaypoints`
(keyframe selection, per-leg splines, dist-to/from-stop, accel/brake/cruise `TimeTo`,
`TimeFrom`, and the absolute arrive/depart clocks), the `CalculateSegmentPos` physics, and
the `CalculatePassengerPosition` rotation-by-deck-facing all match. The MO_TRANSPORT create
block is byte-pinned (plain CREATE_OBJECT, `HAS_POSITION|ALL|TRANSPORT`, stationary coords,
ALL's `0x1`, then the path-progress timestamp) and matches `BuildMovementUpdate` field
order; the create correctly carries the UNWRAPPED `elapsed_ms()` (= C++ `GetPathProgress()`),
not the period-wrapped value. The documented architecture translation (shared-epoch
timetable vs a single migrating Transport object) preserves the observable behavior. No
behavioral findings; two negligible precision/robustness notes are recorded as informational.
Verdict: PARITY.

# Findings
None of severity major/critical.

## F1: per-segment arc length kept in f64 where the reference narrows to f32 [severity: minor]
- C++: src/game/Movement/spline.cpp:161-179 (`SegLengthCatmullRom` returns `float`) +
  spline.impl.h:79-89 (`initLengths` accumulates `length += SegLength(i)` into the
  `length_type=double` `lengths` array) — each segment length is rounded to f32 before being
  summed into the f64 cumulative array.
- Rust: crates/world-core/src/transports.rs:216-236 (`seg_length` returns `f64` with no
  intermediate f32 narrowing; `init_lengths` sums in f64).
- Difference: the cumulative `lengths[]` differ by at most a fraction of an f32 ulp per
  segment. `DistFromPrev` is then narrowed back to f32 in both (Rust transports.rs:424-425
  casts `as f32`), so the observable distances differ by sub-millimeter at yard scale — far
  below any client-visible or timing threshold. Not reproducible as a gameplay difference.
- Suggested fix: none required. If exact bit-parity with the reference is ever wanted,
  narrow each `seg_length` result to f32 before accumulating in `init_lengths`. Do NOT apply
  without a parity-bit motivation; the f64 path is strictly more accurate.
- Resolution: FIXED, and the premise is sharper than filed. `SegLengthCatmullRom`
  (`spline.cpp:161-178`) accumulates f32 step distances into a `double` and then **returns `float`**;
  `initLengths` (`spline.impl.h:79-88`) adds that already-rounded float into the `double` array. The
  step math here was already f32 via `Vec3::length()` — the only missing piece was the RETURN
  narrowing, not the accumulator.
  `init_lengths` now narrows each `seg_length` to f32 before the f64 accumulate. The test is
  non-vacuous by construction: it asserts the two sums differ before asserting which one is right.
  RED: `left: 283.9818305969238 / right: 283.9818344116211`.
  Reachability: all 9 spawned `MO_TRANSPORT` routes. Effect is sub-millimetre on `dist_from_prev`;
  applied for bit-parity per "match upstream exactly".

## F2: degenerate-path floor is len<4 vs the reference's effective len>=2 [severity: minor]
- C++: src/game/Maps/TransportMgr.cpp:79-126 — accepts any taxi path with >=2 nodes
  (`allPoints[1]` / `allPoints[size-2]` need 2; the keyframe loop `1..size-1` plus
  `MANGOS_ASSERT(!keyFrames.empty())` requires >=3 to survive). A 3-node path yields one
  keyframe.
- Rust: crates/world-core/src/transports.rs:341-343 — `if path.len() < 4 { return None }`.
- Difference: a 3-node taxi path that the reference would accept (one keyframe) is rejected
  by the Rust port (route logged + skipped). All nine classic MO_TRANSPORT routes have far
  more than 4 nodes, so this is not observable on live data; it is a stricter robustness
  floor, not a faithful-behavior loss for any real input.
- Suggested fix: none required for classic. If strict parity on the floor is desired, lower
  the guard to `path.len() < 3` (and rely on `keyframes.is_empty()` for the final reject).
  Do NOT apply absent a real <4-node route.
- Resolution: REFUTED — **the reference's effective floor is FOUR nodes, not two, and lowering our
  guard would import a crash.** The keyframe loop is `1..size-1`, so: 2 nodes gives zero keyframes and
  `MANGOS_ASSERT(!keyFrames.empty())` (`TransportMgr.cpp:125`) aborts; 3 nodes gives exactly one
  keyframe, and the per-leg spline loop `for i in 1..keyFrames.size()` then never runs, leaving
  `KeyFrame::Spline` at its `nullptr` ctor value (`TransportMgr.h:52-53`) for `Transport::Update` to
  dereference.
  The port's `path.len() < 4` guard is therefore correct and stays; the doc comment now records the
  derivation so this is not re-opened.
  Reachability measured from `data/dbc/TaxiPathNode.dbc` (9,582 rows): **zero** taxi paths of any kind
  have fewer than 4 nodes, and the 9 MO_TRANSPORT routes carry 13-37.

# Acknowledged divergences
- Architecture translation (KNOWN, accepted): upstream moves one `Transport` object between
  maps; the port uses a shared-epoch `TransportSchedule` read independently by each map task
  (`progress()` wrapped for frame lookup, `elapsed_ms()` unwrapped for the create timestamp).
  Verified the observable behavior is preserved: both map tasks derive the same position from
  the same pure clock, and the create block carries the same unwrapped progress the client
  animates from.
- Runtime orientation: C++ `Transport::Update` (Transports.cpp:406) writes
  `atan2(dir.y,dir.x)+M_PI` WITHOUT `NormalizeOrientation`; the Rust runtime
  (transports.rs:849) normalizes. Since `atan2 ∈ [-π,π]`, `atan2+π ∈ [0,2π]`, so normalization
  only differs at the exact 2π endpoint (→0). Negligible, and MO_TRANSPORT runtime positions
  are not broadcast anyway (the client self-animates). Not a finding.
- `path_progress == 0` early-return: Rust `advance` returns `Docked` at progress 0
  (transports.rs:834); C++ skips the position recompute (`if (IsMoving() && pathProgress)`,
  Transports.cpp:400) and retains the create position. Both resolve to frame[0]'s node = the
  create position. Observationally equivalent. Not a finding.
- Inter-map teleport hand-off off-by-one (examined closely, NOT a divergence): C++ checks the
  Teleport flag on the frame stepped ONTO (after one `MoveToNextWayPoint`) and jumps to
  `m_nextFrame`; Rust checks the flag on the frame stepped OFF and jumps to `current+1`. Both
  resolve to "leaving the teleport-flagged frame → jump to the following frame," at the same
  progress value, because every teleport frame has an effectively-empty moving window
  (loop-closer: `NextArriveTime==DepartureTime`; mid-path map change: `NextDistFromPrev==0`).
  Confirmed equivalent for both the loop-closer and mid-path map-change cases. KNOWN reports
  crossings as field-verified. Not a finding.
- `progress()` zero-period guard (transports.rs:721): returns 0 instead of the C++
  `% GetPeriod()` divide-by-zero. Safety improvement; period is always DB-set. Not a finding.

# Deferred (tracked)
- Deeprun Tram is `GAMEOBJECT_TYPE_TRANSPORT` (ElevatorTransport, TransportAnimation.dbc) —
  deferred to that type's slice (KNOWN). The Rust `KeyFrame` has no `Update` field; the
  ElevatorTransport runtime path (Transports.cpp:442-488) is out of this slice.
- The mid-course client-refresh quirk for ferry paths 303/293 (`keyFrames[12].Update = true`,
  TransportMgr.cpp:296-299) — deferred (KNOWN). Confirmed harmless to omit: `IsUpdateFrame()`
  is defined (TransportMgr.h:77) but NEVER called anywhere in the classic codebase (the
  refresh handling exists only in WotLK+); the only writer is the path-303/293 line. Omitting
  the `Update` field loses no observable classic behavior.

# Ledger & tag discrepancies
None. Provenance tags checked against the reference:
- transports.rs:4-5, 92, 100, 129, 247, 310, 561, 604, 645, 736, 806, 862 all point at the
  correct files/symbols (TransportMgr.cpp `GenerateWaypoints`, Transports.cpp
  `Transport::Update`/`CalculateSegmentPos`/`CalculatePassengerPosition`, spline.cpp
  `s_catmullRomCoeffs`, spline.h `STEPS_PER_SEGMENT`/`SplineBase`).
- CATMULL_ROM matrix (transports.rs:93-98) matches spline.cpp:63-67 value-for-value.
- STEPS_PER_SEGMENT=3 (transports.rs:101) matches spline.h:58.
- create_transport tags (update.rs:670-672) match `Transport::Create` flag set and
  `Object::BuildMovementUpdate` field order (Object.cpp:349-391).
- DB-period override (transports.rs:684-691) matches MapManager::LoadTransports
  (Transports.cpp:89-90: `pathTime = period; keyFrames.back().DepartureTime = period`).

# Out of scope
- ElevatorTransport (GAMEOBJECT_TYPE_TRANSPORT) runtime — separate slice (see Deferred).
- TransportAnimation/TransportRotation DBC loading (TransportMgr.cpp:28-33, 305-333) — tied to
  the ElevatorTransport type slice.

# Coverage
- C++ symbols in slice: GenerateWaypoints, SplineRawInitializer, SplineBase
  (InitCatmullRom/EvaluateCatmullRom/EvaluateDerivativeCatmullRom/SegLengthCatmullRom/
  init_spline/initLengths/length), KeyFrame, TransportTemplate, Transport::Create,
  Transport::Update, CalculateSegmentPos, MoveToNextWayPoint, TeleportTransport,
  GenericTransport::AddPassenger/RemovePassenger/AddPetToTransport, UpdatePosition,
  UpdatePassengerPositions/UpdatePassengerPosition, CalculatePassengerOrientation/Position/
  Offset, BuildMovementUpdate's UPDATEFLAG_TRANSPORT block. All mapped via tags to
  crates/world-core/src/transports.rs + update.rs:create_transport + world.rs rider carry.
  Missing: none in scope.
- Delegated (wow_srp/gtker): MovementBlock_UpdateFlag_Transport is the typed crate's transport
  sub-flag; create-block layout pinned by golden test
  `transport_create_matches_the_reference_byte_layout` (update.rs:2594-2654) — PASS shape
  verified (flags 0x40|0x10|0x02, position+facing, ALL=1, path-progress). ONTRANSPORT bit
  value (0x02000000) handled in the wire crate, out of this slice (and per KNOWN already
  corrected from the typed crate's wrong 0x200).
- Tests run: `cargo nextest run -p world-core --no-run` — compiles clean (build only, as
  specified). Unit tests present in transports.rs (catmull_rom_passes_through_its_controls,
  waypoints_carry_monotonic_clocks, the_clock_docks_then_sails) and the create golden in
  update.rs.
