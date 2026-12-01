---
area: outdoor pvp
slice: OutdoorPvP.cpp / OutdoorPvPEP / OutdoorPvPSI
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

```
area: outdoor_pvp
slice: OutdoorPvP base + OutdoorPvPSI + OutdoorPvPEP + OutdoorPvPMgr + GameObject::TickCapturePoint
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F3/F4 verified resolved 2026-08-03 — all eight EP capture broadcast-text ids checked by number against OutdoorPvPEP.h and present in vanilla.broadcast_text)
checked: 2026-06-16
```

# Summary
The constant tables, slider math, EP tower state machine, Echoes-of-Lordaeron progression, SI delivery/capture loop, banner visuals, world-state ids, graveyard link, bonus-spawn tracking/dismissal, tower-quest kill credit, and the now-shipped honor-CP wiring (SI 199, EP 189) are all faithful and byte/value-accurate against upstream — every constant, opcode, event id, world state, artkit/anim, and the field index (`GAMEOBJECT_ARTKIT = 0x17 = 23`) was opened and matched. All 10 unit tests pass. Three real divergences remain, all in the capture-point runtime wiring rather than the pure state core: (F1, major) the capture-point player filter omits the entire `CanUseCapturePoint()` predicate (PvP-flag / stealth / invisibility / flying / taxi / GM exclusions), so ineligible players move the slider; (F2, major) the DB event-script is run unconditionally for every fired EP event, ignoring upstream's `eventHandled` gate — most concretely the Eastwall soldiers summon even when the capturing team does not also hold Northpass; (F3, minor) the EP per-tower capture defense message is never broadcast; (F4, minor) SI delivery does not exclude GMs.

# Findings

## F1: Capture-point player filter ignores `CanUseCapturePoint()` [severity: major]
- C++: `GameObject.cpp:2259-2262` builds the capturing-player list with `AnyPlayerInCapturePointRange` (`GridNotifiers.h:1422-1426`), whose predicate is `u->CanUseCapturePoint() && IsWithinDistInMap(u, range)`. `Player::CanUseCapturePoint()` (`Player.cpp:6892-6901`) requires: alive AND not-stealthed AND not-invisible AND (PvP-flagged OR PvP realm) AND not-flying AND not-on-taxi AND not-GM.
- Rust: `crates/world-core/src/world.rs:30581-30594` (`tick_one_capture_point`) — the in-range filter only checks `player.health > 0 && distance_3d <= info.radius`.
- Difference: any player in radius moves the slider regardless of stealth, invisibility, PvP flag, flying, taxi, or GM status. Concrete: a non-PvP-flagged PvE player (or a `.gm on` GM, or a stealthed rogue) standing inside an EP tower radius increments `rangePlayers` and shifts the slider; upstream counts none of them. On a PvE realm this is the difference between "no capture" and "capture." The infra to fix it exists (`taxi_flights`, `stealth_strength`, the pvp-flag state at `world.rs:17571`).
- Suggested fix: in the `tick_one_capture_point` filter, additionally require the player be PvP-flagged (or PvP realm), not stealthed/invisible, not flying, not on a taxi flight, and not a GM — mirroring `CanUseCapturePoint()`.
- Resolution: the PvP-flag / GM / taxi / stealth predicates had already landed (`continent.rs:69-92`);
  what remained was `IsAlive()`. The entity-side half of the predicate is now the free fn
  `can_use_capture_point` (`crates/world-core/src/world/continent.rs:430-439`), keyed off
  `Player::is_dead()` instead of `player.health > 0`, and the filter at `continent.rs:74-80` calls
  it. `Unit::IsAlive()` is death-state based (`Unit.h:1834`, `m_deathState == ALIVE`), and a
  released spirit is `DEAD` (`Unit.h:324`) — but in this port a ghost keeps **health 1** plus
  `PLAYER_FLAGS_GHOST` (`world/resurrect_ops.rs:151-152`), so `health > 0` counted a corpse-running
  ghost as eligible and let it move the slider. Feign death is *not* affected either way: upstream
  models it with dyn-flags, never `m_deathState`, and the port models it with neither health 0 nor
  the ghost flag, so both sides count a feigning hunter as alive. A not-yet-released corpse is
  `health == 0` here and `CORPSE` upstream — both already ineligible. Four unit tests pin the
  predicate (`continent.rs:679-728`).
  - RED (before, `can_use_capture_point` still reading `player.health > 0`):
    ```
    FAIL [   0.002s] (2/4) world-core world::continent::tests::a_released_ghost_may_not_use_a_capture_point
      thread ... panicked at crates/world-core/src/world/continent.rs:725:9:
      a released ghost is death-state DEAD upstream and must not move the slider
    Summary [   0.004s] 4 tests run: 3 passed, 1 failed, 1202 skipped
    ```
  - GREEN (after, reading `!player.is_dead()`):
    ```
    PASS ( 1/4) world-core world::continent::tests::a_live_pvp_flagged_player_may_use_a_capture_point
    PASS ( 2/4) world-core world::continent::tests::an_unflagged_player_may_not_use_a_capture_point
    PASS ( 3/4) world-core world::continent::tests::a_released_ghost_may_not_use_a_capture_point
    PASS ( 4/4) world-core world::continent::tests::a_corpse_may_not_use_a_capture_point
    Summary [   0.004s] 4 tests run: 4 passed, 1202 skipped
    ```
  - Still open under this heading, unchanged and NOT closed by the above: `!HasInvisibilityAura()`
    (invisibility auras are unmodelled), `!HasMovementFlag(MOVEFLAG_FLYING)`, and the
    `|| sWorld.IsPvPRealm()` alternative to `IsPvP()` (the port models only the default PvE realm).
  - Reachability, measured not estimated: `gameobject_template` holds 16 `type = 29` rows but only
    five have live `gameobject` spawns — the four Eastern Plaguelands towers (181899 ×2, 182096,
    182097, 182098); the ten TBC entries have zero spawns.
