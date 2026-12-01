---
unit: instancing — Map.cpp instance-map slice
area: instancing
slice: DungeonMap/BattleGroundMap lifecycle (Add/Remove/Reset/UnloadAll/CanEnter), CreateInstanceData timing, the GetAreaTriggerLockStatus enter-gate, relog-inside relocation, per-hour throttle
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (upstream CMaNGOS HEAD; OMaNGOS HEAD = e0811ab)
status: PARTIAL (F2/F3/F4 verified resolved 2026-08-03 against the oracle and the named tests; F7 filed open 2026-08-03 — Instance.IgnoreLevel/Instance.IgnoreRaid are declared config keys that nothing reads)
generated: 2026-06-18
---

# Summary
The Rust instance-map lifecycle (ADR 0008: one map-task per `(map_id, instance_id)`,
fresh-per-entry soft dungeons, DB-bound saved raids, empty-task unload after a grace) is a
faithful structural translation of the CMaNGOS `DungeonMap`/`BattleGroundMap` family. The
parity-bearing details that match: instance-id allocation, soft-dungeon party/solo binding and
its drop-on-unload, saved-raid bind/lookup/reset (occupied copies deferred), the per-hour
new-instance throttle (5 copies / 1 h window, idempotent per copy), `InstanceData`/`MapScript`
creation and state restore *before* any actor spawns, and the BG type-3 shared-instance port.
Three behavioral gaps remain against the C++ enter-gate (`Player::GetAreaTriggerLockStatus`)
and the login path (`Player::LoadFromDB`): the player-cap "instance is full" check, the
raid-group lock on raid maps, and the relog-inside-instance relocation to the entrance are all
absent. The empty-instance unload grace is also a hardcoded 1 minute against the C++ 30-minute
default. None of these are listed in the KNOWN "Missing — owners" note (which says "nothing
material for the ported raids"), so they are untracked gaps, and the relog-relocation one is a
ledger over-claim.

# Findings

## F1: player cap (`AREA_LOCKSTATUS_INSTANCE_IS_FULL`) never enforced [severity: major]
- C++: `src/game/Entities/Player.cpp:20213-20218` (`Player::GetAreaTriggerLockStatus`) —
  `if (((DungeonMap*)map)->GetPlayersCountExceptGMs() >= GetMaxPlayers()) return
  AREA_LOCKSTATUS_INSTANCE_IS_FULL;` (cap from `DungeonMap::GetMaxPlayers` →
  `InstanceTemplate::maxPlayers`, `Map.cpp:2190-2196`). 5-man dungeons cap at 5, 40-man raids
  at 40; GMs are excluded.
- Rust: `crates/world-core/src/world.rs:39718-39836` (`try_areatrigger_teleport`) — gate checks
  level/item/quest/condition and the per-hour throttle, but never the live player count vs the
  cap. The cap is loaded (`entities.rs:733` `max_players`, `entities.rs:766`) but
  `rg max_players` shows it is read nowhere; `Self::map_player_count` (`world.rs:1772`) is used
  only for spell scaling, never as an enter-gate.
- Difference: a 6th player can enter a 5-man (e.g. Deadmines, map 36) that already holds 5; a
  41st can enter a 40-man. C++ refuses with `INSTANCE_IS_FULL`. Concretely: 5 players inside an
  instance, a 6th clicks the entrance area-trigger → C++ aborts the transfer, Rust ports them in.
- Suggested fix: in the `to_instance` arm, before requesting `FRESH_INSTANCE`/teleport, compare
  the destination copy's living-player count (GMs excluded) against the instance-template
  `max_players` and emit `SMSG_TRANSFER_ABORTED { reason: MaxPlayers }`. Requires the registry
  to surface the resolved copy's occupancy to the gate (the entrance runs on the source map task).
- Status 2026-08-03: **PREMISE DEAD — the cap IS enforced.** `world.rs:12162-12189` tests
  `occupants >= usize::from(template.max_players)` with `gm_level == 0` filtered on BOTH the entrant and
  the occupants, which is upstream's rule. This finding should be downgraded to trivial or closed.
  The only residual is the REFUSAL SHAPE: the port relocates the player to `template.ghost_entrance`
  where upstream sends `SMSG_TRANSFER_ABORTED{MaxPlayers}` and leaves them in place. And that relocate
  is exactly the z = 0 path filed as `#F5`, which is one more reason to bundle the two.
- Resolution: FIXED — verified already correct on today's code, and now PINNED so it cannot silently
  regress. The cap is enforced at `world.rs:12254-12277` with `gm_level == 0` filtered on BOTH the
  entrant and the occupants, which is upstream's `GetPlayersCountExceptGMs() >= GetMaxPlayers()`.
  Extracted as `instance::instance_refuses_entrant` and pinned by
  `a_full_dungeon_copy_refuses_a_player_and_never_a_game_master`, mutation-checked three ways: dropping
  the GM exemption, dropping the no-cap guard, and `>=` -> `>` each fail it.
- The residual refusal SHAPE is argued architecturally blocked and should get an `M4I_AUDIT.md` entry
  rather than a "fix". The departure-side area trigger cannot see the destination copy's occupancy, so
  the port checks on the arrival side and relocates to `ghost_entrance`. `SMSG_TRANSFER_ABORTED` cannot
  precede `SMSG_NEW_WORLD` here: `teleport_player_far` (`world.rs:67178-67193`) sends
  `TRANSFER_PENDING` + `NEW_WORLD` before the registry ever resolves the copy, so sending the abort
  afterwards — with no transfer pending client-side — would be a cargo-cult packet rather than parity.

## F2: raid-group lock (`AREA_LOCKSTATUS_RAID_LOCKED`) not enforced [severity: major]
- C++: `src/game/Entities/Player.cpp:20164-20166` — `if (mapEntry->IsRaid() &&
  !CONFIG_BOOL_INSTANCE_IGNORE_RAID) if (!GetGroup() || !GetGroup()->IsRaidGroup()) return
  AREA_LOCKSTATUS_RAID_LOCKED;`. A solo player (or a player in a normal party) cannot enter a
  raid map.
- Rust: `crates/world-core/src/world.rs:39718-39836` (entrance gate) has no raid-group check;
  `resolve_raid_instance` (`world.rs:6572-6618`) binds whoever logs in to the raid map without
  regard to raid-group status.
- Difference: a solo player can walk into Molten Core / Onyxia / BWL and get bound to a fresh
  (or shared) saved copy. C++ refuses at the entrance with `RAID_LOCKED`. Concretely: ungrouped
  player at the MC entrance area-trigger → C++ aborts, Rust teleports and binds them.
- Suggested fix: gate the raid arm on raid-group membership (the group registry already knows
  `is_raid_group`; the entrance task would need to consult it via the world loop, the same
  channel the binding already uses).
- Resolution: the raid-group lock is enforced at the entrance. `raid_group_lock_refused` (`crates/world-core/src/world.rs:56980`) returns false for a GM (`self.sim.gm.mode`) or a player whose group `group_is_raid`, and otherwise sends `SMSG_AREA_TRIGGER_MESSAGE` carrying the trigger's `status_failed_text` (or "You must be in a raid group to enter this instance."); it is consulted from the instance arm of `try_areatrigger_teleport` at `world.rs:57130`, gated on `instance_type == INSTANCE_TYPE_RAID`. That is `Player::GetAreaTriggerLockStatus`'s `if (mapEntry->IsRaid() && !sWorld.getConfig(CONFIG_BOOL_INSTANCE_IGNORE_RAID)) if (!GetGroup() || !GetGroup()->IsRaidGroup()) return AREA_LOCKSTATUS_RAID_LOCKED;` (`classic/src/game/Entities/Player.cpp:20163-20166`) together with the GM short-circuit at `:20152`. `Instance.IgnoreRaid` defaults to false upstream (`classic/src/game/World/World.cpp:578`), so the default path matches exactly; that the port's `config.instance.ignore_raid` key is declared and never read is filed separately as F7 and is not part of this finding.

## F3: relog inside an instance does not relocate to the entrance [severity: minor]
- C++: `src/game/Entities/Player.cpp:14479-14490` (`LoadFromDB`) — when
  `!CONFIG_BOOL_DISABLE_INSTANCE_RELOCATE`, `if (GetInstanceId() && (!state || time_diff > 15 *
  MINUTE))` relocate the player to `sObjectMgr.GetMapEntranceTrigger(GetMapId())`. A player who
  logs out inside a dungeon and whose copy is gone (or who was offline >15 min) is moved to the
  ghost-entrance spot on the parent continent rather than dropped back inside a stale/fresh copy.
- Rust: `crates/world-core/src/world.rs:6963-7062` (Login) only performs the *transport* relog
  relocation (`6969-7013`); the instance arm resolves a copy (a fresh soft-dungeon copy when the
  prior binding's task has unloaded, `7052-7059`) but never relocates the player — they land at
  their saved position, still inside the dungeon. The `ghost_entrance` field is loaded
  (`entities.rs:738-740, 768-773`) but `rg ghost_entrance` shows it is consumed nowhere.
- Difference: a player who logs out in a soft dungeon and logs back in 5 minutes later (binding
  already unloaded after the 1-min grace, see F4) re-materialises inside a brand-new empty copy
  at their old in-dungeon coordinates, instead of being placed at the dungeon entrance on the
  continent. Mostly a convenience/exploit-prevention divergence; soft dungeons have no
  persistence so no progress is "leaked", but the placement differs.
- Suggested fix: on Login, when the saved map is instanceable and the resolved copy is fresh
  (soft) or the player was offline past the window, relocate to the template's `ghost_entrance`.
- Resolution: the relog relocation is implemented and owns the Login placement. `resolve_relog_relocation` (`crates/world-core/src/world/instance.rs:226`), called from the registry's Login arm at `crates/world-core/src/world.rs:12471-12488`, honours `Instance.DisableRelocate` first (`config.instance.disable_relocate`), skips non-instanceable / sentinel ids, resolves whether the binding survived (`entities::find_bound_raid_instance` when the template's `reset_delay > 0`, else `soft_bind_survives`), computes `relog_instance_action(bound, now_unix() - logout_time)` (`instance.rs:167`), and on a non-`Stay` action sets the position from `map_entrance_triggers[saved_map]`, requesting `FRESH_INSTANCE` for `FreshCopyAtEntrance`. Checked against `#F6`'s escalation: the competing `relocate_instance_relog` it named is gone — the session's pre-pass `place_after_instance_relog` (`bin/vanilla-world/src/server.rs:464`, called at `:543`) now goes through `World::relog_relocation` -> `WorldCommand::RelogRelocation` (`crates/world-core/src/world.rs:13399-13423`) into this same resolver, so the faithful path is reachable rather than pre-empted. `RELOCATE_AFTER_OFFLINE_SECS = 15 * 60` (`instance.rs:142`) is upstream's `time_diff > 15 * MINUTE`, and a missing entrance trigger logs and leaves the player put — exactly `Player::LoadFromDB` (`classic/src/game/Entities/Player.cpp:14479-14490`). `ghost_entrance` is also consumed on the instance-full bounce at `world.rs:12589`. Pinned by `a_quick_relog_on_an_intact_bind_stays_put`, `a_long_relog_resumes_at_the_entrance_of_the_copy_it_is_still_bound_to`, `a_relog_into_a_copy_that_has_unloaded_asks_for_a_fresh_one_at_the_entrance`, `a_quick_relog_inside_a_live_soft_copy_resumes_in_place_not_on_the_continent`, `a_long_relog_inside_a_live_soft_copy_moves_to_the_entrance_of_that_same_copy` (all green 2026-08-03).

## F4: empty-instance unload grace is 1 min vs C++ 30-min default [severity: minor]
- C++: `src/game/Maps/Map.cpp:1922, 2068-2069` (`DungeonMap` ctor / `DungeonMap::Remove`) sets
  `m_unloadTimer = max(CONFIG_UINT32_INSTANCE_UNLOAD_DELAY, MIN_UNLOAD_DELAY)`;
  `World.cpp:586` defaults `Instance.UnloadDelay` to `30 * MINUTE`. An emptied (non-reset) copy
  lingers 30 minutes before unload.
- Rust: `crates/world-core/src/world.rs:163` `const INSTANCE_EMPTY_GRACE: Duration =
  Duration::from_mins(1)`, used by `schedule_instance_unload` (`6553-6566`) on the last
  player's leave/disconnect (`7121`, `7253`). Hardcoded; not wired to the `Instance.UnloadDelay`
  config key.
- Difference: a soft-dungeon party that all step outside (repair, fight an entrance pull) for
  2 minutes and re-enter find — in C++ — the *same* copy (mobs/bosses as they left them,
  because the 30-min timer hasn't fired); in Rust the copy unloaded after 1 minute, its binding
  was dropped (`world.rs:7505-7510`), and re-entry yields a fresh copy with everything
  respawned. Minor because soft dungeons carry no persistence anyway and raids are DB-bound, but
  the observable re-entry behavior and the config knob both differ.
- Suggested fix: source the grace from `ServerConfig` (`Instance.UnloadDelay`, default 30 min)
  rather than a 1-min const, or document the shortened grace as an intentional ADR-0008 choice.
- Resolution: the hardcoded 1-minute constant is gone (`rg INSTANCE_EMPTY_GRACE crates/` returns nothing) and the config key is wired. `Instance::unload_delay` (`crates/world-core/src/config.rs:742`) defaults to `1_800_000` ms at `:754`, which is `30 * MINUTE * IN_MILLISECONDS` from `setConfig(CONFIG_UINT32_INSTANCE_UNLOAD_DELAY, "Instance.UnloadDelay", ...)` (`classic/src/game/World/World.cpp:585`) to the millisecond, and it is consumed at `crates/world-core/src/world/instance.rs:398` as `Duration::from_millis(u64::from(config.instance.unload_delay).max(1))` — the `.max(1)` standing in for `MIN_UNLOAD_DELAY` (`classic/src/game/Maps/Map.h:109`, value `1`) in `DungeonMap::Remove`'s `std::max(sWorld.getConfig(CONFIG_UINT32_INSTANCE_UNLOAD_DELAY), (uint32)MIN_UNLOAD_DELAY)` (`Map.cpp:2069`). The 30-minute grace is also why `relog_instance_action` keys the relocation off the offline duration rather than copy liveness (documented at `instance.rs:159-166`).

## F5: `ghost_entrance` carries no Z and is never ground-snapped, so relocated players land under the terrain [severity: major]
Filed 2026-08-03 during a planning pass over the P1 residue. **This is worse than any finding it was
found beside, and unlike them it is not latent — it fires on every relog inside an instance.**
- C++: upstream never has this problem because it never invents the Z. `QueryHandler.cpp:276` takes it
  from `entranceMap->GetHeightStatic(x, y, MAX_HEIGHT)`, and `GetGoBackTrigger`
  (`CharacterHandler.cpp:838`) takes it from the areatrigger row's own `target_Z`.
- Rust: `crates/world-core/src/entities/instance_db.rs:61-68` builds `InstanceTemplate::ghost_entrance`
  with **`z: 0.0`** and a doc comment claiming "z is derived on arrival". **Nothing derives it.**
  `ground_z` (`world.rs:29342`) is never called on either consumer path.
- Two live consumers write that value straight onto a player:
  `bin/vanilla-world/src/server.rs:484` (`relocate_instance_relog` — EVERY relog inside an instance)
  and `crates/world-core/src/world.rs:12187` (the instance-full relocate).
- Difference: the player is placed at z = 0 — under the terrain — and has to fall or be re-snapped.
- Reachability: all 33 `instance_template` rows carry a `ghostentrancemap >= 0`, so every dungeon and
  raid is affected. The corpse-query half of this area is latent (0 characters currently on a
  non-continent map), but **this half is not**: it fires on relog and on the full-instance bounce.
- Suggested fix: ground-snap on arrival at both consumers, or resolve Z at load from the terrain the
  way `GetHeightStatic` does. Bundle with `handlers__QueryHandler#F4`, which touches the same value and
  the same three files.
- Bot hazard: bots relog and zone into instances constantly. Fixing Z will MOVE bots that are currently
  sitting at z = 0, so watch nav re-pathing on the first tick after relocation.
- Owner slice: `crates/world-core/src/entities/instance_db.rs` + `crates/world-core/src/world.rs` +
  `bin/vanilla-world/src/server.rs`.
- Resolution: FIXED — `resolve_ghost_entrance_heights` (`entities/instance_db.rs:94`) samples the
  entrance map's terrain at startup, parameterised on a `ground_z(map, x, y)` closure so `entities`
  stays free of terrain I/O AND the pass is unit-testable without extracted tiles. Called once from
  `world.rs:11786` with a per-map `HeightMap` cache; the table is now `Arc`-wrapped and plumbed exactly
  as `areatrigger_teleports`.
  `relocate_instance_relog` (`server.rs:460`) now reads the shared resolved table instead of re-loading
  the ENTIRE `instance_template` table from Postgres on every relog — so this fixes the live half and
  removes a per-relog query at the same time. The instance-full bounce is fixed by the same resolution.
- **8 of the 33 rows have a `(0, 0.0, 0.0)` ghost entrance** — maps 30, 169, 369, 449, 450, 489, 529,
  533 (the battlegrounds, Emerald Dream, Deeprun Tram, Naxxramas). Terrain answers `None` there, so they
  keep 0.0 and log a warning, which reproduces upstream's `VMAP_INVALID_HEIGHT` case bug-for-bug rather
  than papering over it.
  Evidence: a labelled green-on-arrival PIN — there is no prior behaviour to fail against, since nothing
  derived z at all — mutation-checked by deleting the assignment:
  `the entrance z is the sampled ground height, not 0`.
- Landing now was the cheapest possible moment: 0 characters are currently on a non-continent map, so
  the nav-re-pathing risk of moving units off z = 0 is not live.
- Resolution: the `(0, 0.0, 0.0)` fallback above is not an upstream code bug. Those 8 rows carry no
  ghost entrance in the data, and both upstream and the port leave z at the stored value when no
  terrain answers; no code changed and no UPSTREAM_BUGS entry.

## F6: two competing instance-relog policies, and it is unclear which wins [severity: minor]
Filed 2026-08-03 alongside `#F5`.
- Rust: `crates/world-core/src/world/instance.rs:169-176` defines
  `RelogInstance::{Stay, ResumeAtEntrance, FreshCopyAtEntrance}`, modelling `Player::LoadFromDB`'s
  15-minute rule. But `bin/vanilla-world/src/server.rs:461-485` relocates to the continent entrance
  **unconditionally**, regardless of offline time.
- Difference: one of the two is dead or the other is wrong; a player logging back in within 15 minutes
  should stay where they were. Not chased to a runtime verdict — that is the first job for whoever
  takes it.
- Reachability: every relog inside an instance, i.e. the same population as `#F5`.
- Owner slice: `crates/world-core/src/world/instance.rs` + `bin/vanilla-world/src/server.rs`.
- Status 2026-08-03: **VERDICT ESTABLISHED — `server.rs` wins, and it is the WRONG one.**
  `relocate_instance_relog` runs at `server.rs:535`, BEFORE `world.login()`, and sets
  `player.instance_id = None`. The faithful port — `relog_instance_action` + `map_entrance_triggers` at
  `world.rs:12096-12172` — is gated on `player.instance_id == Some(saved), saved != 0`, so it is
  **unreachable at runtime**. It is not dead code; it is dead REACHABILITY, killed by the session
  pre-empting it.
  `server.rs` is also unfaithful in substance: upstream `Player::LoadFromDB` (`Player.cpp:14479-14488`)
  relocates to `GetMapEntranceTrigger(GetMapId())`, which is INSIDE the same instance map, and only when
  `GetInstanceId() && (!state || time_diff > 15 * MINUTE)`. It never ejects to the continent and never
  clears the instance id.
- **Deliberately not fixed, because deleting the wrong one activates a COUPLED BUG this finding does not
  mention.** Removing `relocate_instance_relog` makes the instance-full bounce at
  `world.rs:12244-12253` reachable, and that is broken: `map_id` is captured at `world.rs:12173` BEFORE
  the bounce writes `player.position = template.ghost_entrance` and `instance_id = 0`, so the player is
  added to `maps[(instance_map, 0)]` while standing at continent coordinates. Second problem:
  `SMSG_LOGIN_VERIFY_WORLD` is sent from `before_add_packets` (`server.rs:562`) BEFORE `world.login()`,
  so any registry-side MAP change at login is invisible to the client. (Same-map relocation is fine —
  only x/y/z move and the create block carries them.)
- The complete fix, for whoever takes it: extract `world.rs:12096-12172` into a helper; add
  `WorldCommand::RelogRelocation { guid, map, instance_id, logout_time, reply }` (the registry loop is
  already async and already awaits `find_bound_raid_instance`); call it from `server.rs` BEFORE
  `before_add_packets`; delete `relocate_instance_relog`; and make `map_id`/`zone_id` at
  `world.rs:12173` recompute after the bounce. The registry block stays and is idempotent under
  re-evaluation (Stay->Stay; ResumeAtEntrance->same entrance; FreshCopyAtEntrance->skipped by the
  `saved != FRESH_INSTANCE` guard).
  **Safe to land now: all 21,812 live characters have `character.instance = 0`**, so nobody is
  mid-instance.
- Resolution: FIXED, both halves in one commit. `resolve_relog_relocation` + `RelogContext` extracted
  to `world/instance.rs`; new `WorldCommand::RelogRelocation`; called from `server.rs` BEFORE
  `before_add_packets` via `place_after_instance_relog`; `relocate_instance_relog` deleted — and with it
  a per-relog full `instance_template` table load and the now-callerless
  `WorldHandle::instance_templates`. Idempotency verified per arm: Stay -> Stay,
  ResumeAtEntrance -> same entrance, FreshCopyAtEntrance -> skipped by the `saved != FRESH_INSTANCE`
  guard.
- **The coupled bug is fixed in the same change**, as required: `map_id`/`zone_id` now recompute from
  `player.position` AFTER the instance-full bounce. Before, `map_id` was captured at `world.rs:12178`
  while the bounce at `:12277` moved the player to `template.ghost_entrance` (the parent continent) with
  `instance_id = 0` — so `maps.entry((map_id, instance_id))` added them to a phantom
  `(dungeon_map, 0)` at continent coordinates.
  RED via mutation against the exact policy `server.rs` was applying — four tests, led by
  `a quick relog on a live binding stays exactly where it logged out /
  left: map 0, x -230.989 / right: map 33, x -400.0`.
  Measured: every relog inside an instance. All 21,812 characters have `character.instance = 0`, so
  nobody was mid-instance — the cheapest possible moment to land it.

## F7: `Instance.IgnoreLevel` / `Instance.IgnoreRaid` are declared config keys that nothing reads [severity: minor]
Filed 2026-08-03 while auditing `#F2`'s and `#F4`'s evidence.
- C++: `Player::GetAreaTriggerLockStatus` waives the entrance level gate under
  `CONFIG_BOOL_INSTANCE_IGNORE_LEVEL` — `if (GetLevel() < at->requiredLevel &&
  !sWorld.getConfig(CONFIG_BOOL_INSTANCE_IGNORE_LEVEL))` (`classic/src/game/Entities/Player.cpp:20156-20161`)
  — and waives the raid-group gate under `CONFIG_BOOL_INSTANCE_IGNORE_RAID` — `if (mapEntry->IsRaid() &&
  !sWorld.getConfig(CONFIG_BOOL_INSTANCE_IGNORE_RAID))` (`:20164-20166`). Both are registered config keys
  (`classic/src/game/World/World.cpp:577-578`, defaulting to `false`).
- Rust: `crates/world-core/src/config.rs:734` `pub ignore_level: bool` and `:736` `pub ignore_raid: bool`
  are declared on `struct Instance` and defaulted to `false` at `:750`/`:751`, and that is the only place
  either name appears for the instance struct — `rg ignore_raid crates/ bin/` returns nothing but
  `config.rs` and the unrelated `quests.ignore_raid`, which IS read (`world.rs:55368`, `:57610`).
  `try_areatrigger_teleport`'s level gate (`crates/world-core/src/world.rs:57091`) and
  `raid_group_lock_refused` (`:56980`) consult neither key.
- Difference: none at the shipped defaults — both are `false` in the port and upstream, which is why
  `#F2`'s and `#F4`'s fixes are correct as written. An operator who sets `[instance] ignore_level = true`
  or `ignore_raid = true` in the port's config gets the documented waiver upstream and silently nothing
  here; the doc comment on `raid_group_lock_refused` even asserts the key "would waive this".
  A dead-but-documented knob is worse than an absent one.
- Reachability: config-driven, so zero today (defaults off); the whole entrance surface once flipped.
- Suggested fix: thread `config.instance.ignore_level` into the `player.level < at.required_level` arm
  and `config.instance.ignore_raid` into `raid_group_lock_refused`, or delete both fields if the keys are
  deliberately not supported.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/config.rs`.
- Resolution: fixed. `config.instance.ignore_level` now feeds the level gate (`world.rs:57661`) and
  `config.instance.ignore_raid` feeds `raid_group_lock_refused` (`:57550`). Both default `false`, so
  nothing moves at the shipped config — the keys were parsed and read by nothing.
- RED: *"`Instance.IgnoreLevel` waives the entrance level requirement"*.

# Ledger & tag discrepancies
- KNOWN claims "relog-inside relocation to home" as implemented; per F3 the code only does this
  for transports, never for instances (`ghost_entrance` is dead-loaded). The ledger over-claims.
- KNOWN "Missing — owners: nothing material for the ported raids" does not list F1 (player cap),
  F2 (raid-group lock), or F4 (grace/config). These are untracked in-scope gaps, not deferred
  items — for the `partial` status the implemented enter surface is being audited, and the
  cap/raid-lock are part of that surface (the per-hour throttle from the same C++ function *is*
  ported, so the omission of its siblings is a faithfulness gap, not an unported feature).
- Provenance tags spot-checked and correct: `world.rs:39795` cites
  `Player::CanEnterNewInstance` / `AREA_LOCKSTATUS_TOO_MANY_INSTANCE` (matches
  `Player.cpp:20591`/`20208`); `entities.rs:262` `NEW_INSTANCE_LIMIT_PER_HOUR = 5` matches
  `Player.h:80` `PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR 5`; the 1-hour window matches
  `AddNewInstanceId` (`Player.cpp:20603-20607`). `world.rs:12303` cites `InstanceData::Load`
  running at map creation ahead of grid load — confirmed against `Map.cpp:211` (`Initialize`
  calls `CreateInstanceData` before any `Add`).

# Acknowledged divergences / parity confirmed
- Soft-dungeon binding + drop-on-unload (`world.rs:6845, 7048-7059, 7505-7510`): a re-entry
  after unload re-forms the dungeon fresh — the observable C++ `DungeonMap::SetResetSchedule` /
  reset-on-empty outcome, achieved without `DungeonPersistentState` per ADR 0008. PARITY.
- Saved-raid bind/lookup/reset (`world.rs:6572-6618`, `reset_expired_instances` 9339-9364):
  shared group copy, solo self-bind, occupied copies deferred — matches
  `DungeonMap::Add` group/solo binding (`Map.cpp:1967-2033`) and `DungeonMap::Reset(HavePlayers)`
  (`Map.cpp:2080-2114`). PARITY.
- Per-hour throttle (`entities.rs:663-684`, gate `world.rs:39798-39818`): count + idempotent
  per-copy + `SMSG_TRANSFER_ABORTED{TooManyInstances}` matches `CanEnterNewInstance` /
  `AddNewInstanceId` and the `IsNonRaidDungeon` (type==1) gating. The documented narrow
  over-refusal (a capped player refused even re-entering a held copy, because the resolved id
  isn't known at the gate) is called out in the code comment and is the conservative direction.
  PARITY (with documented benign over-refusal).
- `InstanceData`/`MapScript` created and restored before actors spawn
  (`world.rs:12134, 12301-12320, 12324-12325`): matches `Map::Initialize` →
  `CreateInstanceData` ahead of grid/actor load. PARITY.
- BG (type 3) shared-instance port (`EnterBattleground` `world.rs:2818-2825`): the C++ BG player
  cap lives in `BattleGroundMgr`, not `BattleGroundMap` (`Map.cpp:2271` "checked in bgmgr"); the
  Rust BG queue owns the cap, and `BattleGroundMap::CanEnter`'s `GetBattleGroundId() ==
  GetInstanceId()` invariant is the shared stamped instance id. PARITY for this slice.

# Out of scope
- Eluna `GetInstanceData` branch (`Map.cpp:1797-1828`) — Do-NOT-port (MAPPING.md).
- Playerbot raid-requirement bypass (`Player.cpp:2168-2172`) — Do-NOT-port.
- Continent grid relocation / `UnloadGrid` (`Map.cpp:1392-1457`) — separate
  `maps__Map_relocation` unit, excluded by the SLICE.

# Untestable
- SMSG_TRANSFER_ABORTED layout is delegated to `wow_world_messages` (gtker), per MAPPING.md; the
  crate owns the wire bytes, so no hand-written artifact and no golden test is required for this
  slice. The `TooManyInstances`/`MaxPlayers` reason *values* were not byte-verified here (crate
  internals are out of audit scope).
- The full enter-gate cannot be exercised by the client harness without a second client to fill
  a cap (F1) and a multi-character party to drive the raid-group lock (F2); verdicts here are by
  source comparison only.

# Coverage
- C++ symbols in slice: DungeonMap{ctor,Add,Remove,Reset,Update,PermBindAllPlayers,UnloadAll,
  SendResetWarnings,SetResetSchedule,GetMaxPlayers,GetPersistanceState}, BattleGroundMap{ctor,
  Update,CanEnter,Add,Remove,SetUnload,UnloadAll}, Map::{CanEnter,CreateInstanceData,Initialize
  (instance arm),TeleportAllPlayersTo,CanUnload}, Player::{GetAreaTriggerLockStatus,
  CanEnterNewInstance,AddNewInstanceId, LoadFromDB instance-relocate arm} = ~24 symbols.
  Mapped via tags/structure: ~21. Gaps (behavioral, not symbol-missing): player-cap check (F1),
  raid-group lock (F2), relog relocation (F3).
- Constants byte-checked against upstream: PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR=5 (Player.h:80 ✓),
  Instance.UnloadDelay default = 30*MINUTE (World.cpp:586 — Rust uses 1 min, F4),
  NORMAL_INSTANCE_RESET_TIME=30*MINUTE (MapPersistentStateMgr.h:41 — soft-dungeon reset is
  binding-drop, no timer, acceptable per ADR 0008), instance_type values 1/2/3 (dungeon/raid/BG)
  used correctly in resolve_instance_id and the gate.
- Delegated (wow_srp/gtker): SMSG_TRANSFER_ABORTED / SMSG_AREA_TRIGGER_MESSAGE via
  wow_world_messages — delegation verified at call sites; no golden test required (crate-owned).
- Tests run: none (read-only audit; no TEST_CMD provided). Existing unit tests
  `resolve_instance_id_*` (world.rs:51443) and the throttle tests (entities.rs:6161-6208) were
  read and corroborate the throttle/resolution parity.
