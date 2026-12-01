---
area: gameobject
slice: gameobject__types — GameObject::Use type arms not covered by the door/button/chest/goober/chair/trap/spell-focus slice (SPELLCASTER 22, SUMMONING_RITUAL 18, MEETINGSTONE 23, CAMERA 13, FISHINGHOLE 25, FLAGSTAND 24, FLAGDROP 26, TEXT 9, GENERIC 5, QUESTGIVER 2, MAILBOX 19)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F2-F5 verified resolved 2026-08-03 — every go_type number and every data-index layout re-checked against SharedDefines.h and GameObject.h; note F4's filed data0 claim was wrong, the code's data1/data2 read is right)
checked: 2026-06-15
---

# Summary
For the type arms the prior slice did not cover, the Rust `gameobject_use` dispatch
(`crates/world-core/src/world.rs:28970`) handles QUESTGIVER (2) and MAILBOX (19) faithfully,
and routes every other type into the catch-all `_ => {}` arm. SPELLCASTER (22), SUMMONING_RITUAL
(18), MEETINGSTONE (23), CAMERA (13), and GENERIC (5) are unimplemented and — critically — are
NOT on the ledger's GameObject "Missing" list (`UPSTREAM_SYNC.md:177-178`), so they are untracked
gaps and therefore findings. FISHINGHOLE (25), FLAGSTAND (24), and FLAGDROP (26) are unimplemented
too, but FISHINGHOLE is a documented fishing-slice deferral and the BG flag types are bounded
deferrals on an absent battleground subsystem — those are not findings. All `go_type` constants
present in Rust match the 1.12 `SharedDefines.h` values exactly. `cargo nextest run -p world-core`:
298 passed, 8 skipped.

# Findings

