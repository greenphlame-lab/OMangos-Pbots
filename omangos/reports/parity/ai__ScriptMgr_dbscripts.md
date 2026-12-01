---
area: ai (DBScripts command interpreter)
slice: ScriptAction::ExecuteDbscriptCommand SCRIPT_COMMAND_* execution switch (the 24 ported commands)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F12 all resolved)
checked: 2026-06-14
---

# Summary
The Rust interpreter lives in `crates/world-core/src/world.rs` (`run_script_step` @15707,
`start_dbscript` @15653, `tick_dbscripts` @15684); `dbscripts.rs` is only the table store.
24 `SCRIPT_COMMAND_*` arms are ported, matching the KNOWN note ("engine + 24 commands").
The delay/queue model, buddy/flag resolution (BUDDY_BY_GUID, BUDDY_AS_TARGET, REVERSE,
SOURCE_TARGETS_SELF, COMMAND_ADDITIONAL), TERMINATE_SCRIPT/TERMINATE_COND, and the common
single-text/single-target cases are faithful. But several ported arms drop a datalong-selected
sub-mode or invert it: MODIFY_NPC_FLAGS swaps the 0/2 change-modes, OPEN/CLOSE_DOOR collapse to a
single toggle (CLOSE never closes), and DESPAWN_GO misreads its despawn-delay arg as a GO db-guid.
Two RNG points (TALK gap-handling, CAST_SPELL/EMOTE alternate selection) diverge. None of these
gaps are listed in KNOWN, so the inverted/dropped sub-modes are untracked findings, not deferrals.
No dbscript tests exist (`cargo nextest run -p world-core dbscript` => 0 tests).

# Findings

## F1: MODIFY_NPC_FLAGS change-mode 0 and 2 are swapped [severity: major]
- C++: ScriptMgr.cpp:2514-2536 (`SCRIPT_COMMAND_MODIFY_NPC_FLAGS`) — `change_flag`(datalong2):
  `0`=REMOVE, `1`=SET(add), `2`=TOGGLE.
- Rust: world.rs:15932-15943 — `match step.datalong[1] { 1 => OR(set), 2 => AND!(remove),
  _ => XOR(toggle) }`. So `2` removes (should toggle) and `0` toggles (should remove).
- Difference: a step with datalong2=0 meant to *clear* an npc flag instead *toggles* it (adds it
  if absent); datalong2=2 meant to *toggle* instead *removes*. Concrete: change_flag=0,
  flag=UNIT_NPC_FLAG_GOSSIP(0x1) on an NPC without gossip => C++ leaves it off, Rust turns gossip
  ON. Observable to the player (a gossip eye appears / quest-giver flag flips wrongly).
- Suggested fix: map `0 => REMOVE`, `1 => SET`, `2 => TOGGLE` (else => log unexpected, as C++ does).
- Resolution: extracted pure `npc_flag_change(flags, mask, mode)` (0=remove, 1=set, 2=toggle,
  else None→warn) and rewired arm 29 to it. crates/world-core/src/world.rs (arm 29 ~16434,
  helper ~31599). Unit tests `modify_npc_flags_change_modes_match_upstream`,
  `modify_npc_flags_remove_does_not_add_a_missing_flag`.

## F2: OPEN_DOOR / CLOSE_DOOR collapse to one toggle; CLOSE never closes [severity: major]
- C++: ScriptMgr.cpp:2053-2092 — OPEN sets the door ACTIVE (open), CLOSE sets it READY (closed),
  each with a state precheck (skip if already in target state) and a separate `alternate`(datalong3)
  arg. Also falls back to `pSource` GO when goGuid==0, and toggles a BUTTON pTarget too.
- Rust: world.rs:15848-15855 — both `11 | 12` call `use_door_or_button`, which (26067/25789) only
  acts when state==READY, flipping READY->ACTIVE then auto-resetting. No open/close distinction,
  no `alternate`, no source-GO fallback, no button-target propagation.