- Status 2026-08-03: **NEARLY DEAD, and this finding's own residual note is now STALE.**
  `can_use_capture_point` exists at `crates/world-core/src/world/continent.rs:437-439`
  (`!is_dead() && unit_flags & UNIT_FLAG_PVP`), with the GM/taxi/stealth half applied at the call site
  (`continent.rs:85-92`).
  Genuinely remaining against `Player.cpp:6892-6901`: `!HasInvisibilityAura()`,
  `!HasMovementFlag(MOVEFLAG_FLYING)`, and the `|| sWorld.IsPvPRealm()` arm.
  The note claiming "invisibility auras are unmodelled" is FALSE — `crates/world-core/src/auras.rs:27-32`
  and `:1421-1429` model `SPELL_AURA_MOD_INVISIBILITY`, `InvisibilityType` and per-unit invisibility
  levels; only an accessor is needed. `MOVEFLAG_FLYING` on a player is unreachable in 1.12 (no flying
  mounts), so port it for fidelity and expect zero behaviour change. PvP-realm is config — state that
  the port models PvE only.
  Reachability measured 2026-08-03: 16 `type = 29` templates but only **5 live spawns**, all Eastern
  Plaguelands towers (181899 x2, 182096-182098); the 11 TBC entries have zero spawns. 119 characters
  are in zone 139.
- Status 2026-08-03: **3 of 4 sub-arms FIXED, and a FIFTH divergence was found that this finding never
  mentioned — a live bug worse than the finding itself. See `#F2`.**
  Fixed: `!HasInvisibilityAura()` (aura type 18, `SpellAuraDefines.h:123`) — reachable in 1.12 through
  two ordinary potions, items 3823 and 9172, with 39 vanilla spell rows carrying the aura; and the
  `|| sWorld.IsPvPRealm()` arm, where **the "a config knob would have to be invented" premise is
  REFUTED**: `crates/world-core/src/config.rs:84` already carries `game_type` with an
  upstream-provenance default, and it was simply read by nothing in the workspace. `IsPvPRealm()` is
  `GameType` in {1, 8, 16} (`World.h:449-454`), all checked by number.
  `has_invisibility_aura` deliberately tests for a kind-18 modifier rather than
  `Invisibility::is_invisible()`: upstream's drunk "pink elekk" invisibility comes from
  `SetInvisibilityValue` and never an aura, so `HasAuraType` is false for a drunk and must stay false
  here.
  RED: `IsPvPRealm() is the alternative to IsPvP() in CanUseCapturePoint` and
  `CanUseCapturePoint requires !HasInvisibilityAura()`.
