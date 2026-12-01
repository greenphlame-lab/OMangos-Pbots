---
area: dungeons — mechanics audit
slice: cross-dungeon mechanics sweep (doors, encounters, scripted sequences)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# Dungeon & Raid Mechanics Audit — Triage (2026-07-02)

All 27 classic instances audited against the CMaNGOS oracle through the lens of the production bug
sweep's 7 mechanic categories + 6 root-cause patterns (see `HANDOFF_dungeon_mechanics_audit.md`).
Per-cluster evidence lives in `DUNGEON_AUDIT_{low_kalimdor,low_ek,mid,midhigh,brd,brs,diremaul,
scholo_strat,raids_a,raids_b,raids_c,engine_sweep}.md` — finding IDs below refer to those files.
Branch: merged to `main` at bbaa6f2b; fix wave continues on main. Fix-status markers: [FIXED <hash>] / [OPEN] / [WONTFIX].

Headline: the sweep's thesis held. ~25 general-engine gaps account for most of the visible
breakage; the per-instance scripts themselves are largely faithful.

## A. General-engine (fix once, heals many instances) — priority order

# Findings

### A1. Critical / progression-blocking
- **G-1 Door autoCloseTime=0 latch** (MID-1, BRD-1): `use_door_or_button` clamps the re-close
  delay with `.max(1)` — every autoCloseTime=0 door re-seals ~1s after opening (BRD throne/golem/
  arena/bar doors, Uldaman temple/vault, SM Whitemane door, key doors). Oracle latches them open
  forever. [FIXED 1ad9e169]
- **G-2 GO-initiated dbscripts endpoint reversal** (ES-1, also feeds LE-1, RA-4, MH-1 sites):
  chest/goober/camera events + GO-use guid/template scripts + GO gossip run with (source,target)
  reversed vs upstream's (user, GO). No-ops Gnomeregan punch cards, Orb of Command, Obsidion
  gossip, Celebras incantation; strands every delayed chest-ambush summon.
  [FIXED d5f51f66 — incl. GO gossip endpoint split + cmd-13 chain; also landed ES-2's
  BUDDY_BY_GO resolution (by-guid + nearest-entry GO buddies)]