- Difference: CLOSE_DOOR (12) on an open (ACTIVE) door does nothing (C++ closes it); CLOSE_DOOR on a
  closed door is a no-op in both. So a script that explicitly closes a door it opened earlier leaves
  it open in Rust. Conversely a CLOSE_DOOR authored against a READY door would *open* it. goGuid==0
  (source-buddy door) never fires.
- Suggested fix: branch on command 11 vs 12; for 12 close (ACTIVE->READY) with the same precheck;
  honor goGuid==0 source fallback and datalong3 `alternate`.
- Resolution: new `change_door(guid, open, reset, alternate, now)` with the open/close precheck
  (skip when already in target state), `GO_STATE_ACTIVE_ALTERNATIVE` on `alternate`, GO-type gate
  (DOOR/BUTTON), and the BUTTON-target propagation. Arm 11|12 branches on the command, falls back
  to the source GO when datalong[0]==0, and applies the change to a GO target. The reference's
  toggling auto-reset (a CLOSE'd door re-opening to its default on cooldown) is not replicated —
  this model only ever resets to closed; documented on `change_door`. crates/world-core/src/world.rs
  (arm 11|12 ~16213, `change_door` ~26420).
- Resolution: the auto-reset noted above as not replicated is not an upstream bug; it was a port
  gap and is now ported. `change_door` follows `UseOpenableObject`: an activated door is reset
  (`ResetDoorOrButton`, dropping its pending reset), a door at rest is used in either direction and
  swings back after the script's delay, so a CLOSE of a hand-opened door re-opens on cooldown. Only
  a BUTTON target follows the door. Pinned by
  `a_scripted_close_of_a_resting_open_door_reopens_after_the_reset_delay` and
  `a_scripted_open_of_an_activated_closed_door_resets_it` (go_use_state.rs). No UPSTREAM_BUGS entry.

## F3: DESPAWN_GO treats the despawn-delay arg as a GO db-guid [severity: major]
- C++: ScriptMgr.cpp:2864-2872 (`SCRIPT_COMMAND_DESPAWN_GO`) — operates on `pTarget` (must be a GO),
  `ForcedDespawn(despawnGo.despawnDelay)` where despawnDelay = datalong (datalong[0]).
- Rust: world.rs:15989-15994 — looks up `gameobject_guids.get(&step.datalong[0])` (interpreting the
  *delay* as a spawn-id), despawns that; only falls back to `target` if no spawn matches; passes no
  delay (`despawn_gameobject(_, now)` @26067 has no delay parameter).
- Difference: with the normal authoring (delay in datalong[0], object = resolved target), Rust either
  (a) despawns an unrelated GO whose db-guid equals the delay value, or (b) despawns the right target
  but *immediately*, ignoring the delay. Concrete: despawnDelay=2 => Rust despawns the GO with
  spawn-id 2 (e.g. a door elsewhere) instead of the target after 2s.
- Suggested fix: despawn `target` (the resolved GO) and thread `step.datalong[0]` as a delayed
  despawn; do not use datalong[0] as a guid lookup key.
- Resolution: arm 40 now operates on the resolved `target` GO; datalong[0]==0 despawns immediately,
  otherwise it queues a new `pending_go_despawns: Vec<(Instant, ObjectGuid)>` that
  `process_respawns` drains into `despawn_gameobject`. No more guid-lookup on the delay value.
  crates/world-core/src/world.rs (arm 40 ~16494, field ~9378, init ~8573, drain ~12572).

## F4: CAST_SPELL ignores the dataint alternate-spell randomization [severity: minor]
- C++: ScriptMgr.cpp:2134-2143 — counts non-zero `textId`(dataint) entries `filledCount`; if >0,
  `urand(0, filledCount)` (inclusive) picks: 0 keeps the primary `castSpell.spellId`, k>=1 selects
  `textId[k-1]`. Also drops the target on SPELL_ATTR_EX_EXCLUDE_CASTER and on COMMAND_ADDITIONAL,
  and passes `castSpell.castFlags`.
- Rust: world.rs:15861-15863 — always casts `step.datalong[0]`; dataint alternates, the
  exclude-caster/COMMAND_ADDITIONAL target-drop, and castFlags are all unused.
- Difference: a cast script offering a random spell set always casts the primary; the 1/(n+1) chance
  of the primary vs alternates is lost. Same RNG family as TALK; observable spell selection differs.
- Suggested fix: replicate the `urand(0, filledCount)` inclusive pick over dataint with the primary
  as slot 0; apply COMMAND_ADDITIONAL target-drop.
- Resolution: arm 15 now counts the contiguous dataint prefix (`dataint_prefix_len`), does the
  inclusive `random_range(0..=filled)` pick (0=primary, k>=1=dataint[k-1]), and drops the target to
  a self-cast on `SPELL_ATTR_EX_EXCLUDE_CASTER` (when target==source) or COMMAND_ADDITIONAL. The
  castFlags (datalong2) are still unmodelled by `execute_cast` and remain noted. crates/world-core/
  src/world.rs (arm 15 ~16275).

## F5: EMOTE ignores the dataint alternate-emote random pool [severity: minor]
- C++: ScriptMgr.cpp:1798-1812 — pool = [emote.emoteId, textId[0..] up to first 0]; emits
  `emotes[urand(0, size-1)]`.
- Rust: world.rs:1764-1775 — emits only `datalong[0]`, never the dataint alternates.
- Difference: multi-emote randomized steps always play the first emote.
- Suggested fix: build the pool from datalong[0] plus non-zero dataint, choose uniformly.
- Resolution: arm 1 builds `pool = [datalong[0], dataint…]` stopping at the first zero, and
  `choose`s uniformly before the `Emote::try_from`. crates/world-core/src/world.rs (arm 1 ~16140).

## F6: TALK random pool includes entries past a zero gap [severity: minor]
- C++: ScriptMgr.cpp:1779-1791 — only randomizes when `textId[1]` is set; scans from index 2 to the
  first zero, then `urand(0, i-1)`. A zero at textId[1] means "use textId[0] only"; the scan stops at
  the first gap.
- Rust: world.rs:1755-1761 — collects *all* non-zero dataint and `choose`s. Differs only when there
  is an interior zero gap (e.g. textId = [5,0,7,0]): C++ uses 5 only; Rust picks 5 or 7.
- Difference: rare authoring edge (gapped text arrays) shifts the line said.
- Suggested fix: stop collecting at the first zero (match the C++ contiguous-prefix rule).
- Resolution: arm 0 now uses textId[0] unless textId[1] is set, then randomizes over the
  contiguous prefix (scan from index 2 to the first zero, `random_range(0..count)`) — an interior
  gap caps the pool. crates/world-core/src/world.rs (arm 0 ~16124). Unit test
  `dataint_prefix_stops_at_the_first_gap` pins the prefix rule.

## F7: KILL_CREDIT ignores group-credit and dynamic (entry==0) modes [severity: minor]
- C++: ScriptMgr.cpp:1947-1978 — `killCredit.isGroupCredit`(datalong2) selects
  `RewardPlayerAndGroupAtEventCredit` vs `KilledMonsterCredit`; entry==0 takes the reward source's
  entry (dynamic credit).
- Rust: world.rs:8 (13) `8 =>` @15813-15817 — `quest_credit(player, entry, source, 0, false)`:
  datalong2 unread (always single-player credit), and entry==0 returns early in `quest_credit`
  (@25446) so dynamic kill-credit is dropped.
- Difference: group-wide quest credit scripts only credit the turning-in player; entry-0 dynamic
  credit does nothing.
- Suggested fix: read datalong2 for the group path; fall back to the source creature's entry when
  datalong[0]==0.
- Resolution: arm 8 resolves the reward source (whichever endpoint is a creature), uses its entry
  for dynamic credit (entry==0; skips when there is no creature partner, like C++), and routes to a
  new `group_event_credit` (mirroring `RewardPlayerAndGroupAtEventCredit` — every group member
  within `GROUP_REWARD_DISTANCE` of the source, alive-or-not-released) when datalong2 != 0, else the
  single-player `quest_credit`. crates/world-core/src/world.rs (arm 8 ~16224,
  `group_event_credit` ~26050).

## F8: REMOVE_AURA ignores charge/stack mode and by-caster variant [severity: minor]
- C++: ScriptMgr.cpp:2109-2132 — `defaultOrChargeOrStack`(datalong2): 0=remove all
  (or RemoveAurasByCasterSpell when COMMAND_ADDITIONAL), 1=RemoveAuraCharge, 2=RemoveAuraStack.
- Rust: world.rs:15857-15859 — always `remove_aura(source, datalong[0])` (full removal); datalong2
  and the COMMAND_ADDITIONAL by-caster branch are unread.
- Difference: charge/stack-decrement scripts strip the whole aura instead of one charge/stack.
- Suggested fix: dispatch on datalong2 to charge/stack helpers; honor COMMAND_ADDITIONAL by-caster.
- Resolution: arm 14 dispatches on datalong2: 0 = full removal, or by-caster (only strip the copy
  whose `aura.caster == target`) under COMMAND_ADDITIONAL; 1 = `consume_charge` then full removal on
  the last charge; 2 = stack-drop. Since this port refreshes (does not stack) the same spell, a
  one-stack aura is fully removed and mode 2 collapses to full removal — documented inline.
  crates/world-core/src/world.rs (arm 14 ~16243).

## F9: SET_FACING ignores resetFacing (always faces target) [severity: minor]
- C++: ScriptMgr.cpp:2757-2776 — when `setFacing.resetFacing`(datalong) != 0, face the
  reset/respawn orientation; else face the target object.
- Rust: world.rs:15973-15987 — always computes orientation toward the target; datalong[0] unread.
- Difference: a "face home/reset" step instead turns toward whatever target is bound.
- Suggested fix: when datalong[0] != 0, set orientation to the spawn/respawn orientation.
- Resolution: arm 36 honors resetFacing (datalong[0]): when set it faces the reset/home
  orientation, sourced from the combat leash `home` (engage point) if engaged, else the wander
  origin, else the current facing (the live creature carries no separate persisted spawn
  orientation — its live position doubles as spawn for a creature that never moved; documented
  inline). datalong[0]==0 keeps the face-target turn. crates/world-core/src/world.rs (arm 36 ~16530).

## F10: SEND_AI_EVENT direction/value/radius differ [severity: minor]
- C++: ScriptMgr.cpp:2738-2755 — sends the event to *pTarget*'s AI (or around source within
  `radius`=datalong2), carrying `value`=datalong3; distinguishes creature/player send vs receive.