## F1: SPELLCASTER (type 22) Use is unimplemented and untracked [severity: major]
- C++: `src/game/Entities/GameObject.cpp:1853-1882` (`GameObject::Use`, `GAMEOBJECT_TYPE_SPELLCASTER`)
  — casts `spellcaster.spellId` (data0) on the user; honours `spellcaster.partyOnly` (data1: owner
  must be a player and user must be in the owner's group); on a successful cast `AddUse()` and, once
  `spellcaster.charges` (data2) are spent, sets `GO_FLAG_LOCKED`. This is the path for city
  portals, the Soulwell/healthstone-style well objects, and quest portal stones.
- Rust: MISSING. `crates/world-core/src/world.rs:28984-28990` (linked-trap match) and the
  `28019`-`29068` dispatch have no `22` arm; the type has no constant in
  `crates/world-core/src/entities.rs:1475-1498`. Falls through `_ => {}` (`world.rs:29067`).
  Tag searched: `upstream:.*SPELLCASTER`, `go_type::SPELLCASTER` — none.
- Difference: clicking a spellcaster GO (e.g. a Meeting Stone summon-stone portal or a mage table
  well) does nothing server-side; the spell never lands and the charge/lock lifecycle never runs.
- Suggested fix: add a `SPELLCASTER` arm casting data0 on the user with the partyOnly gate and the
  charge→`GO_FLAG_LOCKED` consume, then list it in the ledger's GameObject Missing/implemented note.
- Status 2026-08-03: **PARTLY DEAD — the cast arm has shipped.** `use_spellcaster` exists at
  `world.rs:56269`, dispatched from `world.rs:56200`. What remains is narrower than filed: the
  `partyOnly` gate (owner is a player AND the user is in the owner's group), `AddUse()`, and the
  `charges -> GO_JUST_DEACTIVATED` despawn (`GameObject.cpp:1852-1881` for Use, `:528-533` for the
  generic `GO_READY` charge expiry, which reaches type 22 via `GetCharges()` -> `spellcaster.charges`).
  **Read `handlers__QueryHandler#F5` before taking this**: the doc comment at `world.rs:56264-56266`
  has `data1`/`data2` swapped relative to `GameObject.h:257-264`, so implementing from the comment
  ships an inverted gate.
  Reachability measured 2026-08-03, and it is NOT the zero-spawn finding it looks like: 17 `type = 22`
  templates with **0 static spawns**, because every one is spell-summoned (effect 50 TRANS_DOOR, ported
  at `world.rs:24528`) — and **213 distinct characters** know a summoning spell (110 a city portal
  10059/11416-11420, 103 a Lightwell rank 724/27870/27871).
- Resolution: FIXED — `partyOnly`, `AddUse()`, and the
  `charges > 0 && uses >= charges -> GO_JUST_DEACTIVATED` despawn, folded inline exactly as
  `arm_trap_cooldown` already folds the trap's identical rule. The swapped doc comment is corrected to
  the real `data0 = spellId`, `data1 = charges`, `data2 = partyOnly` layout.
- **Two things the finding did not have, both load-bearing.** Every 1.12 template is `partyOnly = 1`,
  INCLUDING the city portals — so a naive gate would have broken every mage portal. Upstream admits the
  solo conjurer because `Unit::IsInGroup` (`Relations.cpp:721`) returns true for `this == other`; ported
  explicitly. And enforcing `partyOnly` required GO ownership, which the port did not model at all: new
  `Sim.go_summoner`, recorded at `TempObjectArrived` and cleared on both despawn paths. Verified against
  `spell_template` that every type-22 object arrives through `TRANS_DOOR`/`SUMMON_OBJECT_WILD` with the
  GO entry as misc (724, 10059, 11416-11419, 27870, 27871).
  RED, both tests against the reverted body: `a partyOnly well must not serve someone outside its
  conjurer's group`, and `the ungrouped conjurer's own clicks all counted / left: None / right: Some(10)`.
- Suspected upstream bug, replicated by omission and documented in the code: `GameObject.cpp:1878`'s
  `if (charges > 0 && !GetUseCount()) SetUInt32Value(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED)` is evaluated
  AFTER `AddUse()`, so `GetUseCount()` is always >= 1 and the arm can never fire.
  Measured: 17 templates, 0 static spawns — every one is spell-summoned — but **213 characters** know a
  summoning spell.
- Resolution: the dead `GO_FLAG_LOCKED` arm is filed, not mirrored. The port's synchronous despawn
  on the last charge already does what the lock was meant to do, so no code changed; the comment
  now cites the entry. Upstream bug filed as U137 in `docs/porting/UPSTREAM_BUGS.md` (497e445a).

## F2: SUMMONING_RITUAL (type 18) Use is unimplemented and untracked [severity: major]
- C++: `src/game/Entities/GameObject.cpp:1794-1851` plus `TriggerSummoningRitual`
  (`:2469-2506`) — accumulates unique participants (`AddUniqueUse`), each casting
  `summoningRitual.animSpell` (or the GO's channel spell); when `GetUniqueUseCount()` reaches
  `summoningRitual.reqParticipants` it either arms `m_delayedActionTimer` (custom delay) or fires
  `TriggerSummoningRitual`, which finishes the owner's and participants' channels and casts
  `summoningRitual.spellId` on `m_actionTarget`. Group-membership / `castersGrouped` gating applies.
- Rust: MISSING. No `18` arm, no constant, no `AddUniqueUse`/`TriggerSummoningRitual` analog, no
  `m_delayedActionTimer` equivalent on the GameObject entity. Tag searched:
  `upstream:.*SUMMONING_RITUAL`, `TriggerSummoningRitual` — none.
- Difference: Warlock Ritual of Summoning / Ritual of Souls portals are inert — co-clicking
  party members never advances the ritual and the summon/soulwell spell never fires. This is core
  warlock-class functionality, not BG content.
- Suggested fix: implement the unique-participant counter, the per-click channel cast, and the
  threshold-triggered summon; track on the ledger. Needs a per-GO unique-user set on the entity.
- Resolution: type 18 had no Use arm, so warlock Ritual of Summoning and the Blackrock Altar were inert. It is dispatched at `crates/world-core/src/world.rs:57958` into `use_summoning_ritual` (`world.rs:58219`) with `finish_ritual_if_ready` (`world.rs:58281`), backed by `Ritual { owner, target, participants }` (`crates/world-core/src/world/summon_state.rs:88-95`) keyed by GO guid in `sim.rituals`: unique-participant accumulation, the per-click `animSpell`-else-channel cast, the `castersGrouped` group gate (`if casters_grouped && !self.in_same_group(user, owner) { return; }`), the summon cast once `participants.len() >= reqParticipants`, `stop_channel(..., Completed)` for every participant, and the despawn unless `ritualPersistent`. Data indices checked BY NUMBER against the `summoningRitual` struct (`classic/src/game/Entities/GameObject.h:232-243`): 0 reqParticipants, 1 spellId, 2 animSpell, 3 ritualPersistent, 6 castersGrouped; `GAMEOBJECT_TYPE_SUMMONING_RITUAL = 18` matches `classic/src/game/Globals/SharedDefines.h:535`. The ownerless-altar first-user path covers the DB-spawned altars that have no summoner, which `GameObject::Use`'s `m_firstUser` arm (`GameObject.cpp:1821-1832`) handles the same way. Two residuals, neither the filed gap: upstream's `summoningRitualCustom.delay` / `m_delayedActionTimer` arm (`GameObject.h:359-363`, `GameObject.cpp:1845-1848`) has no analog — that field is a CMaNGOS custom column absent from this dataset — and the owner-must-already-be-channeling precondition (`GameObject.cpp:1817-1819`) is not checked. Measured live 2026-08-03: 8 `type = 18` templates including 36727 Summoning Portal and 179944 Meeting Stone Summoning Portal.

## F3: MEETINGSTONE (type 23) Use is unimplemented and untracked [severity: minor]
- C++: `src/game/Entities/GameObject.cpp:1883-1911` (`GAMEOBJECT_TYPE_MEETINGSTONE`) — resolves the
  user's selection to a grouped target, range-checks both players' levels against
  `meetingstone.minLevel`/`maxLevel` (data0/data1), then casts spell `23598` with
  `originalCaster = false` (cast attributed to the player).
- Rust: MISSING. No `23` arm/constant. Tag searched: `upstream:.*MEETINGSTONE`, `23598` — none.
- Difference: clicking a dungeon meeting stone on a grouped, level-valid target does nothing; the
  summon-helper spell never starts. Largely superseded by LFG in retail but functional in 1.12.
- Suggested fix: add the arm once the spell-cast-from-GO path and group lookups are available;
  ledger it. Severity minor: rarely used and partially overlaps the summon-stone spellcaster path.
- Resolution: type 23 has an arm. `crates/world-core/src/world.rs:57964` dispatches to `use_meetingstone` (`world.rs:58180`), which declares `const MEETINGSTONE_SUMMON: u32 = 23598;` — the exact hardcoded spell of `GameObject::Use`'s MEETINGSTONE case (`classic/src/game/Entities/GameObject.cpp:1883-1912`) — resolves the selection with `let Some(&target) = self.sim.selections.get(&user)`, rejects `target == user || !target.is_player() || !self.in_same_group(target, user)` (upstream's `!targetPlayer || targetPlayer == player || !targetPlayer->IsInGroup(player)`), and applies the `data0`/`data1` level band to BOTH players through the `band` closure, matching upstream's two separate `level < minLevel || level > maxLevel` checks. `GAMEOBJECT_TYPE_MEETINGSTONE = 23` verified against `classic/src/game/Globals/SharedDefines.h:540` and the `meetingstone` layout 0 minLevel / 1 maxLevel / 2 areaID against `GameObject.h:266-272`, all BY NUMBER. A second entry point, `meetingstone_join` (`world.rs:58157`), covers the `CMSG_MEETINGSTONE_JOIN` LFG side using `data[2]`.

## F4: CAMERA (type 13) Use is unimplemented and untracked [severity: minor]
- C++: `src/game/Entities/GameObject.cpp:1674-1691` (`GAMEOBJECT_TYPE_CAMERA`) — sends
  `camera.cinematicId` (data0) via `SendCinematicStart` and starts `camera.eventID` (data2) events.
- Rust: MISSING. No `13` arm/constant; the codebase has no cinematic-start opcode plumbing
  (`SMSG_TRIGGER_CINEMATIC` is absent from world.rs). Tag searched: `upstream:.*CAMERA`,
  `Cinematic` — none in the GO path.
- Difference: clicking a cinematic-camera GO plays no cinematic. Low-frequency (a handful of quest
  cameras). The eventID side does nothing either.
- Suggested fix: add the arm (cinematic-start wire + eventID dbscript). Cinematic opcode is a
  prerequisite; note both on the ledger as deferred-on-cinematic-subsystem if not implementing now.
- Resolution: type 13 has an arm and the cinematic opcode now exists. `crates/world-core/src/world.rs:57961` dispatches to `use_camera` (`world.rs:58122`), which sends `raw::SMSG_TRIGGER_CINEMATIC` (`0x00FA`, `crates/world-core/src/raw.rs:26`) with the cinematic id when non-zero and then routes the event id through `dispatch_event_script` and, when unsuppressed, `start_dbscript(ScriptKind::Event, ...)` — `GameObject::Use`'s `player->SendCinematicStart(info->camera.cinematicId)` + `StartEvents_Event(GetMap(), info->camera.eventID, player, this)` (`classic/src/game/Entities/GameObject.cpp:1674-1692`). The finding mis-stated the layout and the code is the one that is right: the `camera` struct is 0 lockId, 1 cinematicId, 2 eventID, 3 openTextID (`classic/src/game/Entities/GameObject.h:205-212`), and `use_camera` reads `object.data[1]` and `object.data[2]`, not data0. `GAMEOBJECT_TYPE_CAMERA = 13` verified against `SharedDefines.h:530` BY NUMBER. The same opcode is reused by `maybe_play_intro_cinematic`.

## F5: GENERIC (type 5) Use does not despawn the object; untracked [severity: minor]
- C++: `src/game/Entities/GameObject.cpp:1525-1532` (`GAMEOBJECT_TYPE_GENERIC`) — when no script
  consumed the use, `SetLootState(GO_JUST_DEACTIVATED)`, i.e. the generic object despawns on use.
- Rust: MISSING. `GENERIC = 5` exists as a constant (`entities.rs:1477`) but only for the
  create-time activate/sparkle dyn flags; the use dispatch has no `5` arm, so a clicked generic GO
  is never deactivated. Tag searched: `go_type::GENERIC =>` — none in the dispatch.
- Difference: a use-once generic object (some quest props) stays in the world after use instead of
  despawning. Observable only for the subset of generic GOs meant to be consumed; many are passive.
- Suggested fix: add a `GENERIC` arm that, when the GO-use script did not consume the use, retires
  the object (`GO_JUST_DEACTIVATED` analog), mirroring the `!script_consumed` gate already used.
- Resolution: `crates/world-core/src/world.rs:57965-57969` — `entities::go_type::GENERIC if !script_consumed => { self.despawn_gameobject(object_guid, Instant::now()); }` — is `GameObject::Use`'s GENERIC arm (`classic/src/game/Entities/GameObject.cpp:1525-1533`), `if (scriptReturnValue) return; SetLootState(GO_JUST_DEACTIVATED);`, including the `!script_consumed` gate the finding asked for and placed before the `_ => {}` catch-all so MAILBOX and the rest still no-op. `go_type::GENERIC = 5` (`crates/world-core/src/entities.rs:1400`) matches `GAMEOBJECT_TYPE_GENERIC = 5` (`classic/src/game/Globals/SharedDefines.h:522`) BY NUMBER.

# Acknowledged divergences
- QUESTGIVER (2): Rust `send_prepared_quest` (`world.rs:29022-29024`) matches the C++
  `PrepareGossipMenu(questgiver.gossipID)` / `SendPreparedGossip` arm; player-only gate preserved
  by the `Entity::Player` match. The ledger's note that QUESTGIVER was once mis-set to 17 is fixed
  (constant is 2, matching `SharedDefines.h:519`). PARITY.
- MAILBOX (19): the empty C++ arm is faithfully mirrored by the `_ => {}` no-op; the actual mail UI
  is driven by the follow-up `CMSG_GET_MAIL_LIST` validated against `go_type::MAILBOX`
  (`world.rs:32041`). PARITY.
- `scriptReturnValue` / dbscript ordering: Rust `dispatch_go_use_script` gating of the
  GoTemplateUse and per-type GoUse scripts (`world.rs:29001-29013`, `29050-29058`) faithfully
  mirrors the `!scriptReturnValue` gate; idiom translation (services over `ScriptsStart`).
- All `go_type` constants verified against `SharedDefines.h:517-543`: DOOR 0, BUTTON 1,
  QUESTGIVER 2, CHEST 3, GENERIC 5, TRAP 6, CHAIR 7, SPELL_FOCUS 8, GOOBER 10, FISHINGNODE 17,
  MAILBOX 19 — all exact. No constant-value divergence (the MOVEFLAG-class trap does not apply
  here).

# Deferred (tracked)
- FISHINGHOLE (type 25): C++ `GameObject.cpp:1932-1943` opens a `LOOT_FISHINGHOLE` window, and the
  FISHINGNODE arm redirects a normal miss to a nearby hole via `fishingHole->Use(player)`
  (`:1738-1761`). Rust has neither the type-25 arm nor the redirect in `use_fishing_node`
  (`world.rs:20155-20231`). DEFERRED — `UPSTREAM_SYNC.md:1578-1579` names it: "fishing holes
  (`GAMEOBJECT_TYPE_FISHINGHOLE` schools override loot — with their pooled spawns)". Owner: fishing
  slice / pooled-spawns work.
- FLAGSTAND (24) and FLAGDROP (26): C++ `GameObject.cpp:1913-1968` are battleground flag
  pickup/drop (`CanUseBattleGroundObject`, `HandlePlayerClickedOnFlag`, BG event scripts). Bounded
  deferral on the absent battleground subsystem (no BG/OutdoorPvP in the port). Not a finding.
  The BUTTON arm's `bg->HandlePlayerClickedOnFlag` branch (`:1471-1478`) is likewise BG-gated and
  out of reach until battlegrounds land.

# Ledger & tag discrepancies
- The GameObject ledger note (`UPSTREAM_SYNC.md:165-178`) lists only locks/keys, fishing nodes,
  and the trap `triggerOn` variants under "Missing". It omits SPELLCASTER (22), SUMMONING_RITUAL
  (18), MEETINGSTONE (23), CAMERA (13), and the GENERIC (5) use-despawn — all unimplemented. These
  are the F1-F5 untracked gaps; the ledger's completeness for the GameObject "type Use behaviors"
  surface is overstated and should be amended to enumerate them (or move them to the named Missing
  list).
- `sWorldState.HandleGameObjectUse` (`GameObject.cpp:1453`, body `WorldState.cpp:280`) — the
  Love-is-in-the-Air capital-trap GO-use tally — has no analog in `gameobject_use`. This is a
  WorldState/holiday-event hook rather than a type-specific Use arm, so it is adjacent to this
  slice; flagging for the WorldState/holiday audit, not counted as a finding here.

# Out of scope
- BG flag (FLAGSTAND/FLAGDROP) and OutdoorPvP `HandleGameObjectUse` hooks — depend on the
  battleground/OutdoorPvP subsystem, which is not in the port. Eluna `OnLootStateChanged`
  (`GameObject.cpp:2028-2031`) is a do-NOT-port hook.

# Coverage
- C++ type arms in slice: 11 (DOOR/BUTTON excluded as prior-slice; covered here as PARITY context):
  QUESTGIVER(2), GENERIC(5), CAMERA(13), SUMMONING_RITUAL(18), MAILBOX(19), SPELLCASTER(22),
  MEETINGSTONE(23), FLAGSTAND(24), FISHINGHOLE(25), FLAGDROP(26), TEXT(9).
  - Mapped/faithful: QUESTGIVER, MAILBOX (2).
  - Findings (untracked gaps): SPELLCASTER, SUMMONING_RITUAL, MEETINGSTONE, CAMERA, GENERIC (5).
  - Deferred (tracked/bounded): FISHINGHOLE, FLAGSTAND, FLAGDROP (3).
  - TEXT(9): no Use arm in C++ either (handled at gossip/interaction level, GetInteractionDistance
    only); no server Use behavior to port — non-finding.
- Constants: all `go_type` values verified against `SharedDefines.h:517-543` — exact.
- Delegated (wow_srp/gtker): none in this slice (no wire layout owned here beyond SMSG_FISH_*,
  which belong to the fishing slice).
- Tests run: `cargo nextest run -p world-core` → 298 passed, 8 skipped.
