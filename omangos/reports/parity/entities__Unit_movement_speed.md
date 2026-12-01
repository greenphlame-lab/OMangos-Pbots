---
area: entities
slice: entities__Unit_movement_speed (SetSpeedRate/UpdateSpeed, base speed table, Mount/Unmount, MOVEFLAG state, SMSG_FORCE_*/SPLINE_SET speed opcodes, MonsterMove, SetWalk)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F3 all resolved; re-verified against the code, the oracle constants and the wire golden test 2026-08-03)
checked: 2026-06-15
---

# Summary
The implemented floor is faithful: the base move-speed table (2.5 / 7.0 / 4.5 /
4.722222 / 2.5) matches `baseMoveSpeed[]` byte-for-byte, the run-speed aura math in
`refresh_run_speed` reproduces `Unit::UpdateSpeed`'s boost-then-slow ordering (boost via
`main_speed_mod`, slow as a separate `(100+slow)/100` multiply), the forced/spline split
in `SetSpeedRate` is mirrored (owner gets `SMSG_FORCE_RUN_SPEED_CHANGE`, observers
`SMSG_SPLINE_SET_RUN_SPEED`), and `UNIT_FIELD_MOUNTDISPLAYID` set/clear matches
`Mount`/`Unmount`. Two real divergences exist in the wire layer: (F1) the player create
block always emits the *base* six speeds, ignoring any active speed-changing aura or mount,
so a sprinting/slowed/mounted player is created to a new observer at 7.0 yd/s until the next
speed broadcast; (F2) the create/spline `turn_rate` field is `std::f32::consts::PI`
(`db0f4940`) where the 1.12 client expects the literal `3.141594f` (`e00f4940`) — a one-ULP
wire-byte mismatch that the golden test pins to the wrong value. The mounted/swim per-aura
speed scaling is genuinely absent but is covered by the KNOWN deferral.

# Findings
## F1: Player create block emits base speeds, not the unit's current speed [severity: minor]
- C++: `src/game/Entities/Unit.cpp:8763` (`Unit::GetSpeed` = `m_speed_rate[mtype] *
  baseMoveSpeed[mtype]`), consumed by `Object::BuildMovementUpdate`'s `UPDATEFLAG_LIVING`
  arm, which writes each `GetSpeed(MOVE_*)` into the create. A unit with an active speed
  aura (sprint +70%, a slow, or a speed mount) creates to a fresh observer at its *current*
  rate.
- Rust: `crates/world-core/src/update.rs:179` (`PLAYER_SPEEDS` const = base 2.5/7.0/4.5/…)
  passed unconditionally to `wire::living_create_movement` at `update.rs:469` and `:2751`.
  The `CreateSpeeds` struct (`crates/wire/src/lib.rs:229`) is already parameterized, so the
  divergence is purely that the caller never threads the player's live speed rate in.
- Difference: player A casts Sprint (MOD_INCREASE_SPEED +70% -> run 11.9 yd/s); the server
  correctly sends `SMSG_FORCE_RUN_SPEED_CHANGE` 11.9 to nearby clients. Player B then walks
  into range: B's `SMSG_UPDATE_OBJECT` create for A carries run=7.0, so B briefly renders A
  at base run until A's next speed change re-broadcasts. Observable as a one-time speed pop
  on the observer's screen; self-create is also affected for relog-while-buffed. Minor
  because it self-corrects on the next speed packet and the slice's own speed-aura surface
  (run only) is narrow today.
- Suggested fix: derive the six `CreateSpeeds` from the unit's current `m_speed_rate`
  equivalent (the same value `refresh_run_speed` computes) at create time rather than using
  the `PLAYER_SPEEDS` const. Do NOT apply.
- Resolution: both player-create sites passed the bare `update::PLAYER_SPEEDS` const, so a buffed/slowed/mounted player created to a fresh observer at base 7.0. `live_speeds` in `crates/world-core/src/world.rs` now returns `wire::CreateSpeeds { run: MoveType::Run.base_speed() * self.run_speed_rate(holder), swim: MoveType::Swim.base_speed() * self.swim_speed_rate(holder), ..update::PLAYER_SPEEDS }` and both create sites call it (`let speeds = self.live_speeds(player.guid);` on self-create and `let speeds = self.live_speeds(guid);` on observer-create), threading it into `update::create_player`. Matches `Unit::GetSpeed` (`Unit.cpp:8765` `m_speed_rate[mtype] * baseMoveSpeed[mtype]`) as consumed by `BuildMovementUpdate`'s `UPDATEFLAG_LIVING` arm; base speeds re-checked by number against `baseMoveSpeed[]` (`Unit.cpp:67-75`, 2.5/7.0/4.5/4.722222/2.5/3.141594). Swim was threaded as well as run (the ledger's "only `run`" note is now stale in the port's favour) — walk/run-back/swim-back/turn have no modelled rate modifier. Pinned by `the_ghost_aura_speeds_up_swimming_as_well_as_running` in `crates/world-core/src/world.rs`, which asserts `live_speeds(player).run == 7.0 * 1.25` and `.swim == 4.722222 * 1.25` under spell 8326. The four surviving `PLAYER_SPEEDS` call sites (`update.rs` ×2, `update/player_create.rs` ×2) are all inside `#[test]`/`#[tokio::test]` bodies, not production paths.

