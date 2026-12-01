---
area: entities
slice: entities__Unit_mount — Unit::Mount / Unmount / MountEntry / UnmountEntry, SPELL_AURA_MOUNTED, CMSG_MOUNTSPECIAL_ANIM, run-speed interaction
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F4 all resolved; F1 re-verified against the code and the live DB 2026-08-03)
checked: 2026-06-15
---

# Summary
The player-mount subsystem is, as KNOWN predicted, essentially absent: there is no
`SPELL_AURA_MOUNTED` (type 78) handler, no mounted-speed aura types (32/130/172), no
`CMSG_MOUNTSPECIAL_ANIM` handler, and no mount cast-block conditions (water/indoors/area).
This is above the level-≤12 starter band and is a MISSING/ACKNOWLEDGED gap rather than a
divergence — the run-speed plumbing (`run_speed_rate` / `refresh_run_speed`, just added)
is the natural hook but is not yet driven by mount auras. The ONE mount path that exists —
taxi flight — correctly sets and clears `UNIT_FIELD_MOUNTDISPLAYID` via
`update::mount_display_update`. The in-range creature path (`creature_addon.mount` →
`Creature::LoadCreatureAddon`) renders MOUNTDISPLAYID correctly in the create block and is
PARITY. The only behavioral note worth flagging is that `run_speed_rate` reads
`AURA_MOD_INCREASE_SPEED` (31) but not the three mounted-speed aura types, so even if a
mount aura were applied today the speed boost would be silently dropped.

# Findings

## F1: No SPELL_AURA_MOUNTED (78) handler — player mounts entirely unimplemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp:1629 (`Aura::HandleAuraMounted`) — on apply, resolves
  `m_miscvalue` as a creature_template, picks a display id (`Creature::ChooseDisplayId` +
  gender-random model), stores it in the modifier amount, and calls `target->Mount(display_id, this)`;
  on remove calls `target->Unmount(this)`. `Unit::Mount` (Unit.cpp:8030) sets
  `UNIT_FIELD_MOUNTDISPLAYID`, removes `AURA_INTERRUPT_FLAG_MOUNTING` auras, and (for
  creature-info mounts) re-derives run speed.
- Rust: MISSING. `crates/world-core/src/auras.rs` defines no `AURA_MOUNTED` constant; the
  aura dispatch has no arm for type 78. Tag searched: `upstream:.*Mount`, `AURA_MOUNTED`,
  `mounted` — only the taxi and creature-addon paths exist.
- Difference: casting any player mount spell (e.g. 458 "Brown Horse", display via
  creature_template) produces no MOUNTDISPLAYID change, no model, and no speed boost. Out of
  the implemented level band, so no live consumer regresses today.
- Suggested fix: when the consumer arrives, add `AURA_MOUNTED = 78`, resolve the misc-value
  creature_template's displayid (as taxi already does at world.rs:22051), set MOUNTDISPLAYID
  via `update::mount_display_update`, and unset on aura removal. Do NOT apply now (no caller).
- Resolution: aura type 78 had no constant and no dispatch arm, so a mount spell changed neither model nor speed. `AURA_MOUNTED: u32 = 78` now exists in `crates/world-core/src/auras.rs`, and `aura_side_effects` in `crates/world-core/src/world.rs` gained an `auras::AURA_MOUNTED` arm that reads the effect's `misc_value` as a creature entry, resolves `NpcStore::creature_display(entry)`, writes `UNIT_FIELD_MOUNTDISPLAYID` (133) through `broadcast_raw_near` (0 on removal), purges the mount-interrupt auras via `interrupt_auras(self, holder, mount_interrupt_mask(apply))` and refreshes the run speed — including upstream's two early-outs, `Aura::HandleAuraMounted`'s `if (!ci) return;` (unknown entry → `display == 0` → `continue`, no field write) and `Unit::Mount`'s `if (!displayid || (IsMounted() && aura && amount != GetMountID())) return false;` (a different model already up → no overwrite). `active_mount_display` in the same file reconstructs the display for a late create block, and `move_speed_rate` keys `IsMounted()` off it so the mounted 32/130/172 aura set is selected. Pinned by `mount_ground_speed_reads_the_mounted_speed_effect`, `a_mount_aura_cannot_displace_a_taxi_or_command_mount`, `mounting_and_dismounting_purge_different_interrupt_masks`, `a_second_mount_replaces_the_first` and `pursuit_of_justice_multiplies_the_mount_speed_and_never_implies_a_mount` (`cargo nextest run -p world-core -E 'test(/mount/)'` — 33 selected tests green 2026-08-03). Live DB 2026-08-03: 126 `vanilla.spell_template` rows carry aura 78 (`select count(*) from vanilla.spell_template where 78 in (effectapplyauraname1,effectapplyauraname2,effectapplyauraname3)`), matching the row count the ledger cites.