- Rust: world.rs:15968-15971 — `fire_ai_event(source, kind, Some(target))` fires the *source's* own
  EventAI table entries matching `event_type==kind`; radius/value unused.
- Difference: the recipient and the carried value differ; AI-event relays meant to poke the target's
  AI instead re-trigger the source's events. Marked minor because EventAI's received-event surface in
  this port is limited; flagging for confirmation.
- Suggested fix: confirm whether the EventAI runtime models received AI events on the target; if so
  route to the target and pass datalong3 as the value.
- Resolution: the EventAI runtime DOES model received events (`EVENT_T_RECEIVE_AI_EVENT`, via the
  existing `throw_ai_event`). Arm 35 now routes faithfully: with a radius (datalong2) it uses
  `throw_ai_event` to notify `RECEIVE_AI_EVENT` listeners around the source; with no radius it sends
  straight to the target's AI via a new `send_ai_event_to` (fires the target's matching
  `RECEIVE_AI_EVENT` entries by type + sender entry). The carried value (datalong3) is unused — the
  receive-event runtime matches on eventType + sender entry, not on the misc value; documented
  inline. crates/world-core/src/world.rs (arm 35 ~16500, `send_ai_event_to` ~21824).

## F11: buddy search picks first-in-iteration, not nearest; 0-radius floors to 1y [severity: minor]
- C++: ScriptMgr.cpp:2590 (and the shared buddy path) uses
  `NearestCreatureEntryWithLiveStateInObjectRangeCheck` — the *nearest* live creature, 3D distance.
