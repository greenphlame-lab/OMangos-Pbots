---
area: combat (environmental damage — breath / fatigue / lava / slime)
slice: src/game/Entities/Player.cpp — MirrorTimer (class), Player::EnvironmentalDamage, UpdateMirrorTimers, CheckMirrorTimerActivation/Deactivation, OnMirrorTimerExpirationPulse, GetMirrorTimerMaxDuration, SetWaterBreathingIntervalMultiplier, SetEnvironmentFlags, SendMirrorTimerStart/Stop/Pause, SendMirrorTimers, FreezeMirrorTimers, UpdateTerainEnvironmentFlags / getLiquidStatus
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-14
---

# Summary
The entire breath / fatigue / lava-slime survival subsystem is unported. There is no MirrorTimer
state, no per-tick UpdateMirrorTimers driver, no liquid-status environment-flag updater
(UpdateTerainEnvironmentFlags), and none of the three client opcodes (SMSG_START_MIRROR_TIMER 0x1D9,
SMSG_PAUSE_MIRROR_TIMER 0x1DA, SMSG_STOP_MIRROR_TIMER 0x1DB) or SMSG_ENVIRONMENTALDAMAGELOG (0x1FC)
exist in crates/wire or anywhere in the workspace. A player fully submerged never starts a breath
bar, never drowns, never fatigues in deep sea, and never takes lava damage. This is consistent with
the sibling report combat__Unit_DealDamage.md F2 (which flags EnvironmentalDamage as unported) and is
larger than just the damage entry point: the timer protocol and liquid driver are both absent. The
data plumbing to drive it partially exists — `terrain::HeightMap::liquid_at` returns surface level +
a LIQUID_* kind — but it cannot distinguish slime from magma (see F2), and there is no equivalent of
cmangos's `getLiquidStatus` returning the LIQUID_MAP_{ABOVE,WATER_WALK,IN,UNDER}_WATER status bits
that every environment-flag decision in `UpdateTerainEnvironmentFlags` keys off. This slice is a
genuine untracked gap: the ledger lists Combat/Movement as `partial` but does not name breath/
fatigue/lava under any "Missing — owners" entry, so it is a finding, not a deferral.

# Findings

## F1: Mirror-timer survival subsystem entirely unported [severity: major] [reachability: reachable]
- C++: `src/game/Entities/Player.cpp:156-345` (the `MirrorTimer` class: FetchStatus/Stop/Start/
  SetRemaining/SetDuration/SetFrozen/SetScale/Update), `:1010-1058` (`EnvironmentalDamage`),
  `:1098-1151` (`GetWaterBreathingInterval`, `SetWaterBreathingIntervalMultiplier`,
  `SetEnvironmentFlags`), `:1153-1222` (`SendMirrorTimerStart/Stop/Pause`, `FreezeMirrorTimers`,
  `SendMirrorTimers`), `:1224-1370` (`UpdateMirrorTimers`, `CheckMirrorTimerActivation`,
  `CheckMirrorTimerDeactivation`, `OnMirrorTimerExpirationPulse`, `GetMirrorTimerMaxDuration`,
  `GetMirrorTimerBuff`), driven each tick from `Player::Update` at `:1420`.
- Rust: MISSING. No counterpart in crates/world-core (searched `mirror`, `breath`, `drown`,
  `fatigue`, `underwater`, `environmental`, `magma`, `slime`; the only hits are unrelated boss
  spell names in crates/content/src/kalimdor/moonglade.rs). No `m_mirrorTimers`, `m_environmentFlags`,
  `m_lastLiquid`, `EnvironmentalDamage`, or feign-death-kill timer state on the player.
  (tag searched: `upstream:.*MirrorTimer`, `upstream:.*EnvironmentalDamage`,
  `upstream:.*UpdateMirrorTimers` — none.)
- Difference: a submerged player (ENVIRONMENT_FLAG_UNDERWATER) never has the BREATH timer started, so
  the breath bar never appears and OnMirrorTimerExpirationPulse → EnvironmentalDamage(DAMAGE_DROWNING,
  MaxHealth/5 + urand(0, level-1)) never fires. Concrete divergence: a level-40 player with 1500 HP
  held underwater past CONFIG_UINT32_MIRRORTIMER_BREATH_MAX seconds takes 0 damage in the port vs a
  drowning pulse of 300 + urand(0,39) every 2s in cmangos. Likewise FATIGUE in high sea and LAVA
  (IsInMagma → urand(CONFIG_UINT32_ENVIRONMENTAL_DAMAGE_MIN, _MAX)) never trigger. Slime damage is
  commented out upstream (Undercity bug, `:1319-1321`) so its absence in the port is harmless.
