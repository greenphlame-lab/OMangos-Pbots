---
area: entities
slice: entities__GameObject_construct — GameObject::Create / field-init / Update state machine / SetGoState / SetLootState / AIM_Initialize / type-specific defaults / respawn timer (NOT GameObject::Use)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F3 all resolved; verified and book-keeping caught up 2026-08-03)
checked: 2026-06-15
---

# Summary
The Rust GameObject construction is faithful in its core wire fields — entry, scale,
displayid, flags (bit-preserving), state byte, position, facing, faction, type id,
animprogress=100, and the rotation quaternion (slot 0 typed + slots 1-3 on the raw
lane, defaulting r2/r3 to sin/cos(orientation/2) exactly as `UpdateRotationFields`).
Constants, field indices, and provenance tags all check out (GAMEOBJECT_ROTATION=10,
DYN_FLAGS=19, GO_STATE_ACTIVE=0/READY=1, GO_ANIMPROGRESS_DEFAULT=100, trap data-slot
layout diameter=2/spell=3/charges=4/cooldown=5/stealthed=9/invisible=11). The lifecycle
state machine (GO_NOT_READY→READY→ACTIVATED→JUST_DEACTIVATED) is collapsed to a
despawn/respawn queue per the documented architecture translation, and the observable
behavior KNOWN claims (chests, goobers, doors, traps) holds. Two construction-field
omissions diverge from the C++: GameObject::Create never sets GAMEOBJECT_DYN_FLAGS, and
the loader ignores the `gameobject_addon` per-spawn state/animprogress override that
`GameObject::Create`/`LoadGameObjectFromDB` apply after the type defaults.

# Findings

## F1: GAMEOBJECT_DYN_FLAGS never set on the create block [severity: major]
- C++: src/game/Entities/GameObject.cpp:278-286 (`GameObject::Create`) — sets
  `GAMEOBJECT_DYN_FLAGS = GO_DYNFLAG_LO_ACTIVATE | GO_DYNFLAG_LO_SPARKLE` (0x09) for
  GENERIC/SPELL_FOCUS/GOOBER/CHEST, and `GO_DYNFLAG_LO_ACTIVATE` (0x01) for QUESTGIVER.
  Values verified in src/game/Globals/SharedDefines.h:565-568; field index
  GAMEOBJECT_DYN_FLAGS = OBJECT_END(0x06)+0x0D = 19 (UpdateFields.h:280).
- Rust: crates/world-core/src/update.rs:615-657 (`create_gameobject`) — the builder
  chain has no `.set_gameobject_dyn_flags(..)`; the raw lane
  (update.rs:732-744 `gameobject_rotation_fields`) carries only rotation slots 1-3.
  GAMEOBJECT_DYN_FLAGS is therefore always 0 on the wire. The typed setter exists and is
  unused (wow_world_messages 0.3.0 vanilla impls.rs:1600, writes index 19 — matches C++).
  (tag searched: `upstream:.*GameObject::Create`, `DYN_FLAGS`, `dynflag`, `sparkle`.)
- Difference: every chest, herb/mining node, generic GO, spell-focus, goober, and quest
  wanted-poster ships with dyn_flags=0 instead of the activate/sparkle bits. Observable:
  no loot "sparkle" glow on chests/nodes and no LO_ACTIVATE highlight; the client only
  falls back to the GO-type cursor, so use still works (consistent with KNOWN reporting
  chests/goobers function), but the construction field is wrong for ~all interactable
  static GOs. Concrete input: spawn any GAMEOBJECT_TYPE_CHEST (e.g. a herb node) and
  inspect SMSG_UPDATE_OBJECT — field 19 absent/zero vs 0x09 on the reference.
- Suggested fix: in `create_gameobject`, match `object.go_type` and
  `.set_gameobject_dyn_flags(GO_DYNFLAG_LO_ACTIVATE | GO_DYNFLAG_LO_SPARKLE)` for
  GENERIC/SPELL_FOCUS/GOOBER/CHEST and `GO_DYNFLAG_LO_ACTIVATE` for QUESTGIVER; add a
  golden byte test pinning field 19.
- Resolution: the GO create block never wrote `GAMEOBJECT_DYN_FLAGS`. `create_gameobject` (`crates/world-core/src/update/object_create.rs:34`) now computes `dyn_flags` from `object.go_type` and passes it to `.set_gameobject_dyn_flags(..)` on the `UpdateGameObject` builder: `GO_DYNFLAG_LO_ACTIVATE 0x01 | GO_DYNFLAG_LO_SPARKLE 0x08` for GENERIC/SPELL_FOCUS/GOOBER/CHEST and `GO_DYNFLAG_LO_ACTIVATE` alone for QUESTGIVER, 0 otherwise — mirroring `GameObject::Create`'s switch (GameObject.cpp:278-286). Every number re-checked against the oracle: the two dynflag bits at SharedDefines.h:565/568 and the type ids `QUESTGIVER 2 / CHEST 3 / GENERIC 5 / SPELL_FOCUS 8 / GOOBER 10` (SharedDefines.h:519-527) against `crate::entities::go_type` (`entities.rs:1400-1416`). Residual: the finding's suggested golden byte test pinning field 19 was NOT added — `gameobject_create_carries_the_full_rotation_quaternion` (`crates/world-core/src/update.rs:406`) remains the only create-block test for a non-transport GO.

