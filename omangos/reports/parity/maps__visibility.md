---
area: game/Maps (visibility model)
slice: maps__visibility — isVisibleForInState / IsVisibleForOrDetect, Player::UpdateVisibilityOf, VisibleNotifier diff, stealth detect (CanDetectStealthOf / GetStealthVisibilityDistance), visibility distance, grid cell window, create/out-of-range fan-out
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARTIAL (F1-F6 resolved, F1/F2/F3 re-verified 2026-08-03; F7 newly filed open — the
  stealth-detection floor reads the stealther's combat reach where upstream reads the observer's)
---

# Summary
The broad-phase visibility model is faithful: the Rust 1024² grid, the
`VISIBILITY_CELL_RADIUS = 3` cell window, and the cell-math (`cell_of`) all
reproduce cmangos exactly — I verified the C++ world-coordinate box
`ComputeCellPair(x±100, y±100)` and the Rust `center.±3` box produce
**byte-identical cell ranges** at a range of Menethil-area offsets, and the
membership relation is symmetric in both directions. The stealth state /
strength split (MOD_STEALTH 16 vs MOD_STEALTH_LEVEL 154, commits 36b7eb2 /
481a239) is correct and the constants check out against
`SpellAuraDefines.h`. The divergences are: (1) the visible-set diff marks an
entity "seen" even when its create packet failed to build, with no retry —
the only mechanism that can drop a *non-stealthed* player from another
player's client and the best structural candidate for the Menethil asymmetry
(F1); (2) the precise per-pair distance gate of `isVisibleForInState`
(`IsWithinDistInMap`, 2D) is absent, so Rust over-shows out to the cell-window
corner ~133 yd (F2); (3) the stealth detection distance omits the observer's
`MOD_STEALTH_DETECT` term and the 45-yd player cap (F3); (4–5) the living/dead
and ghost grid-visibility gates of `*::IsVisibleInGridForPlayer` are not
implemented for players/creatures (F4, F5); (6) LoS on stealth detection is
deferred (F6). None of 2–6 can *drop* a living non-stealthed player; they
over-show. See the root-cause note under F1.

# Findings

## F1: visible-set marks an entity "seen" even when its create build failed [severity: major]
- C++: `src/game/Entities/Player.cpp:18105-18113` (`Player::UpdateVisibilityOf`)
  and `:18147-18156` (template form): the entity is inserted into the client
  set (`AddAtClient` / `visibleNow.insert`) **after** the create block is
  built; build cannot silently no-op. On the next relocation pass the entity
  is re-evaluated.
- Rust: `crates/world-core/src/world.rs:34180-34222` (`MapState::refresh`).
  The loop only sends a create `if !previously.contains(&guid) && let
  Some(object) = self.build_create(guid)` — but line 34222 unconditionally
  does `self.visible.insert(observer, near_set)` with the **full** near set,
  including any guid whose `build_create` returned `None` (it logged an error
  and skipped the send at 34289-34342 / `update::create_player`
  `crates/world-core/src/update.rs:230-251` returns `Err` on a bad
  race/class/gender enum or an overflowing field). Because the guid is now in
  `previously`, the `!previously.contains` guard means the create is **never
  retried** while the pair stays in range.
- Difference: a single transient/structural create-build failure for the
  druid (e.g. a field that momentarily overflowed `field(...)`, or an enum the
  builder rejected) permanently desyncs: the hunter's `visible` set contains
  the druid, no create was ever sent, and no future `refresh` retries it until
  the druid leaves and re-enters the hunter's cell window. This is exactly the
  observable shape of the Menethil report — a non-stealthed druid present in
  the world but absent from one specific observer's client, asymmetrically.
- Suggested fix: only insert into the new visible set the guids whose create
  actually sent (and corpses/GOs likewise); build `near_set` from the
  successfully-sent guids rather than from the raw candidate list, so a failed
  build is retried on the next refresh instead of being latched as "seen".
