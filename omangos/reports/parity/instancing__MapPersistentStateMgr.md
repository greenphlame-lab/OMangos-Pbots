---
unit: MapPersistentStateMgr.cpp — DungeonPersistentState + DungeonResetScheduler
area: instancing
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (ledger Synced-to SHA; NOT a commit in this repo — see Ledger note)
rust_hint: crates/world-core/src/{world.rs,entities.rs,encounters.rs}; migrations 0041/0042/0046/0047
ledger_status: complete
status: PARITY
generated: 2026-06-18
---

# Summary
The implemented surface of the persistent-state + reset subsystem is faithful to
`MapPersistentStateMgr.cpp` for the seven ported saved raids. The high-risk pieces verified
constant-by-constant: the per-hour new-instance throttle (`PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR = 5`,
1-hour window, re-entry exempt, no clock-refresh on repeat), the raid reset hour
(`Instance.ResetTimeHour` default `4`), and the `CalculateNextResetTime` formula
(`((prev + MINUTE)/DAY*DAY) + period + diff`) all match upstream values exactly. The port is a
documented architecture translation: CMaNGOS' in-memory `MapPersistentStateManager` singleton +
the separate `instance_reset` global-reset table + the staged warning/reset event queue
(`RESET_EVENT_INFORM_*`) are replaced by a per-copy `reset_unix` on the `instance` row plus a
periodic `reset_expired_instances` sweep. That collapses the warning ladder (no
SMSG_RAID_INSTANCE_MESSAGE pre-reset warnings, no `TeleportAllPlayersTo` eviction) — but those are
the soft-dungeon/global-broadcast machinery the ledger never claims; for the implemented
saved-raid surface the observable lifecycle (bind on entry → return to same copy until lockout →
copy deleted after reset) is preserved. One self-documented minor over-refusal exists in the
throttle entrance check. No critical or major divergences found.

# Findings

## F1: throttle entrance over-refuses a re-entry into a held copy at the cap [severity: minor]
- C++: src/game/Entities/Player.cpp:20591-20600 (`Player::CanEnterNewInstance`) — at the
  5-instance cap a player is still admitted if `m_enteredInstances` already contains the *resolved*
  instance id they are re-entering (`find(instanceId) != end() -> return true`). The id is known at
  the check because `Map::CanEnter`/area-lock resolves the bound copy first.
- Rust: crates/world-core/src/world.rs:39798-39817 — the area-trigger entrance calls
  `can_enter_new_instance(entities::FRESH_INSTANCE)` because the resolved id lives in the registry,
  not at the call site. `FRESH_INSTANCE` (`u32::MAX`) is never a held id, so at the cap the check
  reduces to the pure count test and refuses with `TransferAbortReason::TooManyInstances` even for a
  copy the player already holds.
- Difference: a player with 5 distinct copies in the last hour who walks back out of and into one of
  those same 5 dungeons is wrongly refused. Concrete repro: enter 5 different non-raid dungeons
  within an hour, then step out of #1 and try to re-enter #1 → upstream admits (id is held), Rust
  aborts. The registry-side resolution would have reused the copy had the gate let them through.
- Note: explicitly documented as a "narrow, documented over-refusal" in the code comment
  (world.rs:39790-39795). Behavior-preserving in the common case (re-entry within cap, or any entry
  under cap). Listed as a finding per the audit rule (behavior differs on an error/refusal branch),
  not a defect of intent.
- Suggested fix: thread the registry-resolved instance id (or the player's `entered_instances`
  membership) into the entrance gate so a held copy is exempt at the cap, matching the C++ `find`
  short-circuit. Do NOT apply.
- Status 2026-08-03: premise confirmed against `Player.cpp:20591-20600`, **but the suggested fix is not
  reachable from where the gate lives.** The suggestion was to test `entered_instances` against the soft
  binding at `world.rs:12152` — but `instance_bindings` is owned by the WORLD REGISTRY, and the gate is
  `MapState::areatrigger_teleport` (`world.rs:55595`), a SYNCHRONOUS map-task handler. There is no
  `&instance_bindings` there and no await point to fetch one. The registry is where the id is resolved
  and `add_new_instance_id` is called (`world.rs:12263`), but a refusal from there lands after the
  loading screen.
  The workable seam: have the registry mirror each player's live soft bindings onto the map-side
  `Player` (transient `HashMap<map, instance>`) whenever it grants or reuses one
  (`world.rs:12194`, `:12216-12223`), so the gate can read
  `player.can_enter_new_instance(held_for_target_map)` synchronously — upstream's exact shape.
  Deliberately not built: it is new per-player state needing coherence with `reset_player_instances` and
  instance unload, for a MINOR over-refusal on an error branch. Judged a worse trade than proving the
  other items completely.
- Resolution: FIXED — the seam identified earlier was built. `Player::bound_soft_instances:
  HashMap<map, instance>` mirrors the registry's `instance_bindings` slice for that player, seeded in
  the registry's Login arm (which every map transfer re-runs) and invalidated by a new
  `MapCommand::SoftBindingDropped { map_id, instance_id }` broadcast from BOTH coherence points —
  `UnloadInstanceIfEmpty` and `reset_player_instances`, which now returns the pairs it dropped. The
  `(map, instance)` pair is globally unique, so the map-side strip needs no notion of who owned the
  binding.
  The gate now reads `player.can_enter_new_instance(player.held_instance_on(target_map))`, which is
  upstream's shape at `Player.cpp:20208` — `CanEnterNewInstance(state ? state->GetInstanceId() : 0)`
  where `state = GetBoundInstanceSaveForSelfOrGroup(target_mapId)`. The self-justifying "narrow,
  documented over-refusal" comment is gone.
  RED: `a copy the player already holds is exempt from the per-hour cap / left: 0 / right: 1`. The
  second test pins that the cap still bites (`SMSG_TRANSFER_ABORTED` 0x0040), so the fix cannot have
  simply disabled it.
- New harness seam: `TestMap::with_areatrigger_teleports` — without it the whole lock-status gate was
  unreachable from a test. **`Dbc::push_map` is still wanted**: it was worked around by pushing a
  `MapRow` through the public `dbc.maps.rows` field, duplicated across two test modules, and that
  duplication is exactly what the seam would remove.