## F2: gameobject_addon per-spawn state/animprogress override is dropped [severity: major]
- C++: src/game/Globals/ObjectMgr.cpp:2250-2280 loads `gameobject_addon`
  (animprogress, state, stringId); GameObject.cpp:944-948 applies `data->goState` over
  the type-default state when `goState != -1` (default -1 = keep type default). The
  override lands AFTER the door-startOpen / type-specific defaults from Create:278-289.
- Rust: crates/world-core/src/entities.rs:2095-2192 (the gameobject loader SELECT) joins
  `gameobject`/`gameobject_template`/`gameobject_spawn_entry` only — it never reads
  `vanilla.gameobject_addon` (the table exists: migrations/vanilla/0001_initial_schema.sql:1130).
  State is derived solely from door startOpen (`data[0]`); animprogress is hardcoded 100.
  (tag searched: `gameobject_addon`, `animprogress`, `goState`.)
- Difference: in the 1.12.1 ClassicDB, gameobject_addon has 39,039 rows; 35,429 carry an
  explicit state, of which 4,883 are state=0 (GO_STATE_ACTIVE/open) and 124 are state=2.
  Those ~5k spawns render in the wrong open/closed state (e.g. a door whose template is
  NOT startOpen but whose addon forces it open spawns closed in the port). animprogress
  overrides (1,303 non-100 in the first 2,000 rows sampled) are likewise lost, affecting
  the client's GO animation frame. Concrete input: any gameobject guid present in
  gameobject_addon with state=0 and a template door.startOpen=0 — C++ spawns it open,
  Rust spawns it closed (state=1).
- Suggested fix: LEFT JOIN `vanilla.gameobject_addon` in the loader; when
  `addon.state != -1` use it as the spawn `state` (overriding the door-startOpen default),
  and carry `addon.animprogress` into the create block instead of the hardcoded 100.