- Resolution: FIXED — exactly the suggested fix. `MapState::refresh` (`crates/world-core/src/world.rs`) now builds `let mut now_visible: HashSet<ObjectGuid> = HashSet::with_capacity(near.len());` and inserts a guid ONLY when the client actually holds a create for it: on `previously.contains(&guid)` (kept, not resent) or after `if let Some(object) = self.build_create(guid, observer) { self.send(observer, object); ...; now_visible.insert(guid); }`. The failed-build arm falls through with the comment "the create-block failed to build — leave the guid out of the client set so the next refresh retries it"; hidden traps `continue` before insertion for the same reason. The store at the end is `self.sim.visible.insert(observer, now_visible)`, not the raw `near` candidate list, so a transient build failure is retried on the next refresh instead of latching as seen. Matches `Player::UpdateVisibilityOf`, which inserts into the client set only after the create block is built. Known consequence, recorded in the ledger row: the destroy loop diffs `previously` against `now_visible`, so a build failure also emits a DESTROY that pass (harmless — the client held no create). No unit test pins this path.

## F2: no precise per-pair distance gate; visibility ends at the cell-window corner, not 100 yd [severity: minor]
- C++: `src/game/Entities/Unit.cpp:8494-8499` (`IsVisibleForOrDetect`) →
  `Object.cpp:1395-1402` (`_IsWithinDist`): after the cell visit, each pair is
  distance-checked against `GetVisibilityDistanceFor` (100 yd default) with
  `is3dDistance = false` (2D; set by `isVisibleForInState`,
  `Unit.cpp:9235-9238`) plus combined combat reach.
- Rust: `crates/world-core/src/world.rs:34166-34222` (`refresh`) /
  `:34247-34265` (`all_near`): membership is the raw 7×7 cell window with **no**
  final distance check (only corpses get a 100-yd check at 34249-34261).
- Difference: two players in diagonally-adjacent corner cells are visible to
  each other out to ~133 yd (7-cell diagonal) instead of cmangos's 100 yd 2D.
  Over-shows; never drops. Concrete: players at cell-corner separation ~110 yd
  on a continent are mutually visible in Rust, invisible in cmangos.
- Suggested fix: after the cell broad-phase, gate each candidate with a 2D
  `dist <= 100.0 + reach_a + reach_b` check mirroring `_IsWithinDist`
  (`is3D=false`), using the target's `GetVisibilityDistance`.
- Resolution: FIXED — a precise per-pair gate now runs after the cell broad-phase. In `MapState::refresh` (`crates/world-core/src/world.rs`) the candidate list is filtered by `let limit = self.visibility_distance_for(guid) + self.unit_bounding_radius(origin) + self.unit_bounding_radius(guid); horizontal_distance(&pos, &target_pos) <= limit`, i.e. 2D (`is3D = false`) against the TARGET's own visibility distance plus both bounding radii — the `WorldObject::_IsWithinDist` form `isVisibleForInState` asks for. `visibility_distance_for` returns the per-object AOI override else `BASE_VISIBILITY_DISTANCE`, verified BY NUMBER against `DEFAULT_VISIBILITY_DISTANCE = VISIBILITY_DISTANCE_NORMAL = 100` (`Entities/ObjectDefines.h:38`). Corpses and dynamic objects fall through the `None` arm because they are already range-checked in `all_near` / the `dynobj.near` scan. The same edit also closes the implicit inverse gap: AOI-override objects sitting OUTSIDE the 7x7 window are folded back into the candidate set before the filter, so a large boss stays visible past ~133 yd. No unit test pins this path.

## F3: stealth detection distance omits MOD_STEALTH_DETECT strength and the 45-yd player cap [severity: minor]
- C++: `src/game/Entities/ObjectVisibility.cpp:157-187`
  (`VisibilityData::GetStealthVisibilityDistance`): `detectionValue = 30 +
  (level-1)*5 + GetStealthDetectionStrength(STEALTH_UNIT) -
  GetStealthStrength(STEALTH_UNIT)`, then `*0.3`, then clamp to
  `MAX_PLAYER_STEALTH_DETECT_RANGE = 45.0` (`Unit.h:1001`) when the target is a
  player, then `max(combatReach, range)`.
- Rust: `crates/world-core/src/world.rs:6607-6613`
  (`stealth_visibility_distance`): `30 + (level-1)*5 - strength`, `*0.3`,
  `max(1.5)`; the `+ detectionStrength` term and the 45-yd player cap are both
  absent. The combat-reach `max` is applied at the call site
  (`world.rs:29873-29874`).
- Difference: an observer carrying a stealth-detection aura (e.g. MOD_STEALTH_DETECT
  17 or the detect half of MOD_STEALTH_LEVEL 154) detects stealthers at the
  same range as one without — detection auras have no effect. Separately, a
  very high-level observer vs a weak stealther could exceed 45 yd in Rust.