## F2: Mounted-speed aura types (32/130/172) not read by run_speed_rate [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp:2889 (`HandleAuraModIncreaseMountedSpeed`, bound for
  types 32 `MOD_INCREASE_MOUNTED_SPEED`, 130 `MOD_MOUNTED_SPEED_ALWAYS`, 172
  `MOD_MOUNTED_SPEED_NOT_STACK`) just calls `UpdateSpeed(MOVE_RUN, true)`, which folds the
  mounted-speed modifiers into the run rate while mounted.
- Rust: crates/world-core/src/world.rs:31188 (`run_speed_rate`) iterates auras but only
  matches `AURA_MOD_DECREASE_SPEED` (33) and `AURA_MOD_INCREASE_SPEED` (31). The three
  mounted-speed types are silently ignored.
- Difference: were a mount aura applied today, the rider would render mounted but move at
  foot speed. Coupled with F1; not a live regression.
- Suggested fix: extend `run_speed_rate` to fold the mounted-speed aura types when the holder
  is mounted, alongside the F1 work. Do NOT apply now.
- Resolution: FIXED — already, and the dispatch's suspicion was right.
  `speed_aura_kinds(MoveType::Run, mounted = true)` returns `(32, Some(130), Some(172))`, with
  `mounted` = `active_mount_display(holder) != 0`, i.e. upstream's `IsMounted()`. All three constants
  verified BY NUMBER against `SpellAuraDefines.h`.
  Pinned by `pursuit_of_justice_multiplies_the_mount_speed_and_never_implies_a_mount`, which also pins
  the trap this finding did not mention: carrying aura 172 must NOT imply `IsMounted()`.

## F3: AURA_INTERRUPT_FLAG_MOUNTING / _DISMOUNT not honored [severity: minor]
- C++: Unit.cpp:8036 / 8052 — `Mount` removes auras with `AURA_INTERRUPT_FLAG_MOUNTING`
  (0x00020000, bit 17); `Unmount` removes auras with `AURA_INTERRUPT_FLAG_DISMOUNT`
  (0x00000040, bit 6). Definitions: src/game/Spells/SpellDefines.h:368, 379.
- Rust: MISSING. The interrupt-flag machinery exists (crates/world-core/src/auras.rs:115,
  world.rs damage/standing arms) but no mount/dismount trigger feeds it; the taxi path at
  world.rs:22091/22227 sets MOUNTDISPLAYID without consulting interrupt flags.
- Difference: taxi mounting today does not strip mounting-cancelled auras. In practice the
  taxi flow locks the client and few such auras are live in the level band, so observable
  impact is negligible; flagged for completeness.
- Suggested fix: route taxi mount/dismount (and the future F1 mount) through a helper that
  removes `AURA_INTERRUPT_FLAG_MOUNTING` / `_DISMOUNT` auras. Do NOT apply now.
- Status 2026-08-02: **substantive arm FIXED; the taxi arm remains.** `mount_interrupt_mask`
  (`0x0002_0000` MOUNTING / `0x0000_0040` DISMOUNT, verified against `SpellDefines.h:368,379`) is wired
  into the `AURA_MOUNTED` apply/remove and purges BEFORE the model write, exactly where `Unit::Mount`
  places it. Pinned by `mounting_and_dismounting_purge_different_interrupt_masks`. The `AURA_MOUNTED`
  handler this finding said was missing is also fully implemented.
  Residual: the TAXI path — upstream's one genuine non-aura `Unit::Mount` caller (`Player.cpp:17492`) —
  does not purge. Takeoff is `world/taxi_state.rs:259`, landing is `world.rs:41355`; fixing only the
  `world.rs` half would leave a split handler, so it was left whole. **Needs
  `crates/world-core/src/world/taxi_state.rs`.**