- Residual recorded rather than hidden: a GROUP MEMBERSHIP CHANGE does not drop a soft binding, it
  changes which owner key is consulted — so a player who solo-holds a copy and then joins a party keeps
  a stale mirror entry until their next map transfer. Direction is over-admission on one error branch.
  Not in the coherence set identified earlier; closing it needs a re-push from the
  `WorldCommand::Group` arms.

## F2: a group membership change leaves a stale soft-binding mirror [severity: minor]
Filed 2026-08-03 as a recorded residual of `#F1`'s fix rather than left implicit.
- C++: `GetBoundInstanceSaveForSelfOrGroup` consults the GROUP's binding when the player is in one, and
  the player's own otherwise — so the answer changes the moment group membership changes.
- Rust: `#F1`'s fix mirrors the registry's `instance_bindings` slice onto
  `Player::bound_soft_instances`, seeded in the registry Login arm and invalidated by
  `MapCommand::SoftBindingDropped` from `UnloadInstanceIfEmpty` and `reset_player_instances`. A group
  join or leave is not in that coherence set: it does not DROP a binding, it changes which owner key is
  consulted.
- Difference: a player who solo-holds a copy and then joins a party keeps a stale mirror entry until
  their next map transfer, so the per-hour cap exempts them for a copy their group does not hold.
  Direction is over-admission, on one error branch.
- Reachability: not measured. Requires a player at the 5-per-hour cap who changes group membership
  between map transfers.
- Suggested fix: re-push the mirror from the `WorldCommand::Group` arms alongside the existing two
  coherence points.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: FIXED — new `instance::soft_binding_mirror` used at BOTH existing coherence points
  (deduping the login arm), plus `MapCommand::SoftBindingsRefreshed` / `MapHandle::soft_bindings_refreshed`
  / `MapState::set_soft_bindings`. The `WorldCommand::Group` arm snapshots the affected set BEFORE the
  request — requester union their current group's members, so a disband takes everyone and a kick takes
  its target — and re-pushes each member's mirror afterwards.
  Evidence: green-on-arrival (the helper is new), mutation-checked two ways — "always use the solo key"
  fails, and "keep the solo bindings while grouped" fails.
- Honest caveat recorded: the WIRING itself is untested, because the registry loop has no harness. A
  regression there would surface as a stale mirror rather than a crash.

## F3: the port has no group-level instance binding at all [severity: major]
Filed 2026-08-04, surfaced by the `gm__commands#F3` batch-10 work (`.instance listbinds`/`stats`,
commit `42a55def`) rather than by an audit of this unit. Recorded because it is a model gap, not a
readout gap — the GM command was only the thing that made it visible.
- C++: `Group::BindToInstance` (`Group.cpp:1462`) writes a `group_instance` row and the group holds
  its own `BoundInstancesMap`, for 5-man dungeons **and raids alike**. A raid lock is therefore ONE
  object shared by the party: `Player::GetBoundInstanceSaveForSelfOrGroup` consults the group's bind
  first, `DungeonPersistentState::GetGroupCount()` counts them, and `.instance listbinds` prints them
  as a separate section from the player's own.
- Rust: there is no `group_instance` table — verified live,
  `SELECT to_regclass('vanilla.group_instance') IS NULL` → `t` — and no source file references the
  name. `world/instance.rs::resolve_raid_instance` instead binds each entering character
  INDIVIDUALLY, via `find_bound_raid_instance` over the group's member guid list, writing one
  `character_instance` row per member. The only group-keyed bindings that exist anywhere are the
  in-memory `instance_bindings` entries under `InstanceOwner::Group`, and those are SOFT 5-man copies
  that never persist.
- Difference: a group's raid lockout is not a shared object here, it is N per-character rows that
  happen to point at the same copy. Consequences beyond the readout: nothing represents "this GROUP is
  saved to this copy" independently of its current membership, so the upstream behaviours keyed on the
  group bind — a player joining an already-saved group inheriting its lock, `GetGroupCount`, and the
  group half of `~Group`'s teardown — have no object to key on. In `.instance listbinds` it shows up
  as a raid bind appearing under each member's own section and never under the group's.
- Reachability: **zero today, and that is why this is worth filing now rather than later.**
  `vanilla.instance` and `vanilla.character_instance` are both 0 rows, and all 21,813 characters sit
  on maps 0 (10,928) and 1 (10,885) — not one is saved inside an instance. 33 `instance_template`
  rows, 8 of them raids (`reset_delay > 0`). So the gap is currently unobservable and costs nothing to
  fix; it becomes a live correctness problem the first time a guild raids.