- **`!HasMovementFlag(MOVEFLAG_FLYING)` NOT implemented, and this is the residual.** `MOVEFLAG_FLYING`
  is `0x00000800` (`Object.h:767`), but the port keeps **no per-unit movement-flag word** at all —
  `world.rs:740` says so explicitly, and the only movement flags that survive the wire are rebuilt
  per-packet for CREATE blocks. Adding one means editing `crates/world-core/src/entities.rs`.
  Worth knowing before anyone does: it would be permanently-false dead state. There are no 1.12 flying
  mounts, and `.gm fly` (`Level3.cpp:5457` -> `Unit::SetCanFly`) sets `MOVEFLAG_CAN_FLY` = `0x00800000`
  — a DIFFERENT bit that `CanUseCapturePoint` does not read. Recorded in the `can_use_capture_point`
  doc comment rather than stubbed.
- Reachability re-measured 2026-08-03, correcting the earlier count: 16 `type = 29` templates with **5**
  live spawns (181899 x2, 182096, 182097, 182098, all Eastern Plaguelands) — and **12** entries have
  zero spawns, not 11. 119 characters in zone 139.
- Bot hazard: confirmed NONE. Bots enter `tick_one_capture_point` only as `Entity::Player` slider
  candidates and no bot code references capture points at all. The one downstream consumer,
  `MapState::is_in_pvp_capture_point`, freezes the PvP-flag drop timer — and upstream writes
  `pvpInfo.inPvPCapturePoint` from the same `CanUseCapturePoint`-filtered set, so narrowing membership
  moves it in the upstream direction too.
- Resolution (final, 2026-08-03): the LAST arm landed, and **the "this would add always-false dead
  state" premise is REFUTED — no audit entry is needed.**
  The port already keeps a per-player movement-flag word: `MapState::movement_info` (`world.rs:18469`)
  stores the whole `MovementInfo` per client-driven unit (`move_player` inserts it), which is exactly
  where upstream's `Player::CanFly()` (`Player.h:2068`) reads it. The `world.rs:740` comment claiming no
  per-unit movement-flag word is about CREATURES, not players. `has_flying_movement_flag` is three lines
  and zero new state.
  Nor is the arm dead: no core 1.12 path ever ADDS `MOVEFLAG_FLYING` (`0x0000_0800`, `Object.h:767`)
  server-side — the only attempt is commented out at `Object.cpp:2149` — so the bit reaches the server
  only from a client that puts it in a movement packet, which upstream's own anticheat classifies as a
  fly hack (`Anticheat/module/Movement/movement.cpp:136-137`). **The arm denies a fly-hacking client a
  tower.** `.gm fly` sets `MOVEFLAG_CAN_FLY` `0x0080_0000` — a different bit, pinned in the test as
  explicitly NOT barring the player.
  RED: `CanUseCapturePoint requires !HasMovementFlag(MOVEFLAG_FLYING)`.
  Test gotcha recorded: the capture tick runs on a 5 s cadence, so three sequential
  `counted_by_capture_point` calls on one map all read back the FIRST tick's user set — the test builds
  one fixture per case.

## F5: the capture-point stealth gate tested stealth STRENGTH, locking every Night Elf out [severity: major]
Filed 2026-08-03 while fixing `#F1`, and FIXED in the same change. Recorded separately because it is a
distinct, live, reachable bug that `#F1` never mentioned — the finding was about missing arms, and this
was an arm that was present and WRONG.
- C++: `Player::CanUseCapturePoint` gates on `HasStealthAura()` (`Unit.h`), which is
  `HasAuraType(SPELL_AURA_MOD_STEALTH)` — **aura 16 only**.
- Rust: the call site gated on `stealth_strength_via_auras(guid).is_none()`, i.e. stealth STRENGTH,
  which sums `MOD_STEALTH` (16) **and `MOD_STEALTH_LEVEL` (154)**. The correct predicate already existed
  one file away — `world/aura_state.rs:98 is_stealthed` -> `is_stealth_state_of`, already documented
  against `Aura::HandleModStealth`.