## F2: turn_rate wire field is PI, upstream is the literal 3.141594f [severity: minor]
- C++: `src/game/Entities/Unit.cpp:74` — `baseMoveSpeed[MOVE_TURN_RATE] = 3.141594f`
  (`e00f4940`). This exact value is what `BuildMovementUpdate` and the
  `SMSG_SPLINE_SET_TURN_RATE` / `MSG_MOVE_SET_TURN_RATE` paths emit.
- Rust: `crates/world-core/src/update.rs:42` (`TURN_RATE = std::f32::consts::PI`,
  `3.14159265`, bytes `db0f4940`), used in `PLAYER_SPEEDS` (`update.rs:185`) and the
  creature movement block (`update.rs:1075`). The wire golden test at
  `crates/wire/src/lib.rs:783` asserts the speeds with `std::f32::consts::PI`, so it pins the
  divergent value to itself and passes.
- Difference: every create/turn-rate packet differs from a reference server by one ULP in
  the turn_rate float (`db0f4940` vs `e00f4940`). The client uses turn rate cosmetically
  (no movement-interpolation or collision effect in 1.12), so this is not gameplay-visible,
  but it IS a byte-level wire mismatch in a movement field and the golden test enshrines the
  wrong constant.
- Suggested fix: define `TURN_RATE` as the exact literal `3.141594_f32` (matching the C++
  source typo-constant) and update the golden test at `lib.rs:783` to the same literal. Do
  NOT apply.
- Resolution: the constant was `std::f32::consts::PI` (`db0f4940`), one ULP off the reference's literal. `TURN_RATE` in `crates/world-core/src/update.rs` is now `const TURN_RATE: f32 = 3.141_594;` with a comment naming the byte difference, and it feeds both `PLAYER_SPEEDS` and the creature movement block in the same file. Checked by number against the oracle: `baseMoveSpeed[MOVE_TURN_RATE] = 3.141594f` at `classic/src/game/Entities/Unit.cpp:74`. The golden test was corrected with it — `crates/wire/src/lib.rs` `rider_create_block_matches_the_reference_layout` builds `CreateSpeeds { …, turn_rate: 3.141_594 }` and hand-asserts the six speed floats `[2.5, 7.0, 4.5, 4.722_222, 2.5, 3.141_594]` against the reference byte stream (`cargo nextest run -p wire -E 'test(/rider_create_block_matches_the_reference_layout/)'` green 2026-08-03). `3.141_594` is the only turn-rate literal left in `crates/`; no `consts::PI` remains on the wire path.

## F3: refresh_run_speed has no 0.01 speed floor [severity: minor]
- C++: `src/game/Entities/Unit.cpp:8818` — `SetSpeedRate` does `rate = std::max(rate, 0.01f)`
  before storing/sending, so a 100% slow yields run = 7.0 * 0.01 = 0.07 yd/s, never 0.
- Rust: `crates/world-core/src/world.rs:31000` clamps `slow_percent.max(-100)`, so a -100%
  slow produces `speed = 7.0 * (100-100)/100 = 0.0` and sends 0.0.
- Difference: only reachable with a -100% MOD_DECREASE_SPEED aura (none of the common slows
  hit -100 in classic data); the observable result is a fully-stopped vs crawling player.
  Edge case, hence minor.
- Suggested fix: apply a `.max(0.01)` floor on the final computed speed in
  `refresh_run_speed`, matching `SetSpeedRate`. Do NOT apply.
- Resolution: no floor existed, so a -100% slow sent run 0.0 instead of 0.07 yd/s. `move_speed_rate` in `crates/world-core/src/world.rs` — the shared fold `run_speed_rate`/`swim_speed_rate` delegate to — now ends `// upstream: SetSpeedRate floors the rate at 0.01, so a -100% slow still crawls at 0.07yd/s.` + `rate.max(0.01)`. Checked by number against the oracle: `void Unit::SetSpeedRate(...)` opens with `rate = std::max(rate, 0.01f);` at `classic/src/game/Entities/Unit.cpp:8818`. Floored on the RATE, where upstream floors it, rather than on the final speed the finding suggested — so the floor reaches the wire through every consumer at once: `refresh_run_speed` (the `SMSG_FORCE_RUN_SPEED_CHANGE` / `SMSG_SPLINE_SET_RUN_SPEED` pair) and `live_speeds` (the create block). The report's cited `world.rs:31000` is a stale line number; the `slow_percent.max(-100)` clamp it describes is gone, the fold now keeping the single worst slow via `fold.slow.min(amount)`.