- Suggested fix: port the MirrorTimer value type and the four-timer array
  (FATIGUE/BREATH/FEIGNDEATH/ENVIRONMENTAL), the per-tick UpdateMirrorTimers from Player::Update, and
  EnvironmentalDamage, plus the three SMSG mirror-timer encoders and SMSG_ENVIRONMENTALDAMAGELOG.
  Reuse the existing damage/absorb path for DAMAGE_LAVA (fire) and the DealDamage self-damage entry.
  Do NOT apply.

## F2: Liquid driver + slime/magma data dependency [severity: major] [reachability: reachable]
- C++: `src/game/Entities/Player.cpp:19258-19321` (`UpdateTerainEnvironmentFlags`) calling
  `Terrain::getLiquidStatus(x, y, z, MAP_ALL_LIQUIDS, &liquid_status, collisionHeight)`; the status
  result returns `GridMapLiquidStatus` bits `LIQUID_MAP_ABOVE_WATER 0x1 / WATER_WALK 0x2 / IN_WATER
  0x4 / UNDER_WATER 0x8` (`src/game/Maps/GridMapDefines.h:59-62`) and `liquid_status.type_flags`
  uses `MAP_LIQUID_TYPE_MAGMA 0x01 / OCEAN 0x02 / SLIME 0x04 / WATER 0x08 / DEEP_WATER 0x10`
  (`GridMapDefines.h:67-74`). The function sets every ENVIRONMENT_FLAG_* (IN_WATER/IN_MAGMA/IN_SLIME/
  HIGH_SEA/UNDERWATER/HIGH_LIQUID/LIQUID) and casts/removes the per-liquid SpellId aura.
- Rust: MISSING driver. The data layer (`crates/terrain/src/lib.rs:405-412` `liquid_at`) returns only
  `(level, kind)` with kind constants `LIQUID_WATER 0x01 / OCEAN 0x02 / MAGMA 0x04 / DARK 0x10`
  (terrain/src/lib.rs:49-55). There is NO slime kind, and the extractor folds the client MCNK magma
  bit 0x10 and slime bit 0x20 into one `LIQUID_MAGMA` via `flags & 0x30`
  (`bin/extractor/src/main.rs:445-447`), so slime is indistinguishable from magma in the produced
  .map files. There is also no `getLiquidStatus` equivalent computing the ABOVE/IN/UNDER-water status
  relative to player Z + collision height; `liquid_at` only yields the surface level, so the port
  cannot decide submersion vs standing-in vs above-surface, which is what every environment-flag
  branch needs.
- Difference: even if F1 were ported, the driver could not classify slime hazards separately (would
  treat slime as magma → lava damage instead of nature/slime), and could not compute the
  UNDER_WATER/IN_WATER/HIGH_SEA/HIGH_LIQUID distinctions that gate BREATH/FATIGUE/ENVIRONMENTAL
  activation. Because cmangos disables slime damage anyway, the slime mis-classification is mostly
  moot for damage, but the per-liquid SpellId aura (e.g. underwater visual/effect spells via
  `LiquidTypeEntry::SpellId`) and HIGH_SEA fatigue gating both genuinely depend on the missing
  status computation.
- Suggested fix: extend the terrain reader (and extractor) to compute a getLiquidStatus-style result
  (surface level + depth + the four status bits relative to a probe Z and collision height) and to
  preserve the slime kind as a distinct bit; then port UpdateTerainEnvironmentFlags + SetEnvironmentFlags
  to maintain the environment-flag bitset that F1's timers read. Do NOT apply.