- Rust: world.rs:15715-15735 — `entities_near(..).find_map(..)` returns the first match in iteration
  order using 2D `horizontal_distance`, and `search_radius` is floored to `1.0` via `.max(1.0)`.
- Difference: with two same-entry buddies in range the wrong one may bind; a 0-radius exact search
  becomes a 1-yard search; vertical separation is ignored.
- Suggested fix: pick the minimum-distance candidate; use 3D distance; do not floor radius to 1.
- Resolution: the buddy-by-entry search now `filter_map`s to (guid, distance) using `distance_3d`,
  `min_by` total_cmp picks the nearest, and the radius is the exact search distance (the `.max(1.0)`
  floor is gone). crates/world-core/src/world.rs (~16102).

## F12: `SET_WORLDSTATE` writes a second store that nothing reads [severity: major]
Filed 2026-08-04, surfaced by the `gm__commands#F3` batch-11 work (`.worldstate variables`, commit
`e51931ba`) rather than by an audit of this unit. The readout only had to print the store to expose it.
- C++: `ScriptMgr.cpp:3264` — `SCRIPT_COMMAND_SET_WORLDSTATE` is
  `m_map->GetVariableManager().SetVariable(script->setWorldState.stateId, ...)`. There is exactly ONE
  per-map store, `WorldStateVariableManager::m_variables`, and `CONDITION_WORLDSTATE`
  (`Conditions.cpp:496`) reads that same store through `map->GetVariableManager().GetVariable`.