- Difference: **16 vanilla spells apply a bare aura 154 with no 16**, and they include
  **Shadowmeld Passive 21009, granted to EVERY Night Elf at character creation**
  (`playercreateinfo_spell`, race 4, all classes), plus Master of Deception (13958, 13970-13973) and
  Feral Instinct (16947-16951). The port applies them via `apply_passive` on learn. So on the live
  server every Night Elf, every MoD rogue and every feral druid was **silently locked out of all five
  Eastern Plaguelands towers** — permanently, with no way to tell why.
- Resolution: FIXED — the call site now uses `world.sim.aura.is_stealthed(guid)`.
  RED: `HasStealthAura() is SPELL_AURA_MOD_STEALTH (16), not stealth strength`, via the test
  `a_night_elfs_shadowmeld_passive_does_not_bar_them_from_a_capture_point`.
  The companion `a_stealthed_player_may_not_use_a_capture_point` is a labelled green-on-arrival PIN,
  mutation-checked: deleting the `is_stealthed` arm fails that test and only that test.
- Reachability: a standing fraction of the 119 characters in zone 139 — every Night Elf among them,
  unconditionally.

## F2: EP capture DB event-script runs unconditionally, ignoring the `eventHandled` gate [severity: major]
- C++: `StartEvents_Event` (`ScriptMgr.cpp:3437-3447`) runs the `dbscripts_on_event` rows for the event **only if** `opvp->HandleEvent()` returns `false`. `OutdoorPvPEP::ProcessCaptureEvent` (`OutdoorPvPEP.cpp:278-334`) returns `eventHandled`: `true` for all Northpass (shrine handled in-code) and all Crownguard (graveyard in-code) and all neutral events (despawn in-code); `false` for Plaguewood progress (DB summons flight master); and for Eastwall progress `false` **only when** `m_towerOwner[NORTHPASS] != team`, else `true`.
- Rust: `crates/world-core/src/world.rs:30624-30640` — after `ep_handle_event`, `start_dbscript(ScriptKind::Event, tick.event, …)` is called for every non-zero event with no `eventHandled`/Northpass gate.
- Difference: the Rust will run the Eastwall progress DB summon even when the capturing team does not also hold Northpass — upstream specifically suppresses it (`OutdoorPvPEP.cpp:294-298`), so the Lordaeron soldiers should not appear in that case. For Northpass/Crownguard/neutral events the extra `start_dbscript` is a no-op only as long as the world DB carries no `dbscripts_on_event` rows for those ids (upstream relies on exactly that); if a neutral-event row ever exists it would double-fire on top of the in-code despawn. Concrete: capture Eastwall (event 10691) while the same team holds neither / loses Northpass → Rust summons soldiers, upstream does not.
- Suggested fix: have `ep_handle_event` return whether the event was fully handled in-code (true for Northpass, Crownguard, all neutral, and Eastwall-when-Northpass-held) and only call `start_dbscript` when it was not, mirroring `eventHandled`.
- Resolution: the `eventHandled` gate is now ported in full. `Continent::ep_handle_event` (`crates/world-core/src/world/continent.rs`) returns `Option<(ZoneTeam, bool)>` where the `bool` mirrors `OutdoorPvPEP::ProcessCaptureEvent`'s `eventHandled`: `true` for every neutral loss, `true` for Northpass and Crownguard via the `_ => true` arm, `false` for `TOWER_ID_PLAGUEWOOD` unconditionally, and for `TOWER_ID_EASTWALL` exactly `tower_owner(TOWER_ID_NORTHPASS) == team` — upstream's `m_towerOwner[NORTHPASS] != team` suppression, inverted to the handled sense. The caller binds `let run_dbscript = match self.ep_handle_event(...) { Some((team, event_handled)) => !event_handled, None => true }` and only then calls `world.start_dbscript(ScriptKind::Event, tick.event, ...)`, so the owner-unchanged / non-tower `None` case still runs the script, matching upstream's `HandleEvent` returning `false`. The concrete repro in this finding — capturing Eastwall without holding Northpass — now suppresses the Lordaeron soldier summon as upstream does. Verified against `OutdoorPvPEP.cpp` `ProcessCaptureEvent` and `ScriptMgr.cpp` `StartEvents_Event` on 2026-08-03; no test pins the Eastwall/Northpass pairing.