- Resolution: applied later (2026-06-14) as suggested, both halves, re-verified against today's tree
  2026-08-02.
  SLIME IS NO LONGER FOLDED INTO MAGMA: the extractor now maps the MCNK bits one to one —
  `if flags & 0x10 != 0 { kind |= terrain::LIQUID_MAGMA; }` and
  `if flags & 0x20 != 0 { kind |= terrain::LIQUID_SLIME; }` (`tools/extractor/src/main.rs:479-485`;
  NOTE the extractor moved from `bin/extractor/` to `tools/extractor/` since this finding was
  written). `terrain::LIQUID_SLIME` is the new distinct bit `0x08`
  (`crates/terrain/src/lib.rs:56`). `.map` files must be re-extracted to carry slime; the format
  width is unchanged, so old files stay readable and simply report no slime.
  GETLIQUIDSTATUS EQUIVALENT: `HeightMap::liquid_status(x, y, z, collision_height)`
  (`crates/terrain/src/lib.rs:465-482`) returns `LiquidStatus { kind, surface, ground, state }`, and
  `classify_liquid` (`terrain/src/lib.rs:495-518`) ports the geometric branch of
  `GridMap::getLiquidStatus`: `None` when `surface < ground || z < ground - 2.0`, else
  `delta = surface - z` selecting `Under` (delta > collision_height), `In` (delta > 0),
  `WalkOn` (delta > -1.0) or `Above`. That is the ABOVE/WALK/IN/UNDER distinction every
  environment-flag branch keys off. The consumer is
  `PlayerEnvironment::apply_liquid_status` (`crates/world-core/src/environment.rs:407`), driven by
  `MapState::update_terrain_environment_flags` (`crates/world-core/src/world.rs:61928`) — the port of
  `UpdateTerainEnvironmentFlags`. STILL NOT MODELLED, deliberately and documented in the code at
  `terrain/src/lib.rs:463-464`: the DBC `LiquidType` override and the per-liquid `SpellId` aura, so
  the underwater visual/effect spells this finding mentions remain absent.

# Acknowledged divergences
None — there is no implemented surface in this slice to acknowledge as an intentional idiom
translation. Fall damage and fall-to-void are explicitly excluded from this slice (handled on the
movement path, audited in movement__MovementHandler.md F1/F2).

# Deferred (tracked)
None. UPSTREAM_SYNC.md's Combat and Movement rows are `partial` but neither their partial-port notes
nor M4i_AUDIT name breath / fatigue / lava / mirror-timer under any "Missing — owners" task. This
subsystem is therefore an untracked gap (F1/F2), not a tracked deferral.

# Ledger & tag discrepancies
- Untracked gap: the breath/fatigue/lava mirror-timer subsystem is not mentioned anywhere in
  UPSTREAM_SYNC.md. The sibling report combat__Unit_DealDamage.md F2 flags `EnvironmentalDamage` as
  unported, but the ledger itself has no owner/task for it. Recommend adding a "Missing — owners"
  line under Combat (or Movement) so this gap is tracked rather than silently absent.
- terrain liquid-kind incompleteness: `crates/terrain/src/lib.rs:52-53` documents `LIQUID_MAGMA 0x04`
  as "Magma and slime", and the extractor (`bin/extractor/src/main.rs:435-447`) confirms slime is
  folded into magma. This is a latent data limitation for any future port of this subsystem; worth a
  note in the M4.t fishing/liquid memory or terrain docs.
- No tag discrepancies to report (there are no provenance tags for this slice — it is unported).

# Out of scope
- Fall damage / fall-to-void (DAMAGE_FALL, FallSuicide) — excluded per dispatch; covered by
  movement__MovementHandler.md F1/F2.
- Eluna hook `OnPlayerKilledByEnvironment` (Player.cpp:1042-1046) — Do-NOT-port (Eluna).

# Coverage
- C++ symbols in slice: 18 (MirrorTimer class + 8 methods; EnvironmentalDamage; UpdateMirrorTimers;
  CheckMirrorTimerActivation; CheckMirrorTimerDeactivation; OnMirrorTimerExpirationPulse;
  GetMirrorTimerMaxDuration; GetMirrorTimerBuff; SetWaterBreathingIntervalMultiplier /
  GetWaterBreathingInterval; SetEnvironmentFlags; SendMirrorTimerStart/Stop/Pause; SendMirrorTimers;
  FreezeMirrorTimers; UpdateTerainEnvironmentFlags). Mapped via tags: 0. Missing: all 18.