- Rust: there are **two** per-map stores, and both carry an `upstream:` tag pointing at
  `WorldStateVariableManager::m_variables`. `MapData::variables` (`crates/world-core/src/conditions.rs`
  `VariableManager`, held at `world.rs:19293`) is what conditions, worldstate expressions, gossip and
  `.worldstate` read. `MapData::map_world_states` (`world.rs:19768`, a bare `HashMap<i32, i32>`) has a
  single writer — the arm-53 handler at `world.rs:35497` — and, verified by grep, **zero readers
  anywhere in the workspace**.
- Difference: every `SET_WORLDSTATE` a db-script executes lands somewhere nothing can observe, so the
  `CONDITION_WORLDSTATE` gates those scripts exist to open always read 0 and never fire.
- Reachability, measured on the live DB: **55** command-53 rows across the ten `dbscripts_*` tables
  write **25 distinct ids**, and all 25 are read by `CONDITION_WORLDSTATE` (type 42) rows. Perfect
  overlap — there is no partial case where the write happens to be unread by accident. (Of the 35
  distinct ids read by type-42 conditions, the other 10 are the script-verb-written `330001`/`330002`/
  `700001` and seven with no writer at all.)
- Suggested fix: point `world.rs:35497` at `self.sim.variables.set(id, value)` and delete
  `map_world_states` (`world.rs:19768` and its init at `:17318`). Two things to get right while doing
  it: `VariableManager` is already a `BTreeMap` with `iter()` as of batch 11, so nothing else is
  needed to support it; and **the arm's unconditional broadcast should go** — `WorldStateVariable::send`
  defaults false and `SetVariableData` is called from exactly three files in the whole classic tree
  (`BattleGroundAB/AV/WS`, verified by grep), so upstream broadcasts none of these 25.
- Blocked on a file outside the batch that found it: `crates/world-core/src/world/harness.rs:287`
  names `map_world_states` in an explicit `MapData` struct literal, so the field cannot be removed
  without editing it. That is the only blocker.