## F3: EP per-tower capture defense message not broadcast [severity: minor]
- C++: `OutdoorPvPEP::HandleEvent` (`OutdoorPvPEP.cpp:204-205`) calls `sWorld.SendDefenseMessageBroadcastText(ZONE_ID_EASTERN_PLAGUELANDS, plaguelandsTowerEvents[i][j].defenseMessage)` on each owner-changing progress event (the four progress rows carry `BROADCAST_TEXT_OPVP_EP_CAPTURE_{NPT,CGT,EWT,PWT}_{A,H}` = 13629–13636; neutral rows are 0).
- Rust: no equivalent. `crates/world-core/src/world.rs` broadcasts SI captures (`silithus_announce_capture`, 30922) but has no EP tower-capture announcement (no reference to 13629–13636 or `SendDefenseMessageBroadcastText`).
- Difference: players in EP receive no server defense message when a tower is taken; upstream zone-broadcasts one per capture. Cosmetic but observable.
- Suggested fix: on an owner-changing EP progress capture, broadcast the matching tower/team broadcast-text via SMSG_DEFENSE_MESSAGE as `silithus_announce_capture` already does for SI.
- Resolution: the EP capture line is broadcast. `outdoor_pvp::ep_defense_message` (`crates/world-core/src/outdoor_pvp.rs:238-250`) maps tower + team to the eight broadcast-text ids and returns `None` for a neutral loss; the capture path calls it at `crates/world-core/src/world/continent.rs:182-186` and sends the resolved `ai_store` line via `world.send_defense_message(outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS, &line.text)`, which since `world__World_lifecycle#F2` reaches every online player. Every id checked BY NUMBER against `BROADCAST_TEXT_OPVP_EP_CAPTURE_*` (`classic/src/game/OutdoorPvP/OutdoorPvPEP.h:131-138`): NPT 13630 A / 13635 H, CGT 13632 A / 13633 H, EWT 13631 A / 13636 H, PWT 13629 A / 13634 H; the neutral rows of `plaguelandsTowerEvents` (`:173-199`) carry `0`, i.e. no message, matching `ZoneTeam::Neutral => None`, and the tower indices 0..3 match that array's NORTHPASS/CROWNGUARD/EASTWALL/PLAGUEWOOD order. All eight rows exist in `vanilla.broadcast_text` (measured 2026-08-03). Pinned by `ep_defense_message_picks_the_per_team_broadcast_text` (`crates/world-core/src/outdoor_pvp.rs:859`, green 2026-08-03).

## F4: Silithus delivery does not exclude GMs [severity: minor]
- C++: `OutdoorPvPSI::HandleAreaTrigger` (`OutdoorPvPSI.cpp:72-73`) returns early on `player->IsGameMaster() || player->IsDead()`.
- Rust: `crates/world-core/src/world.rs:31349-31358` (`area_trigger`) gates the SI delivery on `alive` (covers `IsDead`) and the faction match, but not GM mode; `silithus_deliver` (30239) checks only the carry aura + alive.
- Difference: a GM carrying silithyst who steps on the delivery trigger delivers it and advances the zone counter; upstream excludes GMs. Edge-only.
- Suggested fix: add a GM-mode guard to the SI delivery arm.
- Resolution: the GM guard is on the Silithus delivery arm — `crates/world-core/src/world/continent.rs:364-368`, `if !alive || !carrying || world.sim.gm.mode.contains(&player_guid) { return false; }`. That is `OutdoorPvPSI::HandleAreaTrigger`'s opening `if (player->IsGameMaster() || player->IsDead()) return false;` (`classic/src/game/OutdoorPvP/OutdoorPvPSI.cpp:69-72`), with the team check and `HasAura(SPELL_SILITHYST)` kept as the `alliance` / `carrying` conditions the arm already had.