- **G-3 Goober/camera GO events never dispatch native EventScript handlers** (MH-1): only
  spell-effect SEND_EVENT does. Kills the ST statue puzzle (Atal'alarion) and the Avatar of
  Hakkar event outright. [FIXED 05668663 — goober/camera/chest events offer the native handler
  first, suppression respected]
- **G-4 dbscript buddy resolution is creature-only** (ES-2, BRD-2): GO buddies (by-entry,
  by-guid, BUDDY_BY_GO, buddy_entry=0+BY_GUID) never resolve — ~210 steps dead, incl. BRD
  Relic/Dark Coffers and the ZF Weegli barrel door blast. [PARTIAL d5f51f66: BUDDY_BY_GO
  by-guid + nearest-entry resolution landed; remaining: the ES-2 sub-list of other buddy
  modes/commands (GO_LOCK_STATE etc.) — re-check the sweep's enumeration]

### A2. Major
- **G-5 open_lock residuals — P4 pattern** (ES-5, LE-1, MID-4, LK-6): the Opening-spell/lockpick
  chest route never fires `dbscripts_on_go_template_use`, the native GO-use script, or the
  `data7` linked trap (Blood of Heroes ×158, Defias Gunpowder, Shadowforge Cache, Fathom Stone →
  quest 6922 dead). One shared fix at the open_lock→use_chest seam. [FIXED 2026-07-02 —
  `open_lock`'s CHEST route converges on the full `gameobject_use` pipeline (world.rs:77957-77964)
  behind the pure `open_lock_route` (world.rs:84627, = `Spell::SendLoot`'s type switch): GO-use
  script, gotpl dbscript (script-consumed-gated, source=user/target=GO per d5f51f66), instance
  on-use hook, plugin event, `data7` linked trap, `data6` event, then loot — each exactly once,
  from the single interact-path call site. Route table pinned by 5 tests at world.rs:87074+.]
- **G-6 Negative-spawntimesecs GOs spawn visible at load** (LE-2, BRD-4, DM-3, LK-1): 1541
  spawns worldwide should be dormant-until-scripted; dormancy currently only applies to
  dbscript-9 targets, and `RespawnGameObject`/`MapEffect::RespawnGameObject{entry}` can't raise
  dormant GOs. Also needs `on_player_enter`/DONE-driven respawn arms (WC Mysterious Chest,
  Chest of the Seven, Red Rockets, Felvine Shards, Gordok chest interplay). CAREFUL: wide blast
  radius — verify world-map regressions (Midsummer flames etc.). [FIXED 2026-07-02 (engine, on
  main uncommitted) — Resolution: (1) dormancy rule: every non-event-owned negative-spawntime GO
  parks dormant at load behind the pure `go_spawn_starts_dormant` (world.rs:31927-31942 loader,
  helper :84819; the dbscript-9-target keying and its `respawn_gameobject_targets` helper are
  gone — dbscripts.rs). EXEMPTION: event-owned spawns (1507 of 1771: Scourge Invasion doodads/
  summon circles, Midsummer/NYE firework shows — the audit's "Midsummer flames" 181332-7 are
  actually positive-spawntime, verified in DB) keep the event on/off lifecycle: upstream raises
  those from world-script AIs (`NecropolisHealthAI` etc.) that this port deliberately drives
  through event placement — parking them dormant would kill the ported Scourge Invasion camps
  (circle `on_spawn` → shard chain). Upstream strictly exempts nothing; divergence documented on
  the helper. (2) raise seam: `raise_gameobject_spawn` (world.rs:33309) routes per the pure
  `go_raise_action` table (world.rs:84826-84867, pinned by 5 tests at world.rs:90521+ + 3
  dormancy-rule tests :90501+): placed → no-op; pending respawn → pulled forward
  (`GameObject::Respawn`); dormant script-spawn (incl. parked-again-after-loot) → placed for its
  `-spawntimesecs` (or the step's despawnDelay); event-off / pool-parked → no-op, = upstream
  grid-visibility. Both `MapEffect::RespawnGameObject{entry}` (world.rs:73392, now an entry sweep
  over pending + dormant) and dbscript cmd-9 by guid (world.rs:45797) go through it — the 34
  already-landed content pushes (Felvine Shards, Cache of the Firelord, Red Rockets, Arena
  Spoils, Deadmines chest) now function end-to-end. (3) creature half (RC-3/RC-6 seam):
  `respawn_creature` raises a force-despawned parked creature by pulling its return clock forward
  (world.rs:36558-36568). CONTENT residuals (not this dispatch, content crate off-limits): WC
  `on_player_enter` (LK-1), BRD Tomb-of-Seven DONE push (BRD-4), RFK gopher dig must raise the
  now-dormant Blueleaf Tubers or quest 1221 breaks (needs a per-guid raise verb + a dormant-aware
  tuber search — see LK-1 note), Gnomeregan Emi charge cosmetics. ENGINE residuals: buddy-
  addressed cmd-9 rows (datalong=0 → source/buddy GO: Scarlet Crusade Forward Camp 99885,
  Plaguewood Fires via spell 19250) still dead — that is G-4/ES-2's buddy sub-list; script
  searches (`nearest_gameobject_with_flag` etc.) cannot see dormant objects where upstream's grid
  scan sees unspawned ones (LE-3's shape).]
- **G-7 DESPAWN_SELF despawns the resolved source; upstream despawns the target** (ES-4).
  [FIXED d595362b]
- **G-8 QUESTGIVER-GO gossip menus never offered** (ES-3, RA-4): `send_prepared_quest`/
  `build_gossip` are creature-only — punchographs, pylons, BWL Orb of Command, Soothsaying inert.
  [FIXED — the QUESTGIVER GO-use arm now mirrors `GameObject::Use`: it opens the GO's `data[3]`
  gossip menu via `prepare_gossip` when set (else the quest frame, for a plain wanted poster). New
  `build_go_gossip` is the GO analog of `build_gossip` — no npcflag gate, no unit services, only
  GOSSIP options (condition-filtered, GO as condition source) + the GO's quest list, falling
  through to the quest frame when only quests remain. `prepare_gossip` routes by giver kind, and
  `npc_hello`'s GO branch does the same. The select side (`gossip_select`) was already GO-aware
  (endpoints flip player=source/GO=target for the dbscript), so submenus + `dbscripts_on_gossip`
  now work end-to-end.]
- **G-9 Item startquest unmodelled — P5 pattern** (user-approved full port): (a) use_item →
  QUESTGIVER_QUEST_DETAILS with item guid; (b) accept handler routes item guids; (c) LootMgr
  loot-visibility gate. Affected items catalogued per instance in the cluster reports (Stockade
  chain 2874→373, BRS Unadorned Seal path, DM class books 18356-18364/18401→7498-7507, raid
  heads, etc.). [FIXED 2026-07-02 — Resolution: `item_template.startquest`/`extraflags` now ride
  the in-memory `ItemTemplate` (entities.rs:341/345, loot.rs loader; .sqlx regenerated). (a) is
  client-driven in the oracle — classic CMaNGOS has NO StartQuest branch in `HandleUseItemOpcode`;
  the 5875 client reads `StartQuest` off SMSG_ITEM_QUERY_SINGLE (already sent, query.rs:327) and
  sends CMSG_QUESTGIVER_QUERY_QUEST with the ITEM guid — `questgiver_query_quest`
  (world.rs:67305) now applies the `Item::HasQuest` gate for item givers and echoes the item guid
  in the details, = `HandleQuestgiverQueryQuestOpcode`. (b) `questgiver_accept_quest`
  (world.rs:67339): an item giver must be owned by the player with `startquest == quest`; on
  accept the starter is destroyed unless it is one of the quest's ReqItemId[]/SrcItemId
  (`quest_keeps_starter_item`, world.rs:86048), destroyed *before* the log add so the freed slot
  can take the source-item grant, = `Player::AddQuest`'s TYPEMASK_ITEM branch. (c)
  `viewer_slot_type` (loot.rs:1031) hides a drop whose template starts a quest the viewer is
  on/past (`start_quest_hides_drop`, master-looter exempt under master loot,
  ITEM_EXTRA_IGNORE_QUEST_STATUS honored), resolved per-viewer in `loot_view` (world.rs:78456), =
  `LootItem::AllowedForPlayer` LootMgr.cpp:492-496; covers show AND take (both route through
  `LootView::slot_type`). Tests: loot.rs viewer gate ×3 + world.rs starter-item-keep. Residual:
  upstream fixes corpse `allowedGuid` at fill time, the port re-evaluates at view time (abandoning
  the quest re-reveals the drop on an already-rolled corpse — matches the port's existing
  quest/condition idiom).]
- **G-10 CONDITION_LAST_WAYPOINT (33) unported + ConditionContext lacks the NPC source** (DM-1):
  fails closed — all Pusillin chase gossip hidden, Crescent Key unobtainable, DM East
  hard-blocked. [FIXED — condition 33 implemented in `conditions.rs` (`meets`), reading a new
  `ConditionContext::source_last_waypoint`. NOTE the Conditions.h header comment inverts the
  compare; the code is authority — mode 0 exact, 1 `v1 <= wp` (reached at least), 2 `v1 > wp`
  (still short); value2 > 2 fails closed. The `Patrol` struct tracks `last_reached` (the DB
  `point` id set in `fire_patrol_arrival`, = `WaypointMovementGenerator::m_lastReachedWaypoint`),
  exposed via `last_reached_waypoint(guid)`. The gossip giver is threaded in as the condition
  source at both eval sites — option filter (`condition_satisfied_from(.., Some(giver))`) and
  menu-text (`condition_context(.., last_reached_waypoint(giver))`). Test:
  `last_waypoint_compares_the_source_progress_per_mode`.]
- **G-11 SCRIPT_COMMAND_MOVEMENT waypoint arm** (DM-2): no `creature_movement_template`
  fallback + scripted walks never fire `dbscripts_on_creature_movement` — Ironbark's door script
  never runs, Alzzin unreachable. [FIXED — new `walk_default_waypoints_patrol(guid)` resolves the
  default path the way `place_creature`/`WaypointManager::GetDefaultPath` do (per-guid
  `creature_movement`, then `creature_movement_template` (entry, 0)) and `start_patrol`s it, so
  each node's `script_id` fires through `fire_patrol_arrival` (Ironbark's point-5 script 1424101
  opening the Conservatory Door). Both cmd-20 sites (the dbscript executor arm and EventAI
  `change_movement_generator`) now call it for the `pathId == 0` case, replacing the
  straight-to-end `walk_creature_waypoints` shortcut; the non-zero shared-path branch is
  unchanged. The peon's `ScriptCtx::walk_waypoints` (a genuine one-shot leg) keeps the shortcut.]
- **G-12 reset() dispatched before on_evade(), inverse of C++** (RC-4): Viscidus post-wipe
  suicide marks encounter DONE; Ouro mounds / C'Thun stomach leak. [FIXED — `evade()`
  (world.rs:55619) now dispatches `on_evade` (+ the instance/linking/group evade fan-out) FIRST
  and `AiTrigger::Reset` LAST, matching `ScriptedAI::EnterEvadeMode` → `Reset()`
  (CreatureAI.cpp:66-71: UnitAI::EnterEvadeMode → ResetTimersOnEvade → Reset). The reset block
  keeps its position relative to the deferred home-movement, so no reset-vs-movement change.
  Audited all 53 `on_evade` impls: the swap fixes Viscidus globs, Ouro mounds, C'Thun stomach,
  AQ40 pack liveness AND Anastari's leaked possess (all read live state reset would have wiped);
  the three self-writing cases (Kaldorei follow-dedup — recovered next idle tick; Skeram
  is_image — reset re-derives it from `summoner()`; Thaddius stand_fresh — idempotent, both
  hooks call it) are order-neutral. Full boss-AI suite green (487 content + 1379 world-core).]
- **G-13 set_invisible never cleared on evade** (RC-5): Ouro/Viscidus permanently invisible
  after specific wipes. [FIXED — `evade()` clears the raw `creature.invisible` flag via
  `creature_invisible(creature, false)` at the top of the evade path, standing in for upstream's
  aura-driven `RemoveAllAurasOnEvade` (the port models SPELL_INVIS_SELF as a raw flag, not an
  aura, so aura removal can't reach it). Rides the G-12 commit.]

### A3. Small verbs/hooks (each unblocks named content)
- **G-14 open_lock is a no-op for TRAP-type GOs** (MH-6, RA-5): Larva Spewer early-stop,
  BWL Suppression Device disarm. [FIXED (engine) 2026-07-02 — `disarm_trap` (world.rs:74497):
  a TRAP target with LockType 0/4/14 (lock 55 = DISARM_TRAP 4, lock 99 = OPEN_ATTACKING 14,
  per Lock.dbc) is put out of action for its respawn delay (`trap_ready` + the `disarmed_traps`
  rearm queue in `process_traps`), shows GO_STATE_ACTIVE_ALTERNATIVE until rearm, and fires
  `on_loot_state_change(ACTIVATED, no user)` = upstream `SendLoot` TRAP `SetLootState(GO_ACTIVATED)`
  + `GameObject::Update` rearm. Content halves (maraudon.rs SPECIAL bridge, blackwing_lair.rs
  per-device pulse/rearm/deactivate-at-load) remain with the content owners.]
- **G-15 SetGameObjectFlag MapEffect** (MH-7, SS-7, LE-5, DM-4; + BRD-3, RC-11, SS-6 residual,
  RA-3 residual, RC-13 residual): clear/set NO_INTERACT & LOCKED from instance scripts — ST
  Eternal Flames, Strat gauntlet gate, Gnomer Final Chamber, DM West Library door.
  [FIXED (engine) 2026-07-02 — three new `MapEffect` verbs, one apply arm each:
  (1) `MapEffect::SetGameObjectFlag { entry: u32, flag: u32, on: bool }` (scripts.rs:1125, arm
  world.rs:73662) = upstream `ScriptedInstance::DoToggleGameObjectFlags` — toggles
  `GAMEOBJECT_FLAGS` bits on **every** live GO of the entry via the existing
  `set_gameobject_flag` + `broadcast_go_state` plumbing (the entry sweep collapses upstream's
  stored-guid loops, same shape as `RespawnGameObject`);
  (2) `MapEffect::DespawnGameObject { entry: u32 }` (scripts.rs:1139, arm world.rs:73679) =
  upstream instance-forced `GameObject::SetLootState(GO_JUST_DEACTIVATED)` — despawns every
  live GO of the entry through `despawn_gameobject` (fires the JUST_DEACTIVATED loot-state
  hook, normal spawns return on their respawn clock, script-spawns park dormant; covers the
  RC-13 KT-trigger despawn and RA-3's Drakonid Bones cleanup);
  (3) `MapEffect::SetCreatureNpcFlags { guid: ObjectGuid, flags: u32, on: bool }`
  (scripts.rs:1148, arm world.rs:73697 → new `MapTask::creature_npc_flag` world.rs:49723;
  `ScriptCtx::set_creature_npc_flag` now delegates to it) = upstream
  `Creature::SetFlag/RemoveFlag(UNIT_NPC_FLAGS, …)` — the Ysida caged-gossip strip (SS-6
  residual).
  Also, for DM-4's entrance test: NEW defaulted hook `MapScript::on_player_enter_at(&mut self,
  player, position: Position, quest_status: &dyn Fn(u32) -> u8)` (scripts.rs:1220) — the
  engine fires it immediately after `on_player_enter` for the same entry
  (`map_script_on_player_enter`, world.rs:74146), once each; a script implements whichever it
  needs (the `on_creature_death`/`on_creature_killed` split — every existing implementor
  compiles unchanged, no signature change). Tests:
  `entry_position_hook_receives_the_player_and_where_it_entered`,
  `the_new_map_script_hooks_default_to_no_ops` (scripts.rs). Content halves (dire_maul.rs,
  blackrock_depths.rs, sunken_temple.rs, stratholme.rs, gnomeregan, naxxramas.rs,
  blackwing_lair.rs) remain with the content owners.]
- **G-16 MapScript on_player_leave hook** (DM-7): King of the Gordok aura leaks out of the
  instance. [FIXED (engine) 2026-07-02 — `MapScript::on_player_leave(&mut self, player:
  ObjectGuid)` (scripts.rs:1232), dispatched from `map_script_on_player_leave`
  (world.rs:74160) at the top of `MapTask::leave` (world.rs:84007) — the single seam every
  removal funnels through (logout `MapCommand::Leave`, cross-map teleport, BG port), fired
  while the player is still placed and BEFORE the departing aura snapshot, so a queued
  `RemoveCreatureAura { guid: player, spell: 22799 }` strips the crown before it persists =
  upstream `Map::Remove(Player*)` → `InstanceData::OnPlayerLeave`. Content half (dire_maul.rs
  one-liner) remains with the content owners.]
- **G-17 corpse-despawn hook** (BRS-3): Finkle Einhorn spawn from The Beast.
  [FIXED (engine) 2026-07-02 — `MapScript::on_creature_corpse_removed(&mut self, entry: u32,
  guid: ObjectGuid, position: Position)` (scripts.rs:1240), dispatched from
  `map_script_on_creature_corpse_removed` (world.rs:74175) at the end of
  `remove_decayed_corpse` (world.rs:59419), next to the plugin `CreatureCorpseRemoved` event —
  exactly the seam BRS-3's note specified; `position` is the corpse spot (the creature is
  already off the map when the hook runs) = upstream `Creature::RemoveCorpse` →
  `InstanceData::OnCreatureDespawn`. Residual (engine, minor): upstream also reaches
  `RemoveCorpse` → `OnCreatureDespawn` from `Creature::ForcedDespawn`, so a scripted forced
  despawn fires it there but not here — no classic consumer needs that edge (the only classic
  `OnCreatureDespawn` implementor is BRS's Beast filter, and nothing force-despawns The
  Beast). Content half (blackrock_spire.rs: entry 10430 →
  `SummonCreatureAt { entry: 10776, position, despawn_ms: 0 }`, spell 16710's SUMMON_WILD)
  remains with the content owners.]
- **G-18 skip-top-threat target selector on ScriptCtx** (SS-15, MID-8): Jandice Banish /
  Anastari Possess / Doan Polymorph should skip the main tank — one verb closes 4+ sites. [FIXED —
  `ScriptCtx::random_attacker_skip_top` (any attacker, `RANDOM,1`) wired to Jandice's Banish and
  Doan's Polymorph; `ScriptCtx::random_player_attacker_skip_top` (players only, `RANDOM,1 +
  SELECT_FLAG_PLAYER`) wired to Anastari's Possess. Both exclude the current top-threat victim,
  matching the EventAI HOSTILE_RANDOM_NOT_TOP resolver.]
- **G-19 escort completion credits only the escorting player, not the group** (BRD-12). [FIXED —
  new `finish_quest_and_group(player, quest, anchor)` grants the completion to the player AND, when
  grouped, every party member within reward distance of the escort creature who still has the quest
  (distance skipped in a dungeon, like kill-credit); a member without the quest is skipped so a
  personal quest never leaks. `ScriptCtx::complete_quest_event` (the ~20 escort/OOX/protect
  scripts, incl. BRD Windsor Jail Break) now routes through it, anchored on the escort creature.
  The plugin boost is unaffected — its groupmates share no boost quest, and the holder still gets
  the force-add via the always-credited anchor. upstream: `RewardPlayerAndGroupAtEventExplored`.]
- **G-20 door lock skill-check bypass via open_lock** (LE-8, MID-9): Pick Lock/blasting on
  doors skips the lock-skill validation server-side. [FIXED — the skill validation the chest
  branch did is extracted to `lock_skill_check` and now also runs on the DOOR/BUTTON/GOOBER `Use`
  route before it delegates to `gameobject_use`. A locked door with a Lockpicking/Blasting way
  (Gnomeregan Workshop Door 90858, lock 92 = Lockpicking 150) rejects an under-skilled cast +
  loses the orange-band roll, exactly like a chest; a key-only / unlocked object (no matching
  Skill way) still opens (key ways stay client-enforced). Only the spell-effect path
  (`OPEN_LOCK`) is gated — scripted opens go through `gameobject_use` directly. upstream:
  `Spell::CheckCast` → `CanOpenLock` runs before `EffectOpenLock` for every lock type.]
- **G-21 EventScript suppresses_default vs dbscripts_on_event overlap** (BRS-1): native handler
  + DB rows both fire (double Emberseer). [FIXED 05668663 — Emberseer override + suppression on
  all GO event paths; residual: sweep other EventScripts sharing an event id with DB rows]
- **G-22 goober event gating vs script_consumed** (RB-4): gong re-rings summon duplicate
  Arlokks; interacts with 37b6bc62. [FIXED d595362b]
- **G-23 goober pageId → SMSG_GAMEOBJECT_PAGETEXT** (ES-6): minor, 2 lore stones. [FIXED d595362b]
- **G-24 areatrigger veto seam** (RC-12): let instance scripts veto a teleport areatrigger
  (Naxx Frostwyrm wing-gate). [FIXED — new defaulted read-only `MapScript::veto_area_trigger_teleport(&self, trigger) -> bool`;
  `try_areatrigger_teleport` consults it in the non-GM gate (silent block, as upstream returns
  true with no message). Naxx implements it for trigger 4156 — vetoed until Thaddius, Loatheb,
  Maexxna AND Four Horsemen are all DONE. Test:
  `the_frostwyrm_teleporter_stays_shut_until_all_four_wings_fall`.]
- **G-25 P2 corpse create-block** — corpse worn gear folded into the create [FIXED 17382349];
  hide-helm/cloak corpse flags [FIXED ac26603a]; CORPSE_FIELD_GUILD snapshot+persist+create
  [FIXED 8d6090c3]. Live visual verify still wanted (see section D).

## B. Content-specific (per instance; full detail in cluster reports)

- **Wailing Caverns**: LK-2 escort re-arm [FIXED d1d3ae0a]; LK-3 despawn sweep [FIXED d1d3ae0a, respawn-delay verb residual]; (LK-1
  chest gating lands with G-6).
- **Blackfathom Deeps**: LK-4 waves by guid [FIXED d1d3ae0a]; LK-5 waves march [FIXED d1d3ae0a].
- **Razorfen Kraul**: LK-7 Left for Dead spell script [FIXED d1d3ae0a].
- **Deadmines/Gnomeregan/SFK**: LE-4 rockets respawn [FIXED 5f2202b8, dormancy rides G-6];
  LE-5 Final Chamber lock [FIXED 8f409087]; LE-6 cave-in march [FIXED 5f2202b8]; LE-7 Fenrus apparition [FIXED 5f2202b8];
  LE-9 Woodcarver swap [FIXED 5f2202b8].
- **SM/RFD/Uldaman**: MID-2 Altar of the Keepers event 2228 [FIXED df0309e9 — also sheds the
  Stoned bundle in-file; residual: a proper 10254 SpellScript in world_scripts would also
  cover blackrock_depths' bare remove_aura]; MID-3 Corrupted Ashbringer chain [FIXED b29e90fa]; MID-5 Ancient
  Treasure respawn-on-DONE [FIXED df0309e9, dormancy rides G-6]; MID-6 Scarlet Trainee waypoint binding [FIXED b29e90fa]; MID-7 FAIL despawn matrix
  [FIXED — the instance's FAIL arm now runs the exact upstream matrix (both-alive → despawn both
  + door + slot NOT_STARTED; Mograine-dead → despawn Whitemane + door + slot FAIL; Whitemane-dead
  → despawn Mograine, no door, slot FAIL; both-dead/early-null → slot untouched), branching on a
  new `mograine_dead` field. Cases 1-2 use the NEW `MapEffect::ForcedDespawnCreatureWithRespawn
  { guid, respawn_secs }` engine primitive (= `SetRespawnDelay(30, true)` + `ForcedDespawn`) so
  the boss returns in 30s — a plain forced despawn would floor at the SM bosses' 12h DB clock and
  soft-lock the room. Case 3 keeps the plain despawn (normal clock, matching upstream). 4 tests.]
- **ZF/Maraudon/Sunken Temple**: MH-2 gong gate [FIXED 68c8ac70]; MH-3 pyramid one-shot
  [FIXED 68c8ac70]; MH-4 troll march [FIXED 68c8ac70]; MH-5 areatrigger 1447
  [FIXED 68c8ac70]; MH-8 Hakkar doors on DONE [FIXED c422a1f4]; MH-9 Hex of Jammal'an [FIXED c422a1f4];
  MH-10 Suppressor march [FIXED c422a1f4]; MH-11 event visuals [FIXED 349306c4].
- **BRD**: BRD-3 Secret Safe clear [FIXED b73fc3b3]; BRD-5 bridge ambush [FIXED 7511fb25]; BRD-6 Princess replacement [FIXED c9fdeab8]; BRD-7 prisoner walk-outs +
  one-shot gossip [FIXED c9fdeab8]; BRD-8/9/10 bar events
  [FIXED a215b770]; BRD-11 Exploding Heart aura (Theldren — needs a
  per-holder aura-state engine seam, still open).
- **BRS**: BRS-2 Beast areatriggers + flee intro [FIXED c23fb219]; BRS-3 Finkle [FIXED b73fc3b3]; BRS-4 stadium waves walk to center
  [FIXED c957a54d]; BRS-5 stadium wipe despawn [FIXED c957a54d]; BRS-6 Rend outro
  [FIXED c957a54d — adjacent: combat Rend no longer player-immune].
- **Dire Maul**: DM-5 Mizzle summoned on path 0 [FIXED 7a674138]; DM-4 library door gating
  [FIXED f4231ae3];
  DM-6 Slip'kik ice trap GO-AI.
- **Scholo/Strat**: SS-1 ziggurat flow [FIXED 36f479f7]; SS-2 Bastion defense + Timmy
  [FIXED 36f479f7]; SS-3 gate traps + critter waves [FIXED 2911e883]; SS-4 Baron-run combat/evade hooks [FIXED 9598613e];
  SS-5 Ysida re-summon [FIXED 9598613e]; SS-6 Ultimatum aura + walk-out [FIXED 9598613e —
  residual: Ysida caged npc-flag strip [FIXED 8f409087]]; SS-8 Slaughter Square abomination march
  [FIXED — `slaughter_square_ms` timer (armed on the first Ramstein SPECIAL, disarmed when he
  looses / on FAIL) marches one idle abomination via `CreatureMoveToPoint` to a random point near
  GO_PORT_SLAUGHTER every urand(30,45)s; FAIL reopens the gauntlet. MovementExpired stop of
  in-flight walkers has no primitive — approximated by disarming the timer]; SS-9 Aurius/Barthilas
  edge conditions [FIXED — Aurius kneels at create (STAND at engage), yells SAY_AURIUS_DEATH on his
  real death and the Baron-DONE finale skips his corpse (`aurius->IsAlive()` gate); Barthilas
  death clears his handle (alive-gate for the run) and a respawned Barthilas relocates to the
  throne (stratholmeLocation[1]) via the new `on_creature_respawn` hook once the run started. The
  create-time questgiver strip was already implemented; Jarien/Sothos flags are absent (unported
  winner box); the Barthilas !in-combat gate needs a MapScript combat query (deferred)]; SS-10
  Slaughter polish [FIXED — Baron yells SAY_UNDEAD_DEFEAT on TYPE_BLACK_GUARDS DONE, the mindless
  flood scatters to the square centre (`SummonCreatureScatter`), the Black Guards rush out
  (`RushCreaturesToPoint`) when the 60s timer fires. The fixed-point guard summon is upstream-
  faithful (upstream discards its own random point)]; SS-11 portal re-seal [FIXED 2ac5554c]; SS-12 Tutor image [FIXED 2ac5554c]; SS-13 Gandling
  arrival [FIXED 2ac5554c]; SS-14 Dawn's Gambit flagged.
- **MC/Onyxia/BWL**: RA-1 Grethok binding [FIXED 2dfdc562]; RA-2 egg accounting reset
  [FIXED 2dfdc562]; RA-3 Nefarian cleanup [FIXED 83c31f48]; RA-6 Scepter clock
  [FIXED 83c31f48]; RA-7 Vael intro [FIXED 83c31f48]; RA-9 rune
  boss-DONE gate [FIXED 6e0a13e6]; RA-10 Cache of the Firelord [FIXED 6e0a13e6 — dormancy
  half rides G-6]; RA-11 Majordomo re-summon on enter [FIXED 6e0a13e6]; RA-12
  Onyxia idle-FAIL tick [FIXED 62ed3aa5]; RA-13 Fireball threat wipe [FIXED 62ed3aa5]; RA-14
  check_in_lair inversion [FIXED 62ed3aa5]; RA-16 restore_state IN_PROGRESS sanitize (all
  raids; Naxx slot done in 58d18ddd).
- **ZG/AQ20**: RB-1 Shade of Jin'do scripts [FIXED ae5ecd38]; RB-2 Hazza'rah illusions ×3
  [FIXED ae5ecd38]; RB-3 Wyvern Sting expire-DoT [FIXED ae5ecd38]; RB-5 Kurinnaxx sand traps [FIXED 93512a2d]; RB-6 Moam mana fiends [FIXED 93512a2d];
  RB-7 Ossirian vulnerability auras [FIXED 93512a2d, aura-142 engine residual]; RB-8 Andorov re-spawn/liveness [FIXED 5957f32a];
  RB-9 last-wave→charge [FIXED 5957f32a]; RB-10 Buru egg hatch at 20% [FIXED 5957f32a].
- **AQ40/Naxx**: RC-1 boss doors [FIXED 450717bb]; RC-2 Eye of C'Thun load-despawn
  [FIXED 458d90f9]; RC-3 Eye respawn on FAIL [FIXED 458d90f9]; RC-6 Bug Trio resets
  [FIXED 450717bb — residual: respawn-by-guid can't raise parked despawns, engine seam];
  RC-7 AQ areatriggers 4047/4052 [FIXED 450717bb — residual: eye-faces-player needs a
  player-aware areatrigger hook];
  RC-9 KT gauntlet free-run [FIXED 58d18ddd]; RC-10 Gluth conveyor [FIXED e3995d8f];
  RC-16 Widow's Embrace [FIXED e3995d8f]; RC-17 Gothik cross-side adds [FIXED e3995d8f];
  RC-18 shackle watchdog [FIXED e3995d8f]; RC-19 KT door seal [FIXED e3995d8f]; RC-11 wing choreography +
  Horsemen chest [FIXED 520bc8b6]; RC-13 restart doors [FIXED 520bc8b6, AQ40 in 450717bb];
  RC-14 Sapphiron re-summon [FIXED 520bc8b6]. Open: RC-15 Sapphiron ice-block LoS
  (live-verify first).

## C. Data-blocks / not-port-gaps
- Jarien & Sothos unreachable in vanilla data (SS); Vectus/Marduk "dark-blue-thing" event in
  neither oracle (SS); Vaelan/Seal pre-quest + Mother's Milk NYI in both oracles (BRS); MC
  flame circles data-block (RA); Hakkar Aspect worldstates never set upstream either (RB);
  DM guard tribute buffs absent in CMaNGOS oracle itself (vmangos has them — candidate for a
  deliberate vmangos-sourced port, see world-buff memory precedent).

## D. Live-verify queue (needs the real 1.12 client)
- Corpse worn-gear rendering after the create-block fold (G-25) — dead player's body shows
  armor to a second observer.
- GO type-11 elevators frozen (LK flagged — crash-sensitive create-block territory, do NOT
  speculate in code).
- Instance graveyard multi-link tie-break vs upstream entrance-distance ranking (F-1).
- GO use-cooldown / goober lock gate / activation visuals (F-3).
- BRD arena waves walking to center; Naxx Sapphiron Frost Breath chain + ice-block LoS
  (RC-15); Razuvious possess bar; KT chains MC behavior.
- Suppression Device pulse cadence after G-14.

## E. Stale docs/ledger corrections queued
- "Naxx FULLY PORTED" ledger claim; Naxx door-restore claim; charm "unported" excuses
  (RC-16); Gothik relay + effect-86 traps ARE implemented (docs lag); ZF End Door
  misattribution (Rust invention vs Weegli barrel); module-doc stale "no engine verb" claims
  (LK-5, MH-4, MH-6, RA-7, RB-9, MID-2, MID-5).