- Owner slice: `crates/world-core/src/world.rs`, `crates/world-core/src/world/harness.rs`.
- **Reach was UNDERSTATED when filed, and the missing link was found by a wider grep.** The filing
  stopped at "25 `CONDITION_WORLDSTATE` rows read them". Chasing who reads *those* rows through every
  `*.condition_id` column found nothing — the too-narrow grep this campaign keeps re-learning. The real
  consumer column is **`spawn_group.worldstate`**, which despite its name holds a CONDITIONS entry id,
  not a worldstate id (`spawn_group 19924 → worldstate 4003`; `conditions` entry `4003` is
  `type=42, value1=19924`). Upstream confirms the chain at
  `classic/src/game/Maps/SpawnGroup.cpp:415-420` (`SpawnGroup::IsWorldstateConditionSatisfied` →
  `IsConditionSatisfied(..., CONDITION_FROM_WORLDSTATE)`).
  So the live chain is `dbscript cmd 53` → variable store → `conditions` type 42 → `spawn_group` gate →
  **creature spawns**, and this port implemented every link except the first. Measured: **25 spawn
  groups and 86 creature spawns were permanently suppressed**, because the gate never left 0 — the
  Darkshore *Absent Minded Prospector* and Volcor escort waves, Ashenvale's *King of the Fouldweald*,
  the STV *Stranglethorn Fever* waves incl. Mokk the Savage, Duskwood's Plague Spreader, the Stonetalon
  q.1090 waves, and the Barrens control valves. Ordinary 10-40 levelling content, not edge cases.
  One second-order casualty too: `dbscripts_on_event` 6721 is the only `TERMINATE_COND` row naming a
  type-42 condition (`command=34, datalong=18003, data_flags=8`), so with the gate stuck at 0 it always
  terminated at its 180 s mark and its three follow-up steps never ran.
- Resolution: FIXED — arm 53 in `run_script_command` now calls `self.sim.variables.set(..)`, the store
  every reader consults, and `map_world_states` is deleted outright (declaration, `MapData` init, and
  the `world/harness.rs` init that was the one out-of-file blocker).
  **The broadcast was removed, not repointed.** Upstream sends a variable only when its `send` flag is
  set, and `SetVariableData` — the only thing that sets it — is called from exactly three files in the
  whole classic tree (`BattleGroundWS/AV/AB`, verified by grep), so none of these 25 is ever sent. The
  port had been emitting an `SMSG_UPDATE_WORLD_STATE` per write for a state id the client has no UI
  for; the fix therefore removes packets as well as fixing the gate.
  **No unchanged-value guard was added, deliberately.** Upstream's `SetVariable`
  (`WorldStateVariableManager.cpp:60-69`) early-returns on an unchanged value, but its
  `m_variables[Id]` has already materialised the entry by then — the return guards only the broadcast.
  An unconditional write produces an identical store and an identical (empty) packet stream.
  Pinned by `set_worldstate_writes_the_store_conditions_read_and_broadcasts_nothing`, which asserts the
  gate reads 0 first (so it cannot pass vacuously), then that the write lands in `sim.variables`, then
  that no `SMSG_UPDATE_WORLD_STATE` (0x02C3) reaches a spawned onlooker — that second assertion is what
  stops a future "just repoint the write" from leaving the broadcast behind. Mutation-checked: removing
  the write fails exactly one of world-core's 1,638 tests. 4115 workspace tests green, clippy clean.

# Acknowledged divergences
- Manager singleton -> map-owned interpreter, ByteBuffer opcodes -> typed messages, GUID u64 ->
  ObjectGuid: idiom translations per MAPPING.md, behavior-preserving here.
- The modern C++ multi-source x multi-target `GetScriptProcessTargets` cartesian (HandleScriptStep
  @1726-1748) is simplified to a single source/target pair in Rust. Acceptable for the common
  single-buddy case; only matters for pool/multi-buddy steps (none of which are in the ported arms
  beyond the F11 nearest-vs-first nuance).
- TERMINATE_SCRIPT (31) / TERMINATE_COND (34): per-instance step cancellation and the
  COMMAND_ADDITIONAL inversion match the C++ result semantics (world.rs:15944-15966).
- Door auto-reset clamp `(delay).max(15)` matches C++ `resetDelay < 15 ? 15`.