- Suggested fix: thread the observer's summed MOD_STEALTH_DETECT / detect
  strength into `stealth_visibility_distance` as a `+ detection` term and clamp
  to 45.0 when the target is a player. (KNOWN flags detection auras as pending.)
- Resolution: FIXED — both missing terms are in `stealth_visibility_distance(observer_level, detect_strength, strength, observer_is_player)` (`crates/world-core/src/world/spell_math.rs`): `let detection = 30 + (i32::from(observer_level) - 1) * 5 + detect_strength - strength;` carries the observer's summed `MOD_STEALTH_DETECT`, and `if observer_is_player && range > MAX_PLAYER_STEALTH_DETECT_RANGE { range = MAX_PLAYER_STEALTH_DETECT_RANGE }` is the player cap, `const MAX_PLAYER_STEALTH_DETECT_RANGE: f32 = 45.0`. Values verified BY NUMBER: `#define MAX_PLAYER_STEALTH_DETECT_RANGE 45.0f` (`Entities/Unit.h:1001`) and `VisibilityData::GetStealthVisibilityDistance` (`ObjectVisibility.cpp:157-187`) — base 30, `+ (level-1)*5`, `+= target->GetVisibilityData().GetStealthDetectionStrength(STEALTH_UNIT)`, `-= GetStealthStrength(STEALTH_UNIT)`, `* 0.3f`. The cap's subject re-verified in the oracle rather than assumed: `m_owner` is the stealthed unit and the `target` argument is the DETECTING observer (it supplies both the level term and the detection strength), so gating the clamp on the observer is correct; the port's `hidden_from` passes `true` soundly because it returns early on `!observer.is_player()`. The creature-side scan sites pass `false`. Separately filed as F7 (not part of this finding): the call site's `.max(self.combat_reach(target))` uses the STEALTHER's reach where the oracle returns `std::max(target->GetCombatReach(), ...)` — the OBSERVER's.

## F4: living/dead grid-visibility gate for player-vs-player not implemented [severity: minor]
- C++: `src/game/Entities/Player.cpp:18014-18045`
  (`Player::IsVisibleInGridForPlayer`), gating `IsVisibleForOrDetect` at
  `Unit.cpp:8471-8475`: a released ghost / corpse-realized dead player
  (`!IsAlive() && m_deathTimer == 0`) is **not** visible to a living observer
  unless grouped/GM/near-corpse, and vice-versa.
- Rust: `crates/world-core/src/world.rs:29846-29878` (`hidden_from`) has no
  alive/dead branch for player targets; only the spirit-service creature
  branch (29854-29861) handles a dead-state case.
- Difference: a released-ghost druid is visible to a living hunter in Rust but
  hidden in cmangos (over-shows). NB this is the *opposite* direction from the
  Menethil report, so it is not the bug's cause — but if the Menethil druid was
  in fact a ghost, the correct cmangos behavior would be to hide it, and Rust
  shows it; that is its own (lesser) divergence.
- Suggested fix: port the alive/`m_deathTimer`/group/near-corpse gate into
  `hidden_from` for player targets.
- Resolution: FIXED as part of the `hidden_from` rewrite. `hidden_from` now mirrors
  `Unit::IsVisibleForOrDetect`'s order: the GM early-out hoisted to the top (the reference states it
  three times — once per `IsVisibleInGridForPlayer` override and once in `IsVisibleForOrDetect`), then
  a new `visible_in_grid_for_player` porting BOTH overrides, then the existing arms.
  Two new helpers: `invisible_for_alive`, porting `Unit::isInvisibleForAlive` (`UNIT_AURAFLAG_ALIVE_INVISIBLE
  || isSpiritService()`) and replacing the ad-hoc spirit-service early-return; and
  `creature_corpse_expired`. Constants by number: `PLAYER_FLAGS_GHOST` 0x10,
  `UNIT_NPC_FLAG_SPIRITHEALER|SPIRITGUIDE` 0x20|0x40 = 96, and — the one that mattered —
  `CreatureTypeFlags::VISIBLE_TO_GHOSTS` is **0x00000002** (`CreatureDefines.h:285`), NOT
  `CreatureStaticFlags::VISIBLE_TO_GHOSTS` 0x00200000 at `:50`, which is a different enum with a
  colliding name.
  All four findings are branches of one function and landed as one edit; splitting them would have
  been four conflicting rewrites.
