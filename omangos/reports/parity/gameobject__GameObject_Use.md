---
area: gameobject
slice: GameObject::Use dispatch + UseDoorOrButton/SwitchDoorOrButton, chest/goober/chair/trap/spell-focus, TriggerLinkedGameObject, lock/quest gating
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (1 maj / 5 min — all resolved)
checked: 2026-06-14
fixed: 2026-06-15
---

# Summary
The implemented Use surface is mostly faithful: data-field indices (door autoCloseTime
`data[2]`, trap diameter/spell/charges/cooldown `data[2/3/4/5]`, goober eventId `data[2]`,
chest lootId `data[1]`, chair slots/height `data[0/1]`) all match the upstream struct
layouts byte-for-byte, the chair slot geometry is a line-for-line port of
`GetClosestChairSlotPosition`, the trap radius is `diameter/2`, the per-trap cooldown
fallback (4s) and charge-despawn match, and the linked-trap nearest-search / victim-carries-
the-cast semantics match `TriggerLinkedGameObject`. The documented simplifications (goober
despawns instead of activate+autoclose; locks/keys, fishing skill, trap triggerOn variants
deferred) are present and on the KNOWN list. One real behavioral divergence stands out: the
door/button toggle guards on the wrong state and only handles the open direction, so a
start-open door cannot be closed by use — contradicting the KNOWN "start-open state
honoured" claim for the activation path. Several minor gaps: SPELL_FOCUS and GOOBER linked
traps never fire, the chest looted-event (`chest.eventId`) is not started, and the guid-based
GO dbscript is fired for every type instead of only DOOR/BUTTON/GOOBER.

# Findings

## F1: Door/button use cannot close a start-open door (wrong toggle guard) [severity: major]
- C++: src/game/Entities/GameObject.cpp:1392-1417 (`UseDoorOrButton` / `SwitchDoorOrButton`),
  reached from `Use` DOOR (1460) and BUTTON (1481). `UseDoorOrButton` guards on the **loot
  state** (`if (m_lootState != GO_READY) return;`), then `SwitchDoorOrButton(true)` toggles
  the **go state** in either direction: `GO_STATE_READY -> GO_STATE_ACTIVE`, else
  `-> GO_STATE_READY`. A door spawned open (`door.startOpen`, go state `GO_STATE_ACTIVE`)
  therefore **closes** when used.
- Rust: crates/world-core/src/world.rs:25789-25804 (`use_door_or_button`). Guards on the
  **visible go state** (`if object.state != GO_STATE_READY { return; }`) and only ever sets
  `state = GO_STATE_ACTIVE`. There is no "if open -> close" branch.
- Difference: a start-open door/button (spawned in `GO_STATE_ACTIVE`) is inert on use in the
  Rust port — the early return fires and nothing happens. Upstream toggles it closed and
  schedules the auto-close back to open. Concrete case: any door whose `door.startOpen != 0`
  (the port already spawns these in `GO_STATE_ACTIVE`, entities.rs:1983). The KNOWN note
  claims "start-open state honoured" for `UseDoorOrButton`; the spawn honours it but the
  use-toggle does not. Secondary consequence: `reset_door_or_button` (25809) also forces
  `GO_STATE_READY` unconditionally, which would close a start-open door rather than return it
  to its open default — masked today only because the use path can never activate it.
- Suggested fix: guard on the loot/activation tracking (the `door_resets` membership or an
  equivalent activated flag), not on `state`, and toggle `state` to the opposite of its
  current value in both `use_door_or_button` and `reset_door_or_button` (restore to the
  start-open default on reset).
- Resolution: `use_door_or_button` now guards on `door_resets` membership (the activation
  state, mirroring `m_lootState != GO_READY`) and toggles the visible state in both directions
  via the new `toggled_door_state` helper; `reset_door_or_button` toggles a second time
  (`SwitchDoorOrButton(false)`), restoring a start-open door to `GO_STATE_ACTIVE` instead of
  forcing `GO_STATE_READY`. crates/world-core/src/world.rs `use_door_or_button` /
  `reset_door_or_button` / `toggled_door_state`. Unit tests:
  `door_use_toggle_closes_a_start_open_door`, `door_reset_restores_a_start_open_door_to_open`.