# Deferred (tracked)
KNOWN ("engine + 24 commands; movement-point scripts deferred") covers the un-ported commands.
Deferred-by-design (hit the `other => log_unported_script_command` arm @16000), NOT findings:
- 2 FIELD_SET, 4 FLAG_SET, 5 FLAG_REMOVE, 6 TELEPORT_TO, 13 ACTIVATE_OBJECT, 19 PLAY_MOVIE,
  21 SET_ACTIVEOBJECT, 23 MORPH_TO_ENTRY_OR_MODEL, 24 MOUNT_TO_ENTRY_OR_MODEL, 25 SET_RUN,
  27 GO_LOCK_STATE, 30 SEND_TAXI_PATH, 32 PAUSE_WAYPOINTS, 33 RESERVED_1, 37 MOVE_DYNAMIC,
  38 SEND_MAIL, 39 SET_HOVER, 41 RESPAWN, 42 SET_EQUIPMENT_SLOTS, 43 RESET_GO, 44 UPDATE_TEMPLATE,
  46 CAST_CUSTOM_SPELL, 47 INTERRUPT_SPELL, 48 MODIFY_UNIT_FLAGS, 49 SET_DATA_64, 50 ZONE_PULSE,
  51 SPAWN_GROUP, 52 SET_GOSSIP_MENU, 53 SET_WORLDSTATE, 54 SET_SHEATHE, 55 SET_STRING_ID,
  200 MEETINGSTONE.
- MOVE_TO (3) sub-modes textId[0]==1/2 (respawn-point / group MoveHome), MoveCharge travelSpeed,
  and the COMMAND_ADDITIONAL NearTeleport path are not ported (world.rs:15778-15805 does the plain
  MovePoint only) — these are movement-point behaviors, covered by the "movement-point scripts
  deferred" note.
- MOVEMENT (20) handles only datalong[0] 0 (idle) and 1 (random); other modes log-and-skip
  (world.rs:15908) — also movement-point deferral.

# Ledger & tag discrepancies
- KNOWN says "24 commands" — the implemented arm count is exactly 24 (0,1,3,7,8,9,11/12 [counted
  as the two it claims],14,15,16,17,18,20,22,26,28,29,31,34,35,36,40,45). Accurate.
- `dbscripts.rs` carries `upstream: classic/src/game/DBScripts/ScriptMgr.* (ScriptInfo, LoadScripts)`
  but the *execution* (the parity-bearing logic, `ExecuteDbscriptCommand`) lived untagged inside
  `world.rs::run_script_step`. FIXED: the `run_script_step` doc comment now tags
  `ScriptAction::ExecuteDbscriptCommand` (the `SCRIPT_COMMAND_*` switch) and
  `ScriptAction::GetScriptProcessTargets` (buddy search); each rewritten arm carries an inline
  `upstream: SCRIPT_COMMAND_*` note.
- Findings F1-F3 (inverted MODIFY_NPC_FLAGS, collapsed door open/close, DESPAWN_GO guid misread)
  are NOT noted in KNOWN as gaps; per the audit rules these are untracked findings, and the M4.n
  ledger's "24 commands [done]" claim overstates fidelity for those three arms.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ SCRIPT_COMMAND_* cases in file: ~57 (0-55 + 200). Ported arms audited: 24
  (0,1,3,7,8,9,11,12,14,15,16,17,18,20,22,26,28,29,31,34,35,36,40,45). All 24 read in C++ and Rust.
- Deferred (log-and-skip) commands: enumerated under "Deferred (tracked)"; spot-checked that they
  fall through to `log_unported_script_command` rather than mis-executing.
- Constants verified against headers: npcFlag.change_flag=datalong2, changeDoor.resetDelay=datalong2,
  despawnGo.despawnDelay=datalong, sendAIEvent.{eventType=datalong,radius=datalong2,value=datalong3},
  setFacing.resetFacing=datalong, killCredit.isGroupCredit=datalong2, removeAura.
  defaultOrChargeOrStack=datalong2 (ScriptMgr.h:221-413). SCRIPT_FLAG_* bits in dbscripts.rs match.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: `cargo nextest run -p world-core dbscript` => 0 tests (no dbscript tests exist).
  No golden tests; the interpreter has no test coverage.