- Live-DB check of the ghost-visible set: 49 templates carry `creaturetypeflags & 2`; spawned ones are
  85 Spirit Healers, 16 Alliance + 16 Horde Spirit Guides, and 8 scripted NPCs. Every real graveyard
  NPC has the flag, so a ghost still sees its healer — verified rather than assumed, because this is
  the surface behind the project's prior graveyard death-loop incident.
- Two behaviour deltas named rather than discovered later: a dead-but-UNRELEASED player now sees spirit
  healers (upstream skips `isInvisibleForAlive` when `IsAlive()` is false, and the creature grid gate
  passes on `!ghost`) where the old code hid them; and a living GM now sees them, matching
  `Creature::IsVisibleInGridForPlayer`'s GM-true-at-the-top.
- `IsCorpseExpired` translation, stated honestly: the port removes decayed bodies at the top of
  `process_respawns`, and `corpse.decay` deliberately holds NO entry for spawn-group/pool corpses,
  which linger until the group re-selects. "Expired" is therefore defined as "a scheduled decay
  deadline that has passed"; a body with no deadline is not expired. Reading a missing entry as
  expired would have made every group and pool corpse vanish instantly — a worse divergence than the
  one being fixed. Documented on the helper.
- Bot hazard, verified concretely because this was the flagged risk: `hidden_from` has exactly ONE
  caller, `MapState::refresh` (the client visible-set diff), and `sim.visible` is touched in six
  places all inside that diff or its teardown. Grepping the entire playerbot stack plus `bot_ops.rs`,
  `bot_decide.rs`, `bot_travel_exec.rs`, `bot_mirror.rs` and `map_data_reads.rs` for `hidden_from` /
  `sim.visible` returns ZERO hits. Corpse-run perception goes `bot_use_spirit_healer` ->
  `bot_nearest_npc_with_flag` -> `Map::entities_near`, and never through `hidden_from`. A ghost bot's
  world cannot "empty" — bots have no client. No graveyard-loop risk on any of the four branches.
- Operational note: release and resurrect now cause a create/destroy burst. Every transition was
  checked to refresh both sides — `repop` ends in `teleport_player`/`TeleportFar`, and all four
  resurrect paths call `world.refresh`. No path leaves a resurrected player with an empty world.
- Evidence: `the_living_and_the_dead_do_not_see_each_other_across_the_grid_gate`, seen RED ("a living
  player must not see a released ghost"). `a_group_mate_sees_its_dead_party_members` passed unfixed —
  it is a GUARD for the group exception, not a red, and is labelled as such rather than counted.

## F5: dead-creature / ghost creature grid-visibility gate not implemented [severity: minor]
- C++: `src/game/Entities/Creature.cpp:2152-2185`
  (`Creature::IsVisibleInGridForPlayer`): a living observer sees a creature iff
  `IsAlive() || !IsCorpseExpired()`; a ghost observer sees only
  `CreatureTypeFlags::VISIBLE_TO_GHOSTS` creatures (plus near-corpse case).
- Rust: `crates/world-core/src/world.rs:29854-29861` implements only the
  spirit-service (`SPIRIT_SERVICE_FLAGS`) ghost-only case; there is no
  expired-corpse gate and no general `VISIBLE_TO_GHOSTS` handling.
- Difference: an expired creature corpse / despawning body can remain visible
  in Rust; non-spirit `VISIBLE_TO_GHOSTS` creatures are not specially shown to
  ghosts. Over-shows / mild mis-show; not the Menethil cause.
- Suggested fix: gate creature targets in `hidden_from` on alive/expired-corpse
  for living observers and on `VISIBLE_TO_GHOSTS` for ghost observers.
- Resolution: FIXED as part of the `hidden_from` rewrite. `hidden_from` now mirrors
  `Unit::IsVisibleForOrDetect`'s order: the GM early-out hoisted to the top (the reference states it
  three times — once per `IsVisibleInGridForPlayer` override and once in `IsVisibleForOrDetect`), then
  a new `visible_in_grid_for_player` porting BOTH overrides, then the existing arms.
  Two new helpers: `invisible_for_alive`, porting `Unit::isInvisibleForAlive` (`UNIT_AURAFLAG_ALIVE_INVISIBLE
  || isSpiritService()`) and replacing the ad-hoc spirit-service early-return; and
  `creature_corpse_expired`. Constants by number: `PLAYER_FLAGS_GHOST` 0x10,
  `UNIT_NPC_FLAG_SPIRITHEALER|SPIRITGUIDE` 0x20|0x40 = 96, and — the one that mattered —
  `CreatureTypeFlags::VISIBLE_TO_GHOSTS` is **0x00000002** (`CreatureDefines.h:285`), NOT
  `CreatureStaticFlags::VISIBLE_TO_GHOSTS` 0x00200000 at `:50`, which is a different enum with a
  colliding name.
  All four findings are branches of one function and landed as one edit; splitting them would have
  been four conflicting rewrites.