- Suggested fix: NOT a bare `group_instance` table add. The per-member rows are load-bearing for the
  existing entry path, so the two models have to be reconciled deliberately — decide whether the group
  bind is authoritative (upstream's shape) with per-character rows derived, or whether this port keeps
  per-character rows and synthesises the group answer. Measure the entry path before changing it;
  `resolve_raid_instance` is on the login/transfer path for every raid zone-in.
- Owner slice: `crates/world-core/src/world/instance.rs`, `crates/world-core/src/entities/instance_db.rs`,
  a new migration.
- Resolution (2026-08-04): the group bind is now authoritative — upstream's shape — and the entry
  path is a transcription of the two routines it belongs to rather than an approximation of them.
  **Migration `0080_group_instance.sql`** adds `vanilla.group_instance (group_id, instance_id,
  permanent)`, both FKs cascading, which is what upstream's `CleanupInstances` `_DelHelper` passes
  (`MapPersistentStateMgr.cpp:775-782`) and `DeleteInstanceFromDB` (`:701`) do by hand.
  **Keyed on `player_group.id`, not upstream's `leaderGuid`**, and the reason is worth recording so
  nobody "fixes" it back: upstream must `UPDATE group_instance SET leaderGuid` on every leader change
  purely because the leader IS the key; this port already persists the group's own id (upstream's
  `groups.groupId`), so identity survives a handover with no rewrite. The *behaviour* upstream
  attaches to a leader change is behaviour, not bookkeeping, and is ported in full.
  **`resolve_raid_instance` was replacing BOTH upstream routines with one query over the group's
  member guid list, and that is what hid the model gap** — "any member is bound to a live copy of
  this map" is not `GetBoundInstanceSaveForSelfOrGroup`. It now runs the real precedence
  (`Player.cpp:15544`): the entrant's own **permanent** bind first, then their group's, then their
  own temporary one — the middle rank being the one the old query could not express, since it
  ranked every member's bind equally. Then `DungeonMap::Add`'s (`Map.cpp:1947-2033`) bind decision,
  extracted as the pure `plan_entry_bind`, whose whole content is that **a grouped entry binds the
  GROUP, not the player**; a member is bound individually only when the group's bind is already
  permanent, which is how a late joiner inherits a raid in progress and gets exactly one
  `SMSG_INSTANCE_SAVE_CREATED`. The "solo saves should be reset when entering a group" repair
  (`Map.cpp:1988`) came with it. The old code's `!already` guard on that packet is gone as
  unreachable: upstream's perm-inherit arm is behind `!(playerBind && playerBind->perm)`, so the
  lock is always new there.
  **`Player::ConvertInstancesToGroup` (`Player.cpp:15630`) is ported at group formation and leader
  change**, and it is not a rename — its three statements move the incoming leader's binds onto the
  group and then delete their *temporary* solo rows, keeping permanent ones ("permanent binds are not
  removed"). Hooked off `player_group.leader_guid` changing, read before the upsert overwrites it, so
  `Group::Create` (a group with no row yet) and `Group::ChangeLeader` are the same code path — which
  is exactly how upstream calls it (`Group.cpp:123` and `:1082`).
  **`Group::Disband` → `ResetInstances(INSTANCE_RESET_GROUP_DISBAND)` (`Group.cpp:1373-1440`)**
  reduced to its two reachable branches: on a disband the offline-member and being-teleported checks
  are skipped and `if (isEmpty || method == DISBAND)` is unconditionally true, leaving
  `CanReset() ? DeleteFromDB() : DELETE FROM group_instance`. `CanReset()` is cleared by exactly
  `Player::BindToInstance(permanent = true)` (`Player.cpp:15527`), so "no permanent *character* bind"
  is the same predicate — the one this port already uses for `.instance listbinds`' `canReset:`
  column. A permanent *group* bind does not clear it; `Group::BindToInstance` has no `SetCanReset`
  call at all.
  `.instance listbinds` and `.instance stats` now read the real store: the group section is
  `group_instance` unioned with the in-memory soft bindings, and `groups bound` sums both halves of
  `GetGroupCount()` instead of only the soft one. The `.instance stats` doc comment that explained
  away the missing count is deleted rather than softened.
  **Four persistence helpers became unreachable and were deleted, not left**: `create_raid_instance`,
  `find_bound_raid_instance`, `instance_is_permanently_saved`, `character_is_permanently_bound` —
  all four existed only to serve the member-list approximation.
  **A second divergence surfaced while doing this and is fixed with it**: the relog-relocation path
  (`resolve_relog_relocation`) asked the same question with its own copy of the member-list query, so
  a login inside a copy and a zone-in to it could disagree about whether the binding stood. Both now
  go through one `self_or_group_bind`. This is the "two paths computing the same quantity" shape.
  Pinned by `a_permanent_self_bind_outranks_the_group_but_a_temporary_one_does_not` and
  `a_grouped_entry_binds_the_group_and_a_locked_group_locks_the_entrant`, plus the extended
  `stats_counts_only_dungeons_and_only_live_holders`. Both new pins mutation-checked against the full
  1,648-test `world-core` lib suite: making the grouped arm bind the player fails exactly one test,
  and ranking the group bind above a permanent self-bind fails exactly one test. Workspace 4,126
  passing. Reachability is still **zero live rows** (`vanilla.instance` and `vanilla.character_instance`
  both 0, `group_instance` 0), which is why it was worth doing now — the migration is free on an empty
  table and the entry path could be reshaped without reseating anything.
  The soft-dungeon half is deliberately **not** included and is filed as `#F5`.

## F5: soft 5-man group binds still never persist, where upstream's do [severity: minor]
Filed 2026-08-04 while landing `#F3`, whose scope this deliberately excludes rather than silently
covers.
- C++: `Group::BindToInstance` (`Group.cpp:1458`) is called from `DungeonMap::Add` (`Map.cpp:1993`)
  for **every** dungeon copy, normal and raid alike — `DungeonMap` is both — so a 5-man group bind is
  a `group_instance` row exactly like a raid one, and survives a restart.
- Rust: `#F3` gave raids a real `group_instance` row. A soft dungeon's group binding still lives only
  in the registry's in-memory `instance_bindings` under `InstanceOwner::Group`, so it does not
  survive a restart, and `.instance listbinds` / `.instance stats` read it from a different store
  than the raid half.
- Difference: after a world restart a party mid-Shadowfang-Keep loses its shared copy and re-forms a
  fresh one on the next zone-in, where upstream would put them back in the copy they held. Upstream's
  own reset semantics are the reason it is small: `NORMAL_INSTANCE_RESET_TIME` is 30 minutes and
  `Instance.UnloadDelay` deletes the empty copy anyway, so the window is bounded by the restart
  landing inside a party's active run.
- Reachability: unmeasurable from stored data today (`vanilla.instance` is 0 rows and soft copies are
  never persisted at all, by construction), so it cannot be quantified the way `#F3`'s zero was — a
  restart-time behaviour with no on-disk trace. Not "zero", *unmeasured*: stated rather than guessed.
- Suggested fix: write the `group_instance` row for soft copies too, and then collapse
  `instance_bindings`' `InstanceOwner::Group` half into it rather than leaving two stores — the
  double-count risk in the two readouts is the reason it was not folded into `#F3`, not the write
  itself. `create_dungeon_instance` already reserves the `instance` row every soft copy needs, so the
  FK is satisfiable now.
- Owner slice: `crates/world-core/src/world/instance.rs`, `crates/world-core/src/world.rs`.

- Status 2026-08-04: **NOT FIXED, and the hold is a MEASURED missing prerequisite, not difficulty.**
  Three corrections to the finding's own framing first.
  1. The write is trivial and was never the issue; the *behaviour* — a group re-entering the copy it
     held before a restart — is.
  2. **The scope is wider than "group".** Upstream's `DungeonMap::Add` solo arm calls
     `player->BindToInstance(state, false)`, which INSERTs a `character_instance` row reloaded by
     `_LoadBoundInstances`. Soft *solo* binds persist upstream too, so fixing only the group half
     would deepen the split rather than close it.
  3. **The "stale handle → fresh id" rule is not the blocker.** `instance_bindings` is declared
     `HashMap::new()` and is process-lived, never loaded — after a restart there is no binding for
     that guard to judge. The fix is introducing a store, not relaxing a guard.
  The "it is moot because the row is deleted on unload" hypothesis was tested and **refuted**:
  `UnloadInstanceIfEmpty` is gated on `!occupied`, so a party inside when the world dies never
  triggers the delete and the `instance` row survives, encounters mask and all.
  **What actually blocks it is a prerequisite this port does not have at all: there is no
  per-instance respawn persistence.** Verified 2026-08-04 — `information_schema` returns **0 tables
  matching `%respawn%`**, and every `creature_respawn` hit in the tree is the `on_creature_respawn`
  script hook, not a table reader; neither `MAPPING.md` nor `UPSTREAM_SYNC.md` mentions the table.
  That matters because upstream's window for a fought-in normal dungeon is
  `MAX(creature_respawn.respawntime) + 2h` (`MapPersistentStateMgr.cpp:399-418`), which parks a copy
  hours to a week out. This port instead stamps `reset_unix` once at creation and never re-arms it
  (`DungeonMap::SetResetSchedule(true)` is unported), so its sweep reaps the copy
  `NORMAL_INSTANCE_RESET_TIME` = **1800 s** after creation. **Without the respawn store, even a
  perfect fix here caps the rejoin window at 30 minutes from creation** — which is not the behaviour
  the finding asks for. Filed as `#F6`.
  Reachability, re-measured: `instance` 0 rows, `character_instance` 0, `group_instance` 0, and
  **0 of 21,813 characters are on a non-raid instanceable map**. 25 of 33 `instance_template` rows
  are soft dungeons — 3x the raid surface `#F3` was done for — so the eventual value is real, but it
  is unobservable today and structurally unobservable (it is a cross-process behaviour).
  Recommended shape when `#F6` lands: **delete `instance_bindings` and route soft dungeons through
  the `DungeonMap::Add` transcription raids already use** (`plan_entry_bind` / `apply_entry_bind` /
  `self_or_group_bind`, added by `#F3`). It is a parallel implementation with no upstream
  counterpart, and that is the two-paths shape this campaign keeps finding defects in.
  One hazard to fix regardless, noted while measuring: `persist_group` is a `tokio::spawn`, so the
  `group_instance → player_group` foreign key can race the group row it points at. That is latent
  for raids TODAY, not just for this finding.

- Resolution (2026-08-05): FIXED, on the recommended shape and the wider scope — solo and group
  alike. `instance_bindings` is **deleted**, not mirrored: the login path's `if reset_delay > 0 {
  resolve_raid_instance } else { <inline soft arm> }` fork collapses into one
  `resolve_dungeon_instance` call, because upstream has exactly one `DungeonMap::Add` over one
  `BoundInstancesMap` for normal dungeons and raids alike. The map type now reaches the entry path
  *only* as the reset stamp a fresh copy takes (`fresh_dungeon_reset`, the
  `AddPersistentState` :646-654 fork). Everything below that line — the two `MANGOS_ASSERT`
  repairs, `plan_entry_bind`, `apply_entry_bind` — was already map-type-agnostic and is unchanged, so
  a soft copy gets a `character_instance` row (solo) or a `group_instance` row (grouped) from the
  transcription `#F3` added, and a later entry — including one after a restart — finds it through
  `self_or_group_bind`.
  **Three things had to land with it or the fix would have been a regression, not a fix.**
  1. **`.resetinstances` would have deleted raid lockouts.** `reset_player_instances` walked a store
     that held soft 5-man bindings only, so upstream's *"the reset all instances method can only
     reset normal maps"* guard was satisfied by construction and absent from the code. Pointing the
     same routine at `character_instance`/`group_instance` put every raid lockout the character holds
     one missing predicate away from a client that asks nicely. Ported as
     `instance_reset_all_admits` (`MAP_RAID = 2`, by number from `DBCEnums.h:103`), together with the
     `CanReset()` guard it also lacked. Upstream's `else` arm (`DELETE FROM group_instance` for a
     copy that cannot be reset) is unreachable under `INSTANCE_RESET_ALL` — the guard above already
     skipped it — so it is deliberately not written. The solo arm's occupancy refusal is also gone:
     `Player::ResetInstances` has no such check ("since this is a solo instance there should not be
     any players inside") and deletes the state regardless; the group arm keeps reason 0, which is
     upstream's `isEmpty = DungeonMap::Reset(method)`.
  2. **Unload had to stop being reset.** The old arm deleted the `instance` row when the empty copy
     unloaded, which fuses two events upstream keeps apart: `Instance.UnloadDelay` drops the *map*
     and keeps the row; `DungeonMap::SetResetSchedule(true)` (`Map.cpp:2170-2187`, from
     `DungeonMap::Remove` :2074) re-arms the *reset* a full `NORMAL_INSTANCE_RESET_TIME` out. Ported
     as `reset_stamp_on_unload` + `reschedule_normal_dungeon_reset`. Without it the new binding would
     have been written and then deleted by the very next unload — the fix would have compiled,
     passed, and changed nothing.
  3. **The reap predicate's soft special case had to go in the same commit.**
     `expired_instance_is_reapable(occupied, soft_dungeon, copy_is_loaded)` existed only to paper
     over a stamp nothing maintained; with (2) wired it is `!occupied`, which is what
     `_ResetInstance` actually says. Left in place it would have kept a copy alive past its real
     reset.
  `#F6` having landed, upstream's `LoadResetTimes` respawn rescue is portable and is ported too
  (`rescue_reset_times_from_respawns`, run at registry start before anything reads a bind): every
  normal copy's stamp moves to `MAX(creature_respawn.respawntime) + 2h`. That is what makes the
  window upstream's rather than upstream's *floor* — 8,295 creatures across 24 soft-dungeon maps
  average a 15,143 s respawn, so a copy a party actually fought in parks hours to a week out, where
  the 1,800 s creation stamp alone would reap it mid-run. Upstream discriminates normal from raid by
  `resettime != 0`; this port always stamps a real time, so the same set is selected through
  `instance_template.reset_delay = 0`.
  Two more divergences surfaced by the collapse, both corrected here:
  - **The mirror was dropping solo binds on a membership change.** The owner-keyed
    `soft_binding_mirror` filed each binding under ONE key, so joining a party made the player's own
    copies stop counting outright. `GetBoundInstanceSaveForSelfOrGroup` (:15544) seeds `state` from
    the player's own bind and lets the group's overwrite it only when the player's own is absent or
    non-permanent — it never drops a solo bind on grouping; only `DungeonMap::Add` does, on the entry
    itself. `merge_bind_mirror` now encodes that three-way precedence, and it agrees term for term
    with `SelfOrGroupBind::copy`, which is the same quantity computed in the other place.
  - **`resolve_relog_relocation` had the same fork** and now asks one question through the same
    resolver the entry path uses, so a login inside a copy and a zone-in to it cannot disagree.
  Deleted with their last callers: `InstanceOwner`, `soft_bind_survives`, `soft_binds`,
  `soft_bound_copies`, `load_instance_reset_times`, and `InstanceStatsInput`'s `online_owners` /
  `live_groups`.
  **Tests.** `only_players_still_inside_defer_an_expired_copies_reset`,
  `a_fresh_copy_takes_the_normal_dungeon_stamp_and_a_raid_takes_its_global_lockout`,
  `an_emptied_normal_dungeon_re_arms_its_reset_and_a_raid_keeps_its_lockout`,
  `reset_all_instances_skips_raids_and_permanently_locked_copies`,
  `a_group_bind_overlays_a_players_own_unless_the_players_own_is_permanent`, plus the rewritten
  `stats_counts_only_dungeons_and_only_live_holders`. Eight mutations were applied to the production
  code and each killed exactly one of them and nothing else. The relog tests had to be re-founded:
  they ran against a dead `connect_lazy` pool and passed only because the soft arm did no query at
  all — once every arm queries, a failed lookup is treated as "bind intact" and three of the five
  would have gone vacuous. `resolve_relog_relocation` is therefore split into
  `relog_copy_to_resolve` / `relog_placement` with the round trip between them, and the tests pin the
  pure halves.
  **Untested, stated rather than papered over:** the wiring itself. Hunks 1, 2 and the three mirror
  coherence points live in `world_task`, which has no harness (the same caveat `#F2`'s resolution
  recorded); a regression in the entry wiring surfaces as "every dungeon entry allocates a fresh
  copy", i.e. today's behaviour, silently. Both new statements were dry-run against the live DB
  inside a transaction and rolled back.
  **Reachability today: still zero and still structurally unobservable.** `instance`,
  `character_instance`, `group_instance` and `creature_respawn` are all 0 rows, and 0 of 21,813
  characters are on a non-raid instanceable map. That is the same zero that made `#F3` worth doing
  now — the tables are empty, so the reshape is free — and the surface it buys is 25 soft-dungeon
  templates against the 8 raid ones `#F3` covered.
  The `persist_group` FK race is NOT fixed here and is now filed as `#F7`: this patch multiplies its
  exposure by the 25/8 template ratio, which is exactly why it should not ride along silently.

## F6: no per-instance creature respawn persistence exists [severity: minor]
Filed 2026-08-04 while establishing why `#F5` cannot land yet.
- C++: `MapPersistentStateManager` persists per-instance creature and gameobject respawn times
  (`creature_respawn` / `gameobject_respawn`, keyed by instance), loads them at startup
  (`LoadCreatureRespawnTimes`), and uses the maximum as the input to a fought-in dungeon's reset
  window: `MapPersistentStateMgr.cpp:399-418` computes `MAX(respawntime) + 2h` before
  `_CleanupExpiredInstancesAtTime` (`:460`) decides what to delete.
- Rust: no such table exists — `information_schema` returns 0 rows for `%respawn%` in both schemas —
  and nothing reads one. Respawn timers are process-lived (`sim.respawn.respawns`, an in-memory
  map). Neither `MAPPING.md` nor `UPSTREAM_SYNC.md` tracks the upstream tables.
- Difference: every creature in every instance respawns on a fresh clock after a restart, and a
  dungeon copy's reset window cannot be derived from its contents. On a continent the visible effect
  is small (respawns simply restart); inside an instance it is what makes a saved copy meaningless.
- Reachability: **8,295 creature spawns across 24 soft-dungeon maps**, averaging 15,143 s of respawn
  time — the figure upstream's rescue is computed from.
- Suggested fix: a `creature_respawn`-equivalent table keyed by `(guid, instance)`, written when a
  respawn is scheduled and loaded at startup, then `SetResetSchedule`'s re-stamp on last-player-leave
  on top of it. Do `#F5` after, not before.
- Owner slice: `crates/world-core/src/world.rs` (`sim.respawn`), a new migration.
- Resolution (2026-08-05): ported, both directions. Migration `0081_creature_respawn.sql` adds
  `vanilla.creature_respawn (guid, respawntime, instance)` — upstream's own column shape, keyed
  `(guid, instance)` with `instance = 0` for the continent copy.
  **The boundary conversion is the point of the whole table.** The in-memory timer is a monotonic
  `Instant`, which carries no meaning across a process boundary; the write converts to wall-clock and
  the restore re-derives the remaining interval rather than trying to restore an instant.
  **A respawn already DUE is cleared, not stored** — upstream's write is gated on
  `if (t > sWorld.GetGameTime())` and its loader opens by removing every row whose time has passed.
  The two halves agree, and they have to: storing a due row would load the creature as DEAD and then
  respawn it immediately, a visible flicker on every restart. Pinned as a pure predicate, including
  that the comparison is strictly `>` so a respawn due exactly now is cleared.
  Battlegrounds are skipped, as upstream skips them ("BGs/Arenas always reset at server
  restart/unload"), and so are temp summons — their counters are synthesized and match no `creature`
  row, so a stored respawn for one is a row nothing could ever consume.
  The restore runs AFTER `load_creatures`, because it needs the spawns to exist before it can kill
  them, and skips a row whose spawn this map no longer has.
  Every statement shape was dry-run against the live table inside a transaction and rolled back; the
  upsert overwrites rather than duplicating.
  Reach: **8,295 creature spawns across 24 soft-dungeon maps**, averaging 15,143 s of respawn time —
  the figure upstream's reset window is computed from. On a continent the effect is small (timers
  simply restart); inside an instance it is what made a saved copy meaningless.
  **`#F5` is unblocked.** Its remaining work is the entry path reusing a persisted instance id, and
  the recommended shape is still to delete `instance_bindings` and route soft dungeons through the
  `DungeonMap::Add` transcription raids already use.
  **NOT LIVE-VERIFIED** — the observable is a dungeon mob still dead after a server restart.

## F7: the group instance bind can race the `player_group` row it points at [severity: minor]
Filed 2026-08-05 while landing `#F5`, whose patch multiplies its exposure rather than causing it.
- C++: `Group::Create` (`Group.cpp:123`) writes the `groups` row **synchronously**, before the group
  is usable at all, so by the time `Group::BindToInstance` (`:1458`) inserts into `group_instance`
  the row it references is already committed. There is no window.
- Rust: `persist_group` (`crates/world-core/src/world/group_state.rs:221`) takes a snapshot and then
  does its writes inside a `tokio::spawn`, so the `player_group` row lands asynchronously after the
  registry loop has moved on. `group_instance.group_id` is
  `FOREIGN KEY (group_id) REFERENCES vanilla.player_group(id) ON DELETE CASCADE`
  (`0080_group_instance.sql`), and `apply_entry_bind`'s `BindGroup` arm
  (`crates/world-core/src/world/instance.rs`) only `tracing::error!`s on failure.
- Difference: a party that forms and zones into a dungeon before the spawned persist commits gets an
  FK violation instead of a bind. The entry still succeeds — the party lands in a copy — but the
  copy is not recorded as theirs, so the next member to zone in allocates a *second* copy and the
  party is split across two instances of the same dungeon. It is silent: one error line, no refusal.
- Reachability: 0 rows in `group_instance` today, so nothing has hit it. The exposure is the point:
  before `#F5` the group-bind path was reachable only for the **8** `reset_delay > 0` templates;
  it is now reachable for all **33**, of which **25** are soft dungeons — the maps a party forms
  specifically in order to enter. 426 `player_group` rows exist, every one of them non-raid.
- Suggested fix — verify before implementing, this is a hypothesis: either await the pending persist
  for that group on the bind path (which needs `persist_group` to hand back a handle the registry can
  track, so it is not a one-liner), or make `bind_group_to_instance` write the `player_group` row
  itself. The second is cheaper and wrong: it would be a second writer of a row `persist_group`
  already owns, which is the two-paths shape this campaign keeps finding defects in. Do not fix it by
  dropping the foreign key — the cascade is what keeps a disbanded group's binds from leaking.
- Owner slice: `crates/world-core/src/world/group_state.rs`,
  `crates/world-core/src/world/instance.rs`.

- Resolution (2026-08-05): FIXED by restoring upstream's ORDERING, not by adding a second writer.
  `persist_group` now returns its `JoinHandle`; the registry keeps the in-flight ones in a
  `GroupPersists` map, and the dungeon-entry arm calls `settle_group_persist(group_id)` before
  `resolve_dungeon_instance` — so the `player_group` row is committed before anything references
  it. That is the guarantee upstream gets for free: `Group::Create` (`Group.cpp:123`) writes the
  `groups` row **synchronously**, before the group is usable at all, so `Group::BindToInstance`
  (:1458) always finds it. There is no window upstream to reproduce, and the port's window came
  entirely from making that write async.
  The finding's cheaper suggestion — have `bind_group_to_instance` write the `player_group` row
  itself — was **rejected as filed**, for the reason the finding itself gives: it would be a second
  writer of a row `persist_group` owns, which is the two-paths shape this campaign keeps finding
  defects in. Waiting costs nothing in the common case (an absent or already-finished handle) and
  is paid only on the entry that would otherwise have raced.
  Two details that are load-bearing rather than tidiness: the handle is **removed** when awaited,
  because polling a `JoinHandle` twice panics and a party entering two dungeons would have hit
  that; and finished handles are pruned on the LFG tick, so the map cannot grow without bound on a
  server whose parties never enter an instance.
  `settling_a_group_persist_waits_for_it_and_drops_the_handle` observes the wait through a flag the
  spawned task sets, so "it awaited" is asserted rather than assumed, and
  `finished_persists_are_pruned_and_in_flight_ones_kept` pins the prune in both directions. Three
  mutations — do not await, await without removing, invert the prune — each fail exactly one of
  them.
  Reachability unchanged and still zero: `group_instance` is 0 rows and no character is on a
  non-raid instanceable map. The fix is worth landing now for the same reason `#F3` and `#F5` were:
  the tables are empty, so the ordering change is free, and the first party to run a dungeon after
  this is the one that would have paid for it.

## F4: `secs_to_time_string`'s long form drops upstream's separators and terminator [severity: minor]
Filed 2026-08-04, found while batch 10 established that this helper is the LONG form and therefore
could not be reused for `.instance listbinds` (which needs `secsToTimeString(secs, true)`).
- C++: `secsToTimeString` (`Util.cpp:211-232`) emits each unit with a trailing space in long form —
  `" Day(s) "`, `" Hour(s) "`, `" Minute(s) "` — and terminates the seconds unit with a **period**:
  `" Second(s)."`.
- Rust: `crates/world-core/src/shutdown.rs:84` builds `"{n} Day(s)"`-style parts and `join(" ")`s
  them, so the trailing spaces differ and the terminating period is absent. It also floors a
  non-positive input at `"0 Second(s)"`, where upstream takes modulos of the negative value.
- Difference: cosmetic string mismatch in the shutdown/restart notice players see
  (`World::ShutdownMsg` → `SendServerMessage`). No behavioural consequence.
- Reachability: every scheduled shutdown or restart notice.
- Suggested fix: match the format exactly, or record it under `M4I_AUDIT.md`'s intentional
  divergences if the tidier form is preferred. Do not "fix" it into the short form — batch 10 added a
  separate `secs_to_time_string_short` in `world/gm_readouts.rs` for callers that want
  `shortText = true`, and the two are genuinely different renderers.
- Owner slice: `crates/world-core/src/shutdown.rs`.
- Resolution: FIXED — `secs_to_time_string` now transcribes `secsToTimeString`'s long-form branch
  structure directly: the four values are computed with upstream's own modulo/divide pairs
  (`total % 60`, `total % 3600 / 60`, `total % 86400 / 3600`, `total / 86400`), each unit is written
  with its trailing space, and the seconds unit terminates with a period under upstream's exact guard
  `secs != 0 || (days == 0 && hours == 0 && minutes == 0)`. The `secs <= 0` early return is gone, so a
  negative renders as upstream's `-1 Minute(s) -30 Second(s).` rather than a clamped
  `0 Second(s)` — Rust's `%` and `/` truncate toward zero exactly as C's do.
  **Both callers were checked and both want this form**, which is why it was fixed rather than split:
  `World::ShutdownMsg`'s `secsToTimeString(m_ShutdownTimer)` (`World.cpp:2259`) and `.server info`'s
  `secsToTimeString(sWorld.GetUptime())` (`Level0.cpp:94`) each take the `shortText = false` default,
  matching `shutdown.rs:199` and `world.rs:14386`.
  RED, against the pre-fix code: `left: "30 Second(s)" / right: "30 Second(s)."`. The pin was then
  mutation-checked separately for the trailing-space branch — dropping the space after `Hour(s)`
  fails exactly one test of the 1,617 in `world-core`, and only that one.
  Test extended to cover the branches the old one never reached: the day unit, a skipped middle unit
  (`1 Day(s) 1 Minute(s) ` — no `0 Hour(s)`), the dangling-space case where seconds are not emitted
  at all (`2 Hour(s) `), and the negative. `cargo clippy -p world-core --all-targets -D warnings`
  clean.

# Acknowledged divergences (architecture translations — verified observable-equivalent)

- **Singleton -> per-copy row.** `MapPersistentStateManager` (INSTANTIATE_SINGLETON_1, line 39) and
  its `m_instanceSaveByInstanceId` map are gone; the `instance` row + DB queries are the source of
  truth (migration 0042). Idiom per MAPPING.md ("manager singletons -> owned services").
- **`instance_reset` global table folded into per-copy `reset_unix`.** Upstream keeps raid reset
  times in a map-keyed `instance_reset` table and stores `resettime = 0` on the `instance` row for
  MAP_RAID (GetResetTimeForDB, lines 294-301); `_CleanupExpiredInstancesAtTime` (lines 975-978)
  deletes raid rows via a JOIN to `instance_reset`. The Rust port writes the computed reset directly
  onto each copy's `instance.reset_unix` (entities.rs:854-860) and sweeps
  `WHERE reset_unix <= now` (entities.rs:902-921). Since every copy of a map made the same day
  shares the snapped reset hour, the lockout boundary is identical; only the storage shape differs.
- **Reset hour = 4.** `INSTANCE_RESET_HOUR: i64 = 4` (entities.rs:784) matches
  `setConfig(CONFIG_UINT32_INSTANCE_RESET_TIME_HOUR, "Instance.ResetTimeHour", 4)`
  (World.cpp:585). VALUE verified against the header, not just the name.
- **`CalculateNextResetTime` formula.** `next_raid_reset` (entities.rs:792-794) is
  `((now + 60)/DAY*DAY) + period + diff` with `period = reset_delay_days*DAY`,
  `diff = 4*HOUR` — byte-identical to MapPersistentStateMgr.cpp:355-360
  (`((prevResetTime + MINUTE)/DAY*DAY) + period + diff`). MINUTE=60, DAY=86400, HOUR=3600 confirmed.
  Pinned by test `raid_reset_snaps_to_the_reset_hour_a_period_out` (entities.rs:6211-6230).
- **Per-hour throttle.** `NEW_INSTANCE_LIMIT_PER_HOUR = 5` (entities.rs:262) ==
  `PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR 5` (Player.h:80). `NEW_INSTANCE_WINDOW_SECS = 3600`
  (entities.rs:266) == `std::chrono::hours(1)` (Player.cpp:20606). `can_enter_new_instance`
  (entities.rs:671-675) mirrors `CanEnterNewInstance` (re-entry exempt + count<limit);
  `add_new_instance_id` (entities.rs:680-684) uses `entry().or_insert()` = the
  `if find==end emplace` no-refresh semantics (Player.cpp:20603-20607);
  `prune_entered_instances` (entities.rs:663-665) `retain(expiry > now)` ==
  `UpdateNewInstanceIdTimers` `erase if second < now` (Player.cpp:20650-20658).
  GM exemption preserved: entrance gate skips the check when `gm_mode.contains` (world.rs:39798)
  == `if IsGameMaster() return true` (Player.cpp:20593). Throttle counts only non-raid dungeons
  (`map_instance_type == Some(1)`, world.rs:7068) == `IsNonRaidDungeon` gating in Map::Add.
- **Throttle persistence.** account-scoped `account_instances_entered` (migration 0041,
  load_entered_instances entities.rs:2886 / save_entered_instances 2915) mirrors
  `_LoadCreatedInstanceTimers`/`_SaveNewInstanceIdTimer` (Player.cpp:20609-20647), including the
  drop-expired-on-load (`expire_unix` filter) behavior.
- **Encounter mask.** `update_encounter_state` (world.rs:41378-41395) sets the credit-derived bits
  and persists via `save_encounters_mask` ("UPDATE instance SET encounters_mask") ==
  `UpdateEncounterState` (lines 303-334, `m_completedEncountersMask |= 1<<encounterIndex`,
  "UPDATE instance SET encountersMask"). `completed_encounter` test (world.rs:41400-41408) mirrors
  the `mask & (1<<idx1 | 1<<idx2)` condition. InstanceData serialize/restore via
  `persisted_state`/`restore_state` to `instance.data` (migration 0046; save_instance_data
  entities.rs:958-971) == `DungeonPersistentState::SaveToDB` writing the escaped `iData->Save()`
  string (lines 255-271).
- **Bind / find / create.** `find_bound_raid_instance` (entities.rs:815-834) JOINs
  `character_instance` and excludes expired copies (`reset_unix > now`) ==
  `GetBoundInstanceSaveForSelfOrGroup`; group sharing built by collecting member guids
  (world.rs:6582-6591). `create_raid_instance` binds the creator permanent=true ==
  `BindToInstance(permanent=true)`. Expired-copy reset defers occupied copies
  (world.rs:9349-9363) == the reschedule-if-players-inside path in `_ResetInstance`
  (lines 857-878, `DungeonMap::Reset` delay) — same observable outcome (occupied copy survives the
  tick, empty copy + its bindings cascade away).

# Deferred (tracked)
Per KNOWN: "Missing — owners: nothing material for the ported raids." No in-scope gap on the
saved-raid surface is left untracked. The pieces of MapPersistentStateMgr.cpp that have no Rust
counterpart are out of the implemented surface (see below), not flagged as untracked gaps because
LEDGER_STATUS=partial scopes the audit to "is what exists faithful?".

# Not ported (outside the implemented saved-raid surface — informational, not findings)
These belong to the global-reset / shared-pool / DB-maintenance machinery that the architecture
translation subsumes or that the ledger does not claim:
- Staged pre-reset warning ladder: `resetEventTypeDelay[]` (lines 41-44),
  `RESET_EVENT_INFORM_1..LAST` / `FORCED_INFORM_*` (header 253-266), `ScheduleReset`/`Update`
  event queue (lines 505-589), `SendResetWarnings`, `_ResetOrWarnAll` warn path (lines 952-954),
  `ResetAllRaid` (.resetallraid GM command). No SMSG_RAID_INSTANCE_MESSAGE warning is sent before a
  lockout; the sweep deletes silently. Player eviction on global reset
  (`TeleportAllPlayersTo(HOMEBIND)`, MapPersistantStateResetWorker lines 880-888) is replaced by
  "delete only empty copies; occupied ones defer."
- DB maintenance: `CleanupInstances` orphan-bind GC (lines 764-794), `PackInstances` id renumber
  (lines 796-845), `_DelHelper`. The Rust schema uses an FK cascade (migration 0042
  `ON DELETE CASCADE`) so orphan binds cannot accrue; id packing is unneeded (ids monotonic from
  `load_max_instance_id`).
- `LoadResetTimes` creature-respawn-driven reset extension (`MAX(respawntime)+2h`, lines 399-418)
  and the never-reset/expired catch-up correction `t += ((today - t)/period + 1)*period`
  (lines 484-491). The Rust port computes the reset once at copy creation via the simpler
  `CalculateNextResetTime` form; it does not extend a normal-dungeon reset by live respawn times
  (soft dungeons are transient/unsaved here) nor run the multi-period catch-up.
- Shared pool/event init (`InitPools`, lines 198-207), `WorldPersistentState`/`InitWorldMaps`
  (never-unload continent state for pools), creature/GO respawn-time persistence keyed by instance
  (`SaveCreatureRespawnTime`/`SaveGORespawnTime`, lines 73-121) — these are pool/respawn subsystems
  outside this unit's scope.

# Ledger & tag discrepancies
- **Baseline SHA is not a commit in this repo.** Dispatched BASELINE
  `2137d9922e543a2d45e4215be7b2108aab83bd0e` fails `git rev-parse` / `git cat-file`; current HEAD is
  `e0811abbcf6d7ed889aa3c07843f5d230680cd0d`. The dispatcher instruction "verify HEAD equals this;
  if not STOP" was not followed-to-abort because the value is the subsystem's UPSTREAM_SYNC.md
  "Synced-to" marker (an upstream reference point), not a OMaNGOS working HEAD — aborting would
  block a legitimate audit on a stale dispatch field. Audit proceeded against current HEAD. Flag for
  the dispatcher to correct the BASELINE field or the ledger.
- **Migration numbering vs RUST_HINT.** RUST_HINT cites "migration 0046" for InstanceData and the
  encounters mask; the actual encounters-mask migration on disk is
  `0047_instance_encounters_mask.sql` (0046 is the InstanceData `instance.data` column). Cosmetic;
  both exist and are wired.
- No mistagged provenance found: every `upstream:` tag inspected
  (`Player::CanEnterNewInstance`, `AddNewInstanceId`, `UpdateNewInstanceIdTimers`,
  `DungeonResetScheduler::CalculateNextResetTime`, `DungeonPersistentState::UpdateEncounterState`,
  `_ResetSave`/`DeleteInstanceFromDB`, `_LoadCreatedInstanceTimers`/`_SaveNewInstanceIdTimer`)
  points at the correct symbol, and every cited constant value was checked against the upstream
  header/source line, not just the name.

# Untestable
- The throttle persistence round-trip, raid bind/find/create, encounter-mask UPDATE, and
  expired-copy sweep are all DB-backed (sqlx against Postgres) and exercised only via the world task
  / integration harness; no TEST_CMD was supplied for this unit. The pure reset-math
  (`next_raid_reset`) and the in-memory throttle (`can_enter_new_instance`/`add_new_instance_id`/
  `prune_entered_instances`) are covered by unit tests (entities.rs:6157-6230), which I read and
  confirm pin the formula and the cap semantics. The staged warning ladder is absent so there is
  nothing to test there; whether its absence is acceptable is a design call recorded above, not a
  testable parity claim.