- Correction to this finding's suggested fix: do NOT also route `set_custom_mount` through it. Current
  CMaNGOS `.mount` / `.modify mount` go through `ModifyMountCommandHelper` (`Level1.cpp:2000`), which
  CASTS A MOUNT SPELL rather than calling `Unit::Mount` — the port's doc comment there ("This is
  `Unit::Mount(displayid, nullptr)`") overstates the correspondence.
- Resolution: FIXED — the taxi arm landed. New `MapState::purge_mount_interrupts` carrying
  `Unmount`'s `if (!GetMountID()) return false;` guard, called at `world/taxi_state.rs:255` (boarding)
  and in `land_taxi`, both BEFORE the model write, matching where `Unit::Mount` places it.
  `set_custom_mount` deliberately NOT routed through it, per the correction recorded earlier — current
  CMaNGOS `.mount` casts a mount spell rather than calling `Unit::Mount`.
  RED: `boarding purges AURA_INTERRUPT_FLAG_MOUNTING` with both purges removed.

## F4: Mount cast-block conditions (water / indoors / area) absent [severity: minor]
- C++: src/game/Spells/Spell.cpp:5757 — `CheckCast` for `SPELL_AURA_MOUNTED` returns
  `SPELL_FAILED_NO_MOUNTS_ALLOWED` in (high) water, and area/no-fly checks return
  `SPELL_FAILED_NOT_HERE` (5788); Spell.cpp:4620 gates outdoor-only. "Already mounted" is
  guarded by `Unit::Mount` returning false when an aura mount's amount differs from the
  current mount id (Unit.cpp:8033).
- Rust: MISSING — no player-mount cast path exists, so none of these checks are present.
- Difference: no live consumer; deferred with F1. The taxi path's own "already mounted" guard
  IS present and correct (`ERR_TAXIPLAYERALREADYMOUNTED`, world.rs:22032-22033) and combat/dead
  gating is present (world.rs:22020-22028).
- Suggested fix: implement alongside F1 when player mounts land. Do NOT apply now.
- Status 2026-08-02: **PREMISE CONFIRMED, blocked on a file outside the batch.** Genuinely absent — no
  `SPELL_FAILED_ONLY_ABOVEWATER`, `NO_MOUNTS_ALLOWED` or `NOT_SHAPESHIFT` anywhere in the workspace.
  `Spell::CheckCast` (`Spell.cpp:5757-5807`) needs five gates: high liquid -> ONLY_ABOVEWATER;
  transport -> NO_MOUNTS_ALLOWED; the AQ40 mount-id switch (25863/26655/26656/31700 and
  25953/26054/26055/26056 on map 531) -> NOT_HERE; `Map::IsMountAllowed` (dungeon plus
  `instance_template.mountAllowed`) -> NO_MOUNTS_ALLOWED; `GetAreaId() == 35` -> NO_MOUNTS_ALLOWED; and
  `IsInDisallowedMountForm` (any form except NONE, the three warrior stances, SHADOW and STEALTH) ->
  NOT_SHAPESHIFT.
- Needs `crates/world-core/src/world/cast_state.rs` — the per-aura `CheckCast` arm has no counterpart
  there at all, so there is no seam to hang it on. The arm must sit in that file's gate chain between
  the mounted check (`cast_state.rs:662`) and reagents, to keep the fail-reason byte ordering.
- Resolution: FIXED — all five `Spell::CheckCast` gates, placed in `world/cast_state.rs`'s chain
  BETWEEN the mounted check and reagents so the fail-reason byte ordering is preserved. Reason bytes
  verified by number (`0x50`, `0x4b`, `0x35`, `0x3d`). New `MapData.mount_allowed` fed by
  `entities::load_map_mount_allowed`, with a hand-authored `.sqlx` entry whose hash was verified as
  sha256 of the query string.
  RED: with the arm disabled, `swimming refuses the mount with ONLY_ABOVEWATER / left: None`.
- One seam left untested and stated plainly: the dungeon arm is pinned through a pure
  `map_refuses_mount` helper rather than end to end, because the harness cannot build a `Map.dbc` row —
  `InstanceType` lives in a `wow_world_base` version world-core does not depend on. A `Dbc::push_map`
  seam in `crates/dbc` would close it.