- Live-DB check of the ghost-visible set: 49 templates carry `creaturetypeflags & 2`; spawned ones are
  85 Spirit Healers, 16 Alliance + 16 Horde Spirit Guides, and 8 scripted NPCs. Every real graveyard
  NPC has the flag, so a ghost still sees its healer — verified rather than assumed, because this is
  the surface behind the project's prior graveyard death-loop incident.
- Two behaviour deltas named rather than discovered later: a dead-but-UNRELEASED player now sees spirit
  healers (upstream skips `isInvisibleForAlive` when `IsAlive()` is false, and the creature grid gate
  passes on `!ghost`) where the old code hid them; and a living GM now sees them, matching
  `Creature::IsVisibleInGridForPlayer`'s GM-true-at-the-top.
- `IsCorpseExpired` translation, stated honestly: the port removes decayed bodies at the top of
  `process_respawns`, and `corpse.decay` deliberately holds NO entry for spawn-group/pool corpses,
  which linger until the group re-selects. "Expired" is therefore defined as "a scheduled decay
  deadline that has passed"; a body with no deadline is not expired. Reading a missing entry as
  expired would have made every group and pool corpse vanish instantly — a worse divergence than the
  one being fixed. Documented on the helper.
- Bot hazard, verified concretely because this was the flagged risk: `hidden_from` has exactly ONE
  caller, `MapState::refresh` (the client visible-set diff), and `sim.visible` is touched in six
  places all inside that diff or its teardown. Grepping the entire playerbot stack plus `bot_ops.rs`,
  `bot_decide.rs`, `bot_travel_exec.rs`, `bot_mirror.rs` and `map_data_reads.rs` for `hidden_from` /
  `sim.visible` returns ZERO hits. Corpse-run perception goes `bot_use_spirit_healer` ->
  `bot_nearest_npc_with_flag` -> `Map::entities_near`, and never through `hidden_from`. A ghost bot's
  world cannot "empty" — bots have no client. No graveyard-loop risk on any of the four branches.
- Operational note: release and resurrect now cause a create/destroy burst. Every transition was
  checked to refresh both sides — `repop` ends in `teleport_player`/`TeleportFar`, and all four
  resurrect paths call `world.refresh`. No path leaves a resurrected player with an empty world.
- Evidence: `a_ghost_only_sees_ghost_flagged_creatures_and_those_beside_its_corpse` and
  `an_expired_creature_corpse_is_hidden_from_the_living`, both seen RED.

## F6: stealth detection ignores line-of-sight [severity: minor]
- C++: `src/game/Entities/Unit.cpp:8607-8610`: stealth detection requires
  `IsWithinLOS(ox, oy, oz)` after the distance/arc pass.
- Rust: `crates/world-core/src/world.rs:29867-29877` checks arc + distance
  only; the doc comment explicitly notes "LoS and detection auras are not yet
  folded in."
- Difference: a stealther around a corner within detection range is revealed in
  Rust, hidden in cmangos. Only affects stealthers; cannot drop a non-stealthed
  player.