# Acknowledged divergences
- Run-speed aura recompute (`refresh_run_speed`) faithfully mirrors `Unit::UpdateSpeed`'s
  boost-then-slow math and the forced(owner)/spline(observer) packet split of
  `SetSpeedRate`; the non-stacking max for INCREASE_SPEED and min for DECREASE_SPEED is
  preserved. GM `.modify speed` rides on top as a multiplier — matches the reference's
  `m_baseSpeedRun`-style scaling intent.
- `UNIT_FIELD_MOUNTDISPLAYID` set/clear via `mount_display_update` matches `Mount`/`Unmount`.
  Taxi mounts use the no-aura `Mount(displayid)` path, which in C++ does NOT call UpdateSpeed
  (only `GetMountInfo()` mounts do); the Rust taxi path also leaves run speed at the
  taxi-flight handling, consistent.
- Base speed table and swim speed are byte-identical (`4.722222f` -> `711c9740` both sides).
- `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` round-trip (`crates/wire/src/lib.rs:614`,
  `bin/vanilla-world-server/src/server.rs:912`) mirrors `HandleForceSpeedChangeAckOpcodes`
  (guid, counter, MovementInfo, speed); the order-counter handshake matches.

# Deferred (tracked)
- Mounted-speed scaling (`SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` /
  `MOD_MOUNTED_SPEED_NOT_STACK` / `MOD_MOUNTED_SPEED_ALWAYS`, `Unit::UpdateSpeed` MOVE_RUN
  mounted branch) — covered by KNOWN "per-aura speed modifiers beyond base" + "swim/fly
  flags". Owner: the partial-port note in UPSTREAM_SYNC.md line 113 ("Missing: ... swim/fly
  flags").
- Swim-speed aura (`SPELL_AURA_MOD_INCREASE_SWIM_SPEED`, MOVE_SWIM branch) — same KNOWN
  deferral.
- `CMSG_FORCE_WALK/SWIM/RUN_BACK/SWIM_BACK/TURN_RATE_CHANGE_ACK` round-trips and the matching
  `SMSG_FORCE_*` for non-run move types — KNOWN: "CMSG_FORCE_*_SPEED_CHANGE_ACK round-trip
  beyond run-speed."
- Movement validation / anticheat (`OrderSent`/`GetAnticheat`) — out of scope per MAPPING
  Do-NOT-port (anticheat) and KNOWN deferral.

# Ledger & tag discrepancies
- The golden wire test `crates/wire/src/lib.rs:783` pins `turn_rate` to
  `std::f32::consts::PI`, which is the *divergent* value (see F2): a passing golden test that
  encodes the wrong constant. Fixing F2 must also correct this test, not just the source.
- `crates/world-core/src/update.rs:36` tag reads "upstream: classic/src/game/Movement
  (`baseMoveSpeed`)"; the actual definition lives in
  `src/game/Entities/Unit.cpp:67` (`float baseMoveSpeed[MAX_MOVE_TYPE]`). The values are
  correct (except turn_rate), but the tag points at the wrong file. Minor doc/tag fix.

# Out of scope
- Movement validation / anticheat (`WorldSession::HandleForceSpeedChangeAck`'s
  `OrderSent`/`OrderRecv` anticheat ledger) — MAPPING "Do NOT port" (Anticheat).
- The spline math (`MoveSplineInit::Launch`, Catmull-Rom path) — excluded by slice
  (movement__MoveSpline) except where the create block's flags were verified.

# Coverage
- C++ symbols in slice: baseMoveSpeed table, `UpdateSpeed`, `SetSpeedRate`, `GetSpeed`,
  `GetXYFlagBasedSpeed`, `Mount`/`Unmount`, `SetWalk`, `IsWalking`, `SetSpeed2Opc_table`,
  `BuildMovementUpdate` LIVING arm — all located and compared. Mapped via tags: the
  MOUNTDISPLAYID, UpdateSpeed-decrease, RUN_SPEED, and FORCE_RUN_SPEED_CHANGE counterparts.
  Missing (untracked findings): none — the gaps land under KNOWN deferrals; the two wire
  divergences (F1/F2) and the floor edge (F3) are present-surface faithfulness findings.
- Delegated (wow_world_messages): `SMSG_FORCE_RUN_SPEED_CHANGE`, `SMSG_SPLINE_SET_RUN_SPEED`,
  `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` go through the typed crate at the world.rs/server.rs call
  sites as MAPPING prescribes; the create block + turn_rate are hand-written in crates/wire
  with a golden test (which mis-pins turn_rate — see F2). Run-speed change layout: no
  standalone golden byte test found for `SMSG_FORCE_RUN_SPEED_CHANGE` body, but it is a
  typed-crate message (delegated), so not a finding.
- Tests run: `cargo nextest run -p world-core` -> 298 passed, 8 skipped.