# Acknowledged divergences
- Manager singleton → owned per-map dispatch: `OutdoorPvPMgr::GetScript(zoneId)` routing is translated to direct zone-id method dispatch on the map task. Idiom translation, behavior-preserving.
- Per-zone state owned by the map task rather than a global registry (each objective zone is single-continent). Matches the module doc and ADR 0001 locality rationale.
- SI "no weekly restart" → capture immediately resets both counters and reopens the contest. This is upstream's own documented deviation (`OutdoorPvPSI.cpp:88`), faithfully carried.
- `SetBannerVisual` sends custom-anim-then-artkit in C++; Rust sends artkit-then-anim. Independent visual fields, no ordering dependency — fine.
- Single shared 5s `last_capture_tick` gating all capture points vs upstream's per-GO Update cadence. All EP towers tick at the same ~5s rate, observably equivalent.

# Deferred (tracked)
None. The KNOWN note's only listed gap (honor-CP reward) is closed and confirmed present and correct: SI awards `HONOR_REWARD_SILITHYST = 199.0` via `add_honor_cp` (`world.rs:30278`), EP awards `HONOR_REWARD_PLAGUELANDS = 189.0` via `add_honor_cp` (`world.rs:30659`), both matching `OutdoorPvPSI.cpp:146` / `OutdoorPvPEP.cpp:181` (`AddHonorCP(199/189, HONORABLE)`).

# Ledger & tag discrepancies
- The ledger claims the EP/SI honor gap is the "ONLY remaining gap." Three additional in-scope gaps exist (F1–F3) that the note does not mention — these are untracked gaps for a `ported` subsystem and should be added to the ledger or fixed.
- `crates/world-core/src/outdoor_pvp.rs:209` comment says `GAMEOBJECT_ARTKIT` is "vanilla OBJECT_END 6 + 17". The value 23 (= 0x17) is correct, but the arithmetic phrasing is misleading (`GAMEOBJECT_ARTKIT` is index 0x17 directly, not OBJECT_END + 17). Cosmetic doc nit; value verified correct against `UpdateFields.cpp:332`.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: OutdoorPvP base (HandlePlayerEnter/Leave, BuffTeam, SetBannerVisual, GetBannerArtKit, RespawnGO, GetScript dispatch), OutdoorPvPSI (ctor, FillInitialWorldStates, HandlePlayerEnter/Leave, HandleAreaTrigger, HandleGameObjectUse, HandleDropFlag), OutdoorPvPEP (ctor, FillInitialWorldStates, SendRemoveWorldStates, HandlePlayerEnter/Leave, HandleCreatureCreate, HandleGameObjectCreate, HandleObjectiveComplete, HandleEvent, ProcessCaptureEvent, InitBanner, UnsummonFlightMaster, UnsummonSoldiers), OutdoorPvPMgr (GetScript), GameObject::TickCapturePoint, AnyPlayerInCapturePointRange, Player::CanUseCapturePoint. All mapped via the `outdoor_pvp` module + `world.rs` wiring. Missing/divergent: capture-point eligibility filter (F1), eventHandled gate (F2), EP defense message (F3), SI GM exclusion (F4).
- Constants verified by opening upstream: CAPTURE_SLIDER_{ALLIANCE=100,HORDE=0,MIDDLE=50} (GameObject.h:652-654); capturePoint data[] field mapping (GameObject.h:306-331); CAPTURE_ARTKIT {2,1,21} / CAPTURE_ANIM {1,0,2} (OutdoorPvP.h:32-41); GAMEOBJECT_ARTKIT=0x17 (UpdateFields.cpp:332); all SI ids (OutdoorPvPSI.h:29-55) incl. honor 199; all EP ids — Echoes spells, doodads, soldier npcs, flight-master factions 774/775, particles 17327/31309, graveyard 927, honor 189, banners, GO_TOWER_FLAG 182106 (OutdoorPvPEP.h:36-201); EP world states 2327/2328 + per-tower A/H/N (WorldStateDefines.h:38-71); SI world states 2313/2314/2317 (WorldStateDefines.h:156-158); the full plaguelandsTowerEvents event-id→(tower,team) table. All matched.
- Delegated (wow_srp/gtker): none in this slice. SMSG_UPDATE_WORLD_STATE (0x2C3, hand-serialized) and SMSG_DEFENSE_MESSAGE (0x33B) verified against Opcodes.cpp:735 and the upstream packet shape.
- Tests run: `cargo test -p world-core outdoor` → 10 passed, 0 failed.