- Suggested fix: add a LoS check (deferred per KNOWN's stealth scope).
- Status 2026-08-02: the CODE HAS LANDED — the stealth arm gained
  `&& self.within_los_loaded(observer, target)` as its LAST conjunct, matching `Unit.cpp:8607-8610`'s
  ordering so the raycast runs only after the cheap arc and distance rejections. Premise confirmed;
  the previous doc comment even admitted "LoS is not yet folded in".
  **This finding stays OPEN because it has no red-then-green transcript, and none is achievable
  today.** `TestMap` builds with `nav: None`, and `within_los_loaded` fails open when nav is absent
  (documented ADR 0005 behaviour), so the LoS branch is literally indistinguishable in the harness —
  a test written now would pass against unfixed code, which is the exact trap
  `movement__RandomWaypointFleeHome#F6` fell into earlier today with `Dbc::empty()`.
  Closing it needs a navmesh fixture in `crates/world-core/src/world/harness.rs`. Added to the harness
  gap list in `HANDOFF.md`. Not closing on the fix alone: FAIL-first is the rule that has caught the
  regressions this campaign exists to prevent, and it does not get suspended when it is inconvenient.
- Status 2026-08-02, second attempt: still OPEN, and the blocker is now precisely located — **it is not
  `harness.rs`.** `nav::NavMap` has no constructor a test can reach: `NavMap::load` spawns a background
  builder thread and reads `data/nav` artifacts off disk, and the only other path is `load_all`. The
  occluder itself lives in `Resident { data: TileData { bvh: Option<Arc<CollisionBvh>>, .. } }`, all
  private to `crates/nav/src/backend_rust.rs`.
  What it would take: a test constructor on `NavMap` — `NavMap::from_tiles(map_name, [(tile_key,
  CollisionBvh)])` — plus a way to build a `CollisionBvh` from a handful of triangles (one wall quad is
  enough), then `TestMap::with_nav(...)`. That is `crates/nav/src/backend_rust.rs` + `crates/nav/src/lib.rs`.
  Once it exists the test is ~20 lines: stealther and observer 10 yd apart with a wall between, assert
  not detected; remove the wall, assert detected.
  The conjunct itself landed earlier and matches `Unit.cpp:8607-8610`.

- Status 2026-08-02, third attempt: **the red is now obtainable and was seen.** The blocker named in
  the previous status is removed: `crates/nav/src/backend_rust.rs` gained
  `NavMap::from_occluders(map_name, &[[NavPoint; 3]])` — a `pub` fixture constructor that files each
  triangle (tagged `TriTag::WMO`, the only class that occludes) into every ADT tile one of its
  vertices falls in, builds a `CollisionBvh::from_data` per tile, spawns no builder thread and marks
  the map fully loaded so nothing can evict the fixture. `crates/world-core/src/world/harness.rs`
  exposes it as `TestMap::with_los_occluders(&[[(f32, f32, f32); 3]])`; the module-level "what is
  deliberately absent" note was corrected to say so.
  Two tests: `nav backend_rust::tests::an_occluder_fixture_blocks_line_of_sight_where_an_empty_one_does_not`
  pins the seam itself (a `from_occluders` map that failed open would make everything built on it
  green either way), and `world-core world::tests::a_wall_keeps_a_stealther_hidden_from_an_observer_that_would_otherwise_detect_it`
  pins the conjunct: a level-1 observer (detect range 30 * 0.3 = 9 yd) facing a stealther 6 yd away
  detects it with nothing in the way, and does NOT detect it through a wall quad at x = 3 spanning
  the eye-height (z + 2) segment.
  RED, verbatim, with the `&& self.within_los_loaded(observer, target)` conjunct deleted:
  ```
  thread 'world::tests::a_wall_keeps_a_stealther_hidden_from_an_observer_that_would_otherwise_detect_it'
  panicked at crates/world-core/src/world.rs:72458:9:
  a stealther behind a wall is not detected, however close and however well faced
  ```
  GREEN with the conjunct restored. No production behaviour changed by this pass — the conjunct had
  already landed and matches `Unit.cpp:8607-8610`; what landed here is the seam that can tell it
  apart from its absence.
- Resolution: FIXED and now PINNED — the conjunct had landed earlier; this closes it by removing the
  blocker rather than reporting it a third time.
  `NavMap::from_occluders(map_name, &[[NavPoint; 3]])` (`crates/nav/src/backend_rust.rs`) files each
  triangle — tagged `TriTag::WMO`, the only class that occludes LoS — into every ADT tile a vertex falls
  in, builds `CollisionBvh::from_data` per tile, spawns NO builder thread, and sets `all_loaded` so
  nothing evicts the fixture. Exposed as `TestMap::with_los_occluders(...)`.
  TWO tests, deliberately: one pins the SEAM itself, because a fail-open `from_occluders` would make
  everything built on it vacuous — the same trap `Dbc::empty()` and the default `NpcStore` set earlier
  today. The other pins the conjunct.
  RED (conjunct deleted): `a stealther behind a wall is not detected, however close and however well
  faced`.

## F7: stealth-detection floor uses the stealther's combat reach, not the observer's [severity: minor]
- C++: `VisibilityData::GetStealthVisibilityDistance` (`src/game/Entities/ObjectVisibility.cpp:157-187`)
  ends in `return std::max(target->GetCombatReach(), visibilityRange);`. Throughout that function
  `m_owner` is the STEALTHED unit and the `target` argument is the DETECTING observer — it is `target`
  that supplies the level term (`target->GetLevelForTarget(...)`) and the detection strength
  (`target->GetVisibilityData().GetStealthDetectionStrength(STEALTH_UNIT)`), while the stealth strength
  comes from `this->GetStealthStrength(...)`. So the floor is the OBSERVER's combat reach.
- Rust: `crates/world-core/src/world.rs` `hidden_from` computes
  `let range = stealth_visibility_distance(self.unit_level(observer), detect, strength, true)
  .max(self.combat_reach(target));` — `target` here is the stealthed unit, i.e. the wrong side of the
  pair. (The helper `stealth_visibility_distance` in `crates/world-core/src/world/spell_math.rs`
  additionally floors at its own `const MELEE_REACH: f32 = 1.5`, the player value, which masks the
  difference whenever the stealther's reach is <= 1.5.)
- Difference: only observable when the two sides have different combat reaches. `hidden_from` returns
  early on `!observer.is_player()`, so the observer is always a player (reach 1.5) and the divergence
  needs a stealthed CREATURE whose `creature_template.combat_reach` exceeds 1.5: the port then floors
  detection at that larger reach where vanilla floors at 1.5. Both are 1.5 for a player-vs-player pair,
  which is the overwhelmingly common case — hence minor. Direction is over-showing (detects a large
  stealthed creature from marginally farther), never dropping.
- Suggested fix: pass the observer's reach — `.max(self.combat_reach(observer))` at the `hidden_from`
  call site — and drop the helper's internal `MELEE_REACH` floor so the single upstream `std::max` is
  expressed once, at the call site, on the correct unit.
- Provenance: surfaced while verifying F3's resolution (2026-08-03); the F3 ledger row had already
  flagged it as "SEPARATE (new, not part of F3)" but it was never filed. F3's own claims (the
  `MOD_STEALTH_DETECT` term and the 45-yd player cap) are correct and resolved.
- Resolution: fixed. The stealth-detection floor now uses the **observer's** combat reach.
  `Unit.cpp:8601` calls `GetVisibilityData().GetStealthVisibilityDistance(u, …)` on the stealther, so
  `target` IS the observer `u`, and `:186`'s `std::max(target->GetCombatReach(), visibilityRange)`
  floors on the observer.
- **This finding's suggested fix would have been wrong.** It proposed dropping the helper's
  `MELEE_REACH` and doing the `max` at the call site — but two other callers have CREATURE observers
  (the aggro scan at `world.rs:1453` and the stealth-alert scan at `:45549`, upstream
  `UnitAI::CanTriggerStealthAlert`), so that would have removed their `std::max` entirely.
  Parameterised instead: `stealth_visibility_distance(..., observer_combat_reach)`, with all three
  call sites passing the observer's reach.
- Divergence window is `1.5 <= range < reach`. Measured: **2,950 of 10,534** `creature_model_info`
  rows have `combat_reach > 1.5` (max 100.0), and **22,843 of 66,436** `creature` spawns resolve to
  one.
- RED: *"the floor is the player observer's 1.5-yard reach, so 5 yards is out of detection"*.

# Acknowledged divergences
- Idiom translations confirmed fine: manager singleton → map-owned `MapState`
  with channels (ADR 0001); `m_clientGUIDs` → `visible: HashMap<ObjectGuid,
  HashSet<ObjectGuid>>`; `SendCreateUpdateToPlayer` / `BuildOutOfRangeUpdate`
  → `build_create` + `destroy(SMSG_DESTROY_OBJECT)`; relocation-driven
  visibility (no per-tick global re-scan) matches cmangos — `Map::Update`
  runs `ObjectUpdater`, not the visibility notifier, per tick; visibility is
  driven by `Map::UpdateObjectVisibility` on relocation, mirrored by the Rust
  `refresh` calls in `enter` / `move_player` / `teleport_player` (verified
  symmetric: both mover and every nearby observer are refreshed).
- Stealth state vs strength split (MOD_STEALTH 16 = state, MOD_STEALTH_LEVEL
  154 = strength only): faithful (`is_stealth_state_of` /
  `stealth_strength_of`, world.rs:35229-35254); commits 36b7eb2 / 481a239
  confirmed correct against `Aura::HandleModStealth` / `HandleModStealthLevel`.
- Front-arc gate (`has_in_arc`, π) matches `isInFrontInMap`'s default π arc.
- Transports map-wide rather than range-diffed: documented architecture (KNOWN);
  verified `send_transports_to` runs before the grid creates in `enter`.

# Deferred (tracked)
KNOWN scopes stealth detection as recently/partially added with "detection
auras" and LoS pending — F3 (detection-aura strength term) and F6 (LoS) fall
under that note and are tracked, not new gaps. KNOWN's "no instances/transports
in range visibility" covers the transport handling. The alive/dead grid gates
(F4, F5) are **not** mentioned in KNOWN; see Ledger discrepancies.

# Ledger & tag discrepancies
- KNOWN ("per-player visible-set diffing (players, creatures, corpses)") makes
  no mention of the living/dead and ghost grid-visibility gates
  (`*::IsVisibleInGridForPlayer`); F4/F5 are therefore **untracked gaps** for a
  partial row whose implemented surface claims player/creature/corpse diffing.
  Recommend the ledger note list the alive/dead + ghost gate as a named missing
  item.
- No provenance-tag value errors found in this slice: MOD_STEALTH=16,
  MOD_STEALTH_LEVEL=154 verified against `SpellAuraDefines.h:111,289`;
  `DEFAULT_VISIBILITY_DISTANCE`=100 and the grid constants
  (`SIZE_OF_GRIDS`, `MAX_NUMBER_OF_CELLS`, `CENTER_GRID_CELL_ID`=512) verified
  against `ObjectDefines.h` / `GridDefines.h`. `MAX_PLAYER_STEALTH_DETECT_RANGE`
  (45.0) and the `*0.3` / base-30 / 5-per-level stealth coefficients all match.
- `world.rs:34466` comment cites `DEFAULT_VISIBILITY_DISTANCE` for the chair
  fallback (100.0) — correct value, correct use.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in
this slice). The C++ `#ifdef ENABLE_PLAYERBOTS` branches in `Map::Update`
(Map.cpp:1012-1031, 1041-1052, 1069-1078) and `UpdateObjectVisibility`
(Map.cpp:1469-1471) are PlayerBot-only and correctly absent from the port.