- Opcodes: SMSG_START_MIRROR_TIMER 0x1D9 (layout 4+4+4+4+1+4: type/remaining/duration/scale/paused/
  spellId), SMSG_PAUSE_MIRROR_TIMER 0x1DA (4+1), SMSG_STOP_MIRROR_TIMER 0x1DB (4),
  SMSG_ENVIRONMENTALDAMAGELOG 0x1FC — none present in crates/wire or wow_world_messages call sites;
  no golden tests (subsystem unported, so a missing golden test is subsumed by F1, not a separate
  finding).
- Data dependency (explicit, per dispatch): liquid-volume data IS partially available —
  `terrain::HeightMap::liquid_at(x, y)` returns the liquid surface level and a LIQUID_* kind from the
  extracted MCLQ grids (M4.t). BUT (1) it returns surface level only, not the ABOVE/IN/UNDER-water
  *status* relative to the player's Z + collision height that cmangos's getLiquidStatus produces and
  that every environment-flag decision needs; and (2) the kind cannot distinguish slime from magma —
  the extractor merges MCNK flags 0x10|0x20 into one LIQUID_MAGMA bit, and the terrain crate has no
  slime constant. So the port knows roughly which liquid a position touches and how high it is, but
  not "is the player submerged / standing in / just above" nor "is this slime vs magma". The breath
  driver would need both gaps closed before it could be faithful.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` → 179 passed, 0 failed, 7 ignored.
  None exercise this subsystem (it does not exist).

## Fix history (2026-06-14)
HISTORICAL. Re-verified against today's tree 2026-08-02; F2's evidence now lives in its own
`- Resolution:` bullet above with current `file:line`, and F1 is closed by the `**F1 FIXED**` marker
below. One correction: `environment::MirrorTimer` is a private struct
(`crates/world-core/src/environment.rs:136`), not a public one — the public surface is
`PlayerEnvironment` (`environment.rs:302`), which owns the four-timer array.

The whole subsystem is now ported (`crates/world-core/src/environment.rs` + the driver in
`world.rs`, plus the terrain data layer). status MISSING → FIXED.

- **F2 data block REMOVED**: the extractor no longer folds the client MCNK slime bit (0x20) into
  magma — `bin/extractor/src/main.rs` now maps `0x10 → LIQUID_MAGMA`, `0x20 → LIQUID_SLIME` (the new
  `terrain::LIQUID_SLIME = 0x08`). `.map` files must be re-extracted to carry slime, but the format
  width is unchanged (backward compatible). `HeightMap::liquid_status` ports the geometric branch of
  `GridMap::getLiquidStatus` (surface + ground + ABOVE/WALK/IN/UNDER state vs a probe Z + collision
  height). The DBC `LiquidType` override and per-liquid `SpellId` are not modelled.
- **F1 FIXED**: `environment::MirrorTimer` is a faithful port of the `MirrorTimer` state machine
  (`ShortIntervalTimer` tracker + 2s pulse, draining/regenerating scales, instant-then-2s pulse on
  expiry). `PlayerEnvironment` holds the four-timer array + flag bitset + breath multiplier and ports
  `SetEnvironmentFlags` (timer-scale arms), `UpdateTerainEnvironmentFlags` (`apply_liquid_status`),
  `UpdateMirrorTimers`/`CheckMirrorTimer{Activation,Deactivation}`/`GetMirrorTimerMaxDuration`
  (`step`), and `SendMirrorTimers` (`drain_client_packets`). The driver
  (`World::{tick_mirror_timers,update_terrain_environment_flags,update_mirror_timers,environmental_damage}`)
  runs each 500ms world tick for every present player: drowning, deep-sea fatigue, and lava pulses
  flow through `EnvironmentalDamage` → the shared `apply_damage` self-damage/death path, with
  `SMSG_ENVIRONMENTALDAMAGELOG` (0x1FC) and `SMSG_START/STOP_MIRROR_TIMER` (0x1D9/0x1DB) sent.
- **Documented gaps** (carried as code comments): the per-liquid `LiquidType.dbc` `SpellId` aura, the
  `HIGH_LIQUID` aura-interrupt / `IN_LIQUID` threat-table side effects, the feign-death and
  Spirit-of-Redemption timer paths, `SetWaterBreathingIntervalMultiplier` (stays 1.0), the
  ghost-fatigue graveyard repop, the env-log set-broadcast (sent to self only), and the env-log
  absorb/resist fields (sent as 0; real absorb still applied in `apply_damage`). Slime damage is
  disabled upstream.