## F2: SPELL_FOCUS and GOOBER linked traps never fire [severity: minor]
- C++: GameObject.cpp:1593 (SPELL_FOCUS `TriggerLinkedGameObject(user)`), 1606 (GOOBER
  `TriggerLinkedGameObject(user)`); linked entry from `GetLinkedGameObjectEntry`
  (GameObject.h:468): SPELL_FOCUS `spellFocus.linkedTrapId` = `data[2]`, GOOBER
  `goober.linkedTrapId` = `data[12]`.
- Rust: crates/world-core/src/world.rs:25696-25700. `linked_trap` is computed only for
  BUTTON (`data[3]`) and CHEST (`data[7]`); the early `trigger_linked_trap` call therefore
  passes 0 for SPELL_FOCUS and GOOBER, and neither has its own match arm (GOOBER despawns;
  SPELL_FOCUS falls through to `_ => {}`).
- Difference: a spell-focus or goober object wired to a guardian trap (`linkedTrapId`) does
  not fire the trap on use. BUTTON/CHEST linked traps work.
- Suggested fix: extend the `linked_trap` match to `SPELL_FOCUS => data[2]` and
  `GOOBER => data[12]`.
- Resolution: the `linked_trap` match in `gameobject_use` now adds
  `SPELL_FOCUS => object.data[2]` and `GOOBER => object.data[12]`, so both fire
  `trigger_linked_trap` on use. crates/world-core/src/world.rs `gameobject_use`.

## F3: Chest looted-event (chest.eventId) is never started [severity: minor]
- C++: GameObject.cpp:1514-1518 (CHEST). When `chest.eventId > 0`
  (`data[6]`) the chest fires `StartEvents_Event(..., chest.eventId, user, this)` on open.
- Rust: crates/world-core/src/world.rs:25746-25748 / 27245 (`open_chest_loot`). Only opens the
  loot window; `data[6]` is never read and no event/dbscript is started for chests.
- Difference: chests that drive a scripted event on opening (e.g. event-spawning chests) do
  not trigger it. Compare the goober arm (25751-25768), which correctly fires its
  `eventId` (`data[2]`).