# Coverage
- C++ symbols in slice: 9 core
  (`Unit::IsVisibleForOrDetect`, `Unit::isVisibleForInState`,
  `Player::UpdateVisibilityOf` (2 overloads), `Player::IsVisibleInGridForPlayer`,
  `Creature::IsVisibleInGridForPlayer`, `VisibilityData::GetStealthVisibilityDistance`,
  `Cell::CalculateCellArea`/`Cell::Visit`, `MaNGOS::VisibleNotifier::Visit`,
  `WorldObject::_IsWithinDist`). Mapped via tags/structure: all 9 located
  (provenance tags are sparse in world.rs around visibility; located by the
  upstream-symbol comments on `hidden_from`, `stealth_visibility_distance`, and
  the grid module header). Missing in Rust: the per-pair distance gate (F2),
  detection-strength term + 45-yd cap (F3), `IsVisibleInGridForPlayer` gates
  (F4/F5), LoS (F6).
- Delegated (wow_srp/gtker): none — visibility is hand-written world-core +
  raw `SMSG_DESTROY_OBJECT` / raw create lane; no golden test required for
  this slice's logic (the create wire layouts belong to the update slice).
- Cell-math equivalence cross-checked numerically (C++ world-box vs Rust
  center±3): identical at all tested Menethil-area offsets.
- Tests run: `cargo nextest run -p world-core --no-run` → builds clean
  (Finished test profile, 0 failures to compile). Existing stealth unit tests
  (`stealth_*`, world.rs:36351-36430) pin the strength/state split and the
  detection-distance curve and are consistent with F3's noted omissions
  (they do not exercise a MOD_STEALTH_DETECT observer).