# Acknowledged divergences
- Creature addon mounts (in-range): crates/world-core/src/update.rs:903-906 sets
  `unit_mountdisplayid` from `addon.mount` in the creature create block; loaded by
  `load_creature_addons` (entities.rs:3879) from `creature_addon` / `creature_template_addon`.
  This faithfully mirrors `Creature::LoadCreatureAddon` rendering MOUNTDISPLAYID — PARITY.
- Taxi mount/dismount: `update::mount_display_update` (update.rs:1147) sets MOUNTDISPLAYID on
  takeoff (world.rs:22090) and clears it (display 0) on landing (world.rs:22227), broadcast to
  observers — the observable on/off-mount transition matches `Unit::Mount`/`Unmount`.
- run_speed_rate non-stacking max/min and 0.01 floor (world.rs:31199-31216) faithfully mirror
  `UpdateSpeed`'s non-stacking boost/slow and `SetSpeedRate` floor for the speed types it does
  handle (31/33). The live-speed create block (`live_speeds`, world.rs:31222) threads this into
  observer creates as intended.

# Deferred (tracked)
KNOWN states: "Mounts (level 40) are above the level-≤12 starter band, so there may be NO
current Rust consumer — report the gap as ACKNOWLEDGED/MISSING ... the speed-aura plumbing
(run_speed_rate, just added) is the natural hook." F1-F4 are exactly this documented gap and
are therefore DEFERRED, not untracked. No named milestone/task id is attached in KNOWN beyond
the "Entities/Movement rows partial" note; recommend the ledger gain an explicit
"Missing — player mounts (AURA_MOUNTED 78 + mounted-speed 32/130/172 + mount CheckCast)" owner
row so this stops reading as an untracked gap.

# Ledger & tag discrepancies
- The provenance tag at update.rs:1145 (`upstream: Unit::Mount / Unmount —
  UNIT_FIELD_MOUNTDISPLAYID`) is accurate for the MOUNTDISPLAYID field but the function only
  reproduces the field write, not the surrounding `Mount`/`Unmount` behavior (interrupt-flag
  removal, speed re-derivation). Not wrong, but the tag overstates coverage; the missing
  side-effects are F2/F3.
- KNOWN lists the gap qualitatively but UPSTREAM_SYNC.md has no explicit "Missing — owners"
  row for player mounts (see Deferred). Recommend adding one so F1-F4 are formally tracked.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/anticheat symbols in this slice).

# Coverage
- C++ symbols in slice: `Unit::Mount`, `Unit::Unmount`, `Unit::MountEntry`, `Unit::UnmountEntry`,
  `Aura::HandleAuraMounted` (78), `Aura::HandleAuraModIncreaseMountedSpeed` (32/130/172),
  `HandleMountSpecialAnimOpcode` (CMSG_MOUNTSPECIAL_ANIM 0x171), `Spell::CheckCast` mount gates
  = 8 symbols. Mapped via tags: 1 (MOUNTDISPLAYID field write, taxi + addon paths). Missing:
  HandleAuraMounted, HandleAuraModIncreaseMountedSpeed (×3 types), MountSpecialAnim opcode,
  mount CheckCast conditions, interrupt-flag removal.
- Constants verified against CPP_ROOT: SPELL_AURA_MOD_INCREASE_SPEED=31, MOD_INCREASE_MOUNTED_SPEED=32,
  MOUNTED=78, MOD_MOUNTED_SPEED_ALWAYS=130, MOD_MOUNTED_SPEED_NOT_STACK=172 (SpellAuraDefines.h
  166-307); AURA_INTERRUPT_FLAG_DISMOUNT=0x40, _MOUNTING=0x20000 (SpellDefines.h:368/379);
  CMSG_MOUNTSPECIAL_ANIM=0x171 (Opcodes.cpp:397). Rust AURA_MOD_INCREASE_SPEED=31,
  AURA_MOD_DECREASE_SPEED=33 (auras.rs:28-30) match. No mismatched constants found.
- Delegated (wow_srp/gtker): none — MOUNTDISPLAYID goes through the typed UpdatePlayer builder
  (`set_unit_mountdisplayid`), which is the prescribed path; taxi golden coverage is outside
  this slice.
- Tests run: none (read-only audit; no mount-specific test exists to run — TEST_CMD not
  invoked since the gap is structural absence, not a behavioral regression).