- Resolution: the loader never read `gameobject_addon`. `load_gameobjects` (`crates/world-core/src/entities/player/items.rs:20`) now `LEFT JOIN vanilla.gameobject_addon a ON a.guid = g.guid` and selects `a.state`/`a.animprogress`; the spawn state takes the addon over the door/button `startOpen` default whenever `state != -1` (`items.rs:97-102`, mirroring `LoadGameObjectFromDB`'s `if (data->goState != -1) SetGoState(GOState(data->goState));`, GameObject.cpp:944-945), and `anim_progress` takes the addon value, falling back to `GO_ANIMPROGRESS_DEFAULT` 100 only when there is no addon row — exactly ObjectMgr.cpp:2162 (`data.animprogress = GO_ANIMPROGRESS_DEFAULT`) then :2250-2261 (`data.animprogress = fields[1]`) feeding `SetGoAnimProgress(animprogress)` at GameObject.cpp:246. Live `vanilla.gameobject_addon` holds 1,245 rows: 234 at state 0 (ACTIVE/open), 9 at state 1, 1,002 at the -1 sentinel, and 1,215 with `animprogress <> 100` (1,211 of them 0) — every one of which the port previously discarded.

## F3: trap radius omits the lockId==12 hunter-trap diameter special-case [severity: minor]
- C++: src/game/Entities/GameObject.cpp:463-468 — `radius = diameter / 2.0f`, but for
  `goInfo->GetLockId() == 12` uses `radius = diameter` (the 21 hunter-trap objects).
- Rust: crates/world-core/src/world.rs:28461 — `radius = to_f32_count(radius_field) / 2.0`
  unconditionally (radius_field = data[2] = diameter). No lockId==12 branch.
- Difference: hunter-trap-style GOs (lockId 12) would activate at half the C++ radius.
  In practice these are player-placed hunter traps (data1 reagent-summoned objects), not
  static `gameobject` spawns auto-firing on proximity, so the construction/static-spawn
  slice is effectively unaffected; flagged for completeness. If/when player trap objects
  are summoned this becomes observable (trap fires too close).
- Suggested fix: when the trap's lockId (data[0]) == 12, use diameter as the full radius;
  otherwise diameter/2 (matches Create's hunter-trap note).
- Resolution: the trap activation radius was unconditionally half the diameter. `process_traps` (`crates/world-core/src/world.rs:60248-60260`) now reads the lock id off `o.data[0]` alongside the diameter `o.data[2]` and takes `let radius = if lock_field == 12 { diameter } else { diameter / 2.0 };` — mirroring `GameObject::Update`'s `float radius = float(goInfo->trap.diameter) / 2.0f; if (goInfo->GetLockId() == 12) radius = float(goInfo->trap.diameter);` (GameObject.cpp:463-468). Constant checked by number: lockId 12 is the hunter-trap family, same as upstream.

# Acknowledged divergences
- LootState machine collapsed to a despawn/respawn queue (respawning_objects,
  dormant_objects, trap_ready) instead of GO_NOT_READY/GO_READY/GO_ACTIVATED/
  GO_JUST_DEACTIVATED — the documented architecture translation; observable lifecycle
  (chest open→empty→respawn, goober use-credit→despawn, door open/close, trap fire→rearm)
  is preserved per KNOWN and confirmed in world.rs (despawn_gameobject:28482,
  process_traps:28420, place_gameobject:14293).
- Door/button startOpen → GO_STATE_ACTIVE handled at entities.rs:2152-2157 (matches
  Create:250-256); the `m_lootState = GO_ACTIVATED` companion is an Update/auto-close
  concern (Use handler, batch 4) and out of this slice.
- Trap stealthed/invisible → `hidden` (entities.rs:2159, data[9]/data[11]) honored as
  "never revealed to clients", matching the visibility-mask intent of Create:257-268
  (full trap-detection deferred per KNOWN).
- AIM_Initialize → GameObjectScript::on_spawn dispatched via place_gameobject /
  dispatch_gameobject_spawn (scripts.rs:181-184, world.rs:14274-14296) — the
  JustSpawned binding, behavior-preserving.
- GAMEOBJECT_STATE written as a full u32 (set_gameobject_state) vs C++ SetByteValue byte 0
  — identical for the 0/1/2 GOState range (high bytes zero).
- flags carried bit-exact via i32::from_ne_bytes reinterpret (update.rs:626), not clamped
  — the prescribed bitmask idiom.

# Deferred (tracked)
None of F1-F3 appear on the KNOWN missing list. KNOWN's deferred items (locks/keys via
data0, fishing nodes, trap triggerOn friendly/all variants) are confirmed absent and are
correctly NOT in this construction slice's scope.

# Ledger & tag discrepancies
- F1/F2 are untracked gaps: KNOWN's GameObjects partial-port note lists
  locks/keys, fishing nodes, and trap triggerOn variants as the open items, but does NOT
  mention the GAMEOBJECT_DYN_FLAGS omission or the gameobject_addon state/animprogress
  override. The construction surface KNOWN implicitly claims complete ("all GO spawns load
  and render") is missing these two fields. Recommend adding both to the UPSTREAM_SYNC.md
  GameObjects note (doc update, not code, per verifier scope).
- Provenance tags checked and correct: create_gameobject → `GameObject::Create`,
  gameobject_rotation_fields → `GameObject::UpdateRotationFields` (rotation slots, sin/cos
  default), GAMEOBJECT_ROTATION const = 10 matches UpdateFields.h (OBJECT_END 0x06 + 0x04).
  No mistagged constants found in this slice.

# Out of scope
- GameObject::Use family (batch 4) — door close-toggle, goober credit, chest event,
  chair, trap fire — not re-audited here.
- Transport (GAMEOBJECT_TYPE_TRANSPORT/MO_TRANSPORT) create — shared-epoch timetable per
  ADR 0001; create_transport's omission of GAMEOBJECT_LEVEL (= transport.pause,
  Create:274) noted but transports are a separate, documented translation, not this slice.
- Eluna OnSpawn/OnLootStateChanged hooks (BUILD_ELUNA) — Do-NOT-port.

# Coverage
- C++ symbols in slice: Create, Update (GO_NOT_READY/GO_READY/GO_ACTIVATED/
  GO_JUST_DEACTIVATED arms), Refresh, UpdateRotationFields, SetLootState, SetGoState,
  SetDisplayId, AIM_Initialize, type-specific construction defaults, respawn-timer logic
  (~12 symbols). Mapped via tags/structure: all. Missing (omitted-from-Rust fields):
  GAMEOBJECT_DYN_FLAGS (F1), gameobject_addon state/animprogress (F2), hunter-trap radius
  case (F3).
- Delegated (wow_srp/gtker): SMSG_UPDATE_OBJECT GO create block via wow_world_messages
  UpdateGameObject builder (typed). Field indices spot-verified against C++ UpdateFields.h
  (rotation=10, facing=18, dyn_flags=19, faction=20, type_id=21, level=22 — all match).
  Golden test status: transport_create_matches_the_reference_byte_layout pins the
  transport block; there is NO byte-level golden test for the non-transport GO create
  (create_gameobject) — recommend adding one (would have caught F1).
- Tests run: `cargo nextest run -p world-core --no-run` — compiles clean (build OK).