- Suggested fix: in the CHEST arm, read `data[6]` and `start_dbscript(ScriptKind::Event, ...)`
  as the goober arm does (mind upstream's TODO that it may belong on loot release).
- Resolution: the CHEST arm now reads `data[6]` and starts a `ScriptKind::Event` dbscript
  before opening the loot window, mirroring the goober event path.
  crates/world-core/src/world.rs `gameobject_use` (CHEST arm).

## F4: Guid-based GO dbscript fired for every type, not just DOOR/BUTTON/GOOBER [severity: minor]
- C++: GameObject.cpp:1448 fires `SCRIPT_TYPE_GAMEOBJECT_TEMPLATE` (entry) once up front, but
  `SCRIPT_TYPE_GAMEOBJECT` (db guid) is started per-type only inside DOOR (1464), BUTTON
  (1487) and GOOBER (1661), each gated on `!scriptReturnValue`.
- Rust: crates/world-core/src/world.rs:25718-25731. Both `ScriptKind::GoUse` (guid) and
  `ScriptKind::GoTemplateUse` (entry) are started unconditionally for every GO type before
  the dispatch.
- Difference: for QUESTGIVER/CHEST/CHAIR/TRAP/SPELL_FOCUS/etc. the Rust port runs a guid-based
  GO dbscript that upstream never runs for those types; and it is not suppressed when the
  native script handler "consumed" the use (no `scriptReturnValue` gate). Observable only when
  such a guid-keyed script row exists for a non-door/button/goober GO.
- Suggested fix: move the `GoUse` (guid) start into the DOOR/BUTTON/GOOBER arms and gate it on
  the native-handler return, matching the per-type placement; keep `GoTemplateUse` up front.
- Resolution: `gameobject_use` now computes `script_consumed = dispatch_go_use_script(...)`
  first, gates the up-front `GoTemplateUse` on `!script_consumed` (upstream gates the template
  too, GameObject.cpp:1447), and starts the guid-keyed `GoUse` only inside the DOOR/BUTTON and
  GOOBER arms, each gated on `!script_consumed`. crates/world-core/src/world.rs `gameobject_use`
  + `use_goober`.

## F5: Goober quest-use credit applied to all GO types and player-only (no group) [severity: minor]
- C++: GameObject.cpp:1656 (GOOBER) `player->RewardPlayerAndGroupAtCast(this)`, gated by the
  `goober.questId`/status `break` at 1649-1654, and credits the whole group
  (Player.cpp:18997 `RewardPlayerAndGroupAtCast` -> `CastedCreatureOrGO` for each member).
- Rust: crates/world-core/src/world.rs:25708-25715. `quest_credit(-entry)` is applied to the
  using player for **every** GO type, unconditionally, and only to the single player (no group
  fan-out).
- Difference: (a) non-goober GO types that happen to be quest objectives get use-credit they
  would not get upstream via this path; (b) group members standing by are not credited for a
  goober use. In practice GO use-credit objectives target goobers, so the common case works,
  but the breadth and the missing group credit diverge.
- Suggested fix: scope the use-credit to the GOOBER arm (respecting the questId/status gate)
  and fan it out to the group, mirroring `RewardPlayerAndGroupAtCast`.
- Resolution: the unconditional up-front `quest_credit` is removed; the new `use_goober` helper
  applies credit via `group_event_credit` (the existing `RewardPlayerAndGroupAtEventCredit`
  fan-out, group-wide at reward distance, ghost-excluded), gated by `goober.questId` (data1):
  credit is skipped when the quest exists and the player's status is not INCOMPLETE
  (`break` at GameObject.cpp:1653). `RewardPlayerAndGroupAtCast(this)` passes spellid 0, i.e. a
  plain GO objective credit (cast_spell 0), which `group_event_credit` matches.
  crates/world-core/src/world.rs `use_goober`.

## F6: Chair slot tie-break and unbounded fallback distance [severity: minor]
- C++: GameObject.cpp:2552-2569 (`GetClosestChairSlotPosition`). Seeds `lowestDist =
  DEFAULT_VISIBILITY_DISTANCE`, default seat = GO center, and selects with `<=` (on a tie the
  **later/last** slot wins; slots beyond visibility distance are rejected -> GO center).
- Rust: crates/world-core/src/world.rs:25881-25898. Seeds `best = f32::MAX`, default seat = GO
  center, selects with `<` (on a tie the **earlier** slot wins; no visibility cap, so the
  nearest slot is always chosen regardless of distance).
- Difference: different slot chosen only on an exact distance tie (earlier vs later), and a
  user farther than `DEFAULT_VISIBILITY_DISTANCE` from every slot is snapped to a slot rather
  than the GO center. Both edge cases are immaterial in practice (the player is adjacent when
  using a chair), but it is a literal behavioral deviation.
- Suggested fix: use `<=` and cap the initial threshold at the visibility distance to match
  upstream exactly.
- Resolution: chair selection is extracted into the pure `closest_chair_slot` helper, which
  seeds `best = 100.0` (`DEFAULT_VISIBILITY_DISTANCE`, compared against the squared distance as
  upstream does — `DIST_CALC_NONE` returns the squared distance) and selects with `<=` so a
  later slot wins a tie and an out-of-range user falls back to the chair centre.
  crates/world-core/src/world.rs `closest_chair_slot` / `sit_on_chair`. Unit tests:
  `chair_slot_tie_break_prefers_the_later_slot`, `chair_slot_falls_back_to_centre_beyond_visibility`.

# Acknowledged divergences
- Goober despawns immediately rather than activate (GO_FLAG_IN_USE + GO_STATE_ACTIVE) and
  auto-close after `goober.autoCloseTime`, and does not cast `goober.spellId`, show
  `goober.pageId`/`gossipID`, or honour the consumable-185871 1s special case. KNOWN: "goobers
  grant use credit and despawn." Confirmed present (world.rs:25749-25770); documented
  simplification.
- Door/button auto-close after `data[2] / 0x10000` seconds (matches `GetAutoCloseTime`),
  GO_FLAG_IN_USE set, state flip + broadcast. RETRACTED (2026-07-02, DUNGEON_AUDIT_brd BRD-1 /
  DUNGEON_AUDIT_mid MID-1): this entry previously acknowledged a `.max(1)` clamp on the restore
  time as "behaviorally near-identical", claiming a C++ 0 restore "resets on the next update
  tick" — wrong. The C++ `GO_ACTIVATED` reset (GameObject.cpp:544) is gated on
  `GetAutoCloseTime() != 0`, so an autoCloseTime-0 door latches in its toggled state forever;
  the clamp re-sealed every scripted progression door ~1s after opening. Fixed: the clamp is
  gone — `door_auto_close` returns `None` for `data2/0x10000 == 0` and such doors push a
  never-due latch entry into `door_resets` (world.rs `use_door_or_button` / `door_auto_close` /
  `due_door_resets`).
- Standing traps fire on hostile players within `diameter/2` yards with the per-trap cooldown,
  charge-limited traps despawn when spent, default trigger is "unfriendly" only
  (world.rs:26004-26064). Matches KNOWN; triggerOn friendly/all variants deferred.
- Spell-focus objects gate focus-bound casts with SPELL_FAILED_REQUIRES_SPELL_FOCUS and the
  focus id on the wire (world.rs:12707-12715, 30634). Matches KNOWN.
- Stealthed/invisible traps never revealed (no trap detection); guardian traps linked to
  buttons/chests fire on the user via `trigger_linked_trap`; world traps owner-less so the
  victim carries the cast. Matches KNOWN.

# Deferred (tracked)
KNOWN lists these as Missing — owners; not findings:
- Locks/keys (`data0`/lockId ignored — professions/lockpicking). Confirmed `GetLockId` is not
  consulted in the use dispatch.
- Fishing nodes (skill roll / fishing hole). `use_fishing_node` exists (world.rs:17740) but the
  KNOWN note flags fishing as missing; not re-audited here.
- Trap triggerOn friendly/all variants (default unfriendly only). Confirmed at
  world.rs:26052-26055.

# Ledger & tag discrepancies
- The KNOWN partial-port note states the start-open state is "honoured" under
  "UseDoorOrButton/SwitchDoorOrButton". The spawn path honours start-open, but the *use*
  path (F1) does not toggle a start-open door closed and only implements the open direction.
  The note should be narrowed (start-open honoured on spawn/render only) until F1 is fixed.
- Provenance tags in the audited block point at the correct symbols and the constants checked
  against headers are correct: GO_FLAG_IN_USE = 0x01 (world.rs:25791), data indices for door
  autoCloseTime/trap diameter+spell+charges+cooldown/goober eventId/chest lootId/chair
  slots+height all match the GameObject.h struct layouts. No mislabeled constants found.

# Out of scope
- ScriptDevAI `OnGameObjectUse`/`OnGossipHello` native-script returns and BattleGround
  `HandlePlayerClickedOnFlag`/`HandleTriggerBuff` (FLAGSTAND/FLAGDROP/BUTTON BG arms),
  MEETINGSTONE/SUMMONING_RITUAL/SPELLCASTER/CAMERA arms — these depend on BG and ritual
  subsystems outside this slice; not present and not part of the partial-port surface.

# Coverage
- C++ symbols in slice: Use (15 type arms), UseDoorOrButton, SwitchDoorOrButton,
  UseOpenableObject, ResetDoorOrButton, TriggerLinkedGameObject, GetClosestChairSlotPosition,
  GetLinkedGameObjectEntry/GetAutoCloseTime/GetCooldown/GetLockId helpers.
  Mapped via tags/structure: DOOR, BUTTON, QUESTGIVER, CHEST, GOOBER, CHAIR, TRAP,
  SPELL_FOCUS, FISHINGNODE; door/button toggle; linked-trap; trap scan. Implemented surface
  fully audited.
  Not ported (out of scope / deferred per KNOWN): GENERIC, CAMERA, SUMMONING_RITUAL,
  SPELLCASTER, MEETINGSTONE, FLAGSTAND, FISHINGHOLE, FLAGDROP; lock/key gating; trap triggerOn
  variants.
- Delegated (wow_srp/gtker): none in this slice (no wire layout under audit beyond
  values_update for GO flags/state, which is the existing raw lane).
- Tests run: `cargo nextest run -p world-core gameobject` -> 0 tests matched (199 skipped);
  no unit tests exercise the GO Use/activation surface. The world.rs test module covers
  unrelated systems (formations, loot rolls, combat math). No golden/behavioral coverage for
  doors, chairs, goobers, traps, or chests.
