---
area: Gossip core — game/Entities/GossipDef.cpp + Player gossip preparation + NPCHandler/QueryHandler gossip opcodes
slice: GossipMenu/PlayerMenu/QuestMenu; Player::PrepareGossipMenu / SendPreparedGossip / OnGossipSelect / GetGossipTextId (both) / GetDefaultGossipMenuForSource / PrepareQuestMenu (menu-embed half); HandleGossipHelloOpcode / HandleGossipSelectOptionOpcode / HandleNpcTextQueryOpcode; SMSG_GOSSIP_MESSAGE / SMSG_GOSSIP_COMPLETE / SMSG_NPC_TEXT_UPDATE / SMSG_GOSSIP_POI
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check minors batch 3, 2026-10-21)
checked: 2026-08-07
---

# Summary
The gossip pipeline (menu build, npcflag/condition filtering, menu-0 fallback, submenu
navigation, window-text selection, script/plugin menu routing, POI, NPC-text query, wire
layouts) is a largely faithful port, and the three previously-reported findings (F1 discount
tier, F2 flight-master suppression, F3 GM bypass) are confirmed fixed in the code. This
recheck found **10 CONFIRMED divergences (2 major, 8 minor)** and **3 flagged** items. The
two majors: `gossip_menu.script_id` (the dbscript upstream fires when the window *opens*,
`Player::GetGossipTextId`) is not loaded or fired anywhere — which orphans the Darrowshire
Spirit talk-credit for quest 5211 and the Naxx Archmage Tarsis sequence — and the
`GetNPCIfCanInteractWith` gate set (interaction distance, target-alive, target-in-combat,
charm/taxi/player-state) is absent from gossip hello and entirely absent from gossip select.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: `gossip_menu.script_id` never fired on window open [severity: major]
- C++: src/game/Entities/Player.cpp:11974-12003 (`Player::GetGossipTextId(menuId, pSource)`) —
  while picking the window text it also records the winning row's `script_id` and then
  `if (scriptId) GetMap()->ScriptsStart(SCRIPT_TYPE_GOSSIP, scriptId, this, pSource, UNIQUE_BY_TARGET)`.
  This runs every time a gossip window with a non-zero menu id opens (`SendPreparedGossip` →
  `GetGossipTextId(menuId, ...)`).
- Rust: crates/world-core/src/npc.rs:128-133 (`struct MenuText { text_id, condition_id }`) — the
  `gossip_menu` loader (npc.rs:248-265) selects only `entry, text_id, condition_id`; `script_id`
  is never read. `NpcStore::menu_text` (npc.rs:851-869) returns only the text id;
  `build_gossip`/`build_go_gossip` (gossip_state.rs:748-793, 897-912) fire nothing on open.
  `ScriptKind::Gossip` dbscripts fire only from the *option-select* path
  (gossip_state.rs:1011-1024, `action_script_id`).
- Difference: opening these menus does nothing upstream-visible. Could not refute: no other
  Rust path fires these ids (`rg ScriptKind::Gossip` = loader + select arm only), and creatures
  8612/10936 are covered by native scripts but 11064/16381 are not.
- Reachability: 17 `vanilla.gossip_menu` rows with `script_id <> 0`. Concrete carriers:
  Darrowshire Spirit 11064 (menu 3141 → dbscript 3141: kill-credit 11064 for quest 5211
  "Defenders of Darrowshire", then despawn; the spirit is summoned via spell 17310 from the
  Relic Bundle chain, item 15209 → spell 18987 → GO 177526) — **quest credit unobtainable**;
  Archmage Tarsis Kir-Moldir 16381 (1 spawn, map 533; menu 7229 → dbscript 722901: npcflag
  toggle, kneel/sit emote beats, SET_GOSSIP_MENU 7228) — the whole sequence dead; plus the
  Silithus Wind Stone menus 6540/6542/6543 (GO gossip) and 5 other flavor rows. Screecher
  Spirit 8612 and Joseph Redpath 10936 are already re-implemented as native scripts
  (crates/content lib.rs:154, :596) — those two are NOT affected.
- Suggested fix: load `script_id` into `MenuText`, have `menu_text` return `(text_id, script_id)`
  of the winning row, and `start_dbscript(ScriptKind::Gossip, ...)` it from
  `build_gossip`/`build_go_gossip`'s callers (player = source, giver = target, UNIQUE_BY_TARGET).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): gossip_menu.script_id is loaded (runtime query, covered by the live-schema test), menu_text_and_script returns the winning row's script, prepare_gossip starts it (player source, giver target). New start_dbscript_unique_by_target (PendingScriptStep now records (kind,id)) gives SCRIPT_EXEC_PARAM_UNIQUE_BY_TARGET; uniqueness mutation-checked. Commits ef181e7a, 4844fa5d. Test: world::gossip_state::tests::the_menu_text_row_starts_its_gossip_script (RED before, GREEN after).

## F2: `GetNPCIfCanInteractWith` gates missing on gossip hello, absent on gossip select [severity: major]
- C++: src/game/Entities/NPCHandler.cpp:330 + :372 — BOTH handlers resolve the creature via
  `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_NONE)` (Player.cpp:2414-2453), which requires:
  player in world / not taxi-flying / not lost-control, `CanInteractNow`
  (Relations.cpp:617-660: player not charmed, alive-or-ghost, shapeshift allows, target alive
  unless INTERACT_WHILE_DEAD, target not charmed, **target not fighting**), and
  `IsWithinDistInMap(this, INTERACTION_DISTANCE)` (5.0f, ObjectDefines.h:25).
- Rust: `gossip_hello` (gossip_state.rs:582) calls `can_interact` (world.rs:59196-59222) which
  checks only: target selectable, has npcflags, ghost-visibility, mutual reaction >
  Unfriendly. No distance, no target-alive, no target-in-combat, no charm/shapeshift/taxi
  gates. `gossip_select` (gossip_state.rs:930-984) performs **no interaction validation at
  all** — only that a menu for that giver is open.
- Difference: a legit client clicking an in-combat questgiver gets the menu (upstream: no
  window); a client that opened a menu and moved away — or a modified client — can execute
  any option (bind inn, open bank, stable list, vendor list via the gossip arm) from
  unlimited range. Could not refute: none of the reached service arms re-checks distance
  (`send_vendor_list` re-checks only `can_interact`; `is_stable_master` likewise).
- Reachability: every gossip NPC; in-combat questgivers (escorts) hit the legit-client case.
- Suggested fix: extend `can_interact` with the `CanInteractNow` gates + an
  `INTERACTION_DISTANCE` check (as loot_state.rs already models it), and call it at the top of
  `gossip_select`.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): New MapState::npc_if_can_interact ports Player::GetNPCIfCanInteractWith whole (taxi, CAN_NOT_REACT_OR_LOST_CONTROL, flag mask, stable-master hunter arm, Unit::CanInteractNow incl. NPC-in-combat/dead/charmed and shapeshift form flags, alive-invisible, INTERACTION_DISTANCE + both combat reaches, 3D). Gossip hello uses it; gossip select (previously ungated) runs it before any dispatch, plus a GetGameObjectIfCanInteractWith gate for GO givers. Commit 012b8bbd. Test: world::gossip_state::tests::a_gossip_pick_from_far_away_opens_no_service, gossip_hello_refuses_a_far_or_fighting_npc (RED before, GREEN after).

## F3: STABLEPET option shown to (and stable list openable by) non-hunters [severity: minor]
- C++: Player.cpp:11607-11610 — `case GOSSIP_OPTION_STABLEPET: if (getClass() != CLASS_HUNTER)
  hasMenuItem = false;` and the direct-opcode path refuses non-hunters in
  `GetNPCIfCanInteractWith` (Player.cpp:2436-2440, STABLEMASTER mask ⇒ hunter only).
- Rust: `build_gossip`'s match (gossip_state.rs:689-711) has no STABLEPET arm — the
  `_ => true` catch-all shows it to every class; `is_stable_master`
  (world/pet_stable.rs:27-38) has no hunter gate either, so the click opens the (empty)
  stable window. Actual stabling is still blocked by `has_live_hunter_pet` (pet_stable.rs:109),
  so no state corruption.
- Reachability: 46 `creature_template` rows with npcflags & (STABLEMASTER|GOSSIP) — e.g. Erma
  (6749), Tharlidun (9976); menu 0 row 12 + menus 5283/6088/6791/9821.
- Suggested fix: `npc::option::STABLEPET => player.class == HUNTER` in the show-match, and the
  hunter gate in `is_stable_master`.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): STABLEPET row hunter-only; show-match now lists the no-check rows explicitly and hides unknown option ids. Commit da0f7e36. Test: world::gossip_state::tests::the_stable_row_is_shown_to_hunters_only.

## F4: BATTLEFIELD option shown regardless of BG level access [severity: minor]
- C++: Player.cpp:11603-11606 — `if (!pCreature->CanInteractWithBattleMaster(this, false))
  hasMenuItem = false;` where that helper (Creature.cpp:1033-1043) returns
  `pPlayer->GetBGAccessByLevel(bgTypeId)` — an under-level player never sees the join row
  (and the msg-path would answer with gossip text 7616/7599/7642).
- Rust: no BATTLEFIELD arm in `build_gossip`'s show-match — `_ => true`; click →
  `send_battlemaster_hello` (world.rs:67017-67029) sends the BG list with no level check.
- Reachability: 24 gossip-flagged battlemasters; any level-9 player at a WSG battlemaster
  (WSG floor 10), level <51 at AV.
- Suggested fix: gate the row on the battlemaster's BG type + `GetBGAccessByLevel` port; the
  too-low branch can stay unported (row hidden covers the reachable path).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): BATTLEFIELD row gated on CanInteractWithBattleMaster (battlemaster bg + new bg_level_ranges from battleground_template). Commit da0f7e36. Test: world::gossip_state::tests::the_battlefield_row_needs_the_battlegrounds_level_range.

## F5: Quest-menu embed bytes: icons, FAILED quests, negative quest level [severity: minor]
- C++: Player.cpp:12050-12084 (`PrepareQuestMenu`) — icons are `DIALOG_STATUS_*`:
  reward-complete → 4, **incomplete → 3**, status AVAILABLE → 2; offerable starts →
  **5** (`DIALOG_STATUS_AVAILABLE`), repeatable auto-complete starts → 4. A FAILED quest
  matches no branch and is not listed. GossipDef.cpp:192 writes `int32(GetQuestLevel())`.
- Rust: world.rs:58516-58562 (`quest_menu_items`) — every in-log quest (`status != NONE`,
  **including FAILED**) → icon 4; every offerable start → icon 2; no auto-complete
  distinction. `quest_level` is stored `u8::try_from(...).unwrap_or(0)` (quests.rs:547) and
  written as `Level32`, so questlevel −1 (quest 9321) sends 0 where upstream sends 0xFFFFFFFF.
- Difference: byte-different `quest_icon` for the two commonest states (available: 5 vs 2,
  in-log incomplete: 3 vs 4) at every questgiver, and failed quests appear in the list.
  Note: the Rust values match vmangos's 1.12 convention — if that oracle was chosen
  deliberately for client rendering, document it; the reference at BASELINE sends 5/3.
- Reachability: every questgiver gossip window / quest list.
- Suggested fix: mirror the reference's DIALOG_STATUS mapping (or record the vmangos choice
  as an acknowledged divergence), skip FAILED, and carry quest_level as i32.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by 4817c4e6 (quest-menu icons, FAILED skip, signed level); verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F6: Quest list ignores the giver's live QUESTGIVER npcflag [severity: minor]
- C++: Player.cpp:11719-11720 — `if (pSource->IsCreature() && canSeeQuests &&
  !((Unit*)pSource)->isQuestGiver()) canSeeQuests = false;` — reads the live
  `UNIT_NPC_FLAGS`, so creatures without flag 0x2 (or with it script-removed) list no quests.
- Rust: `quest_menu_items`/`giver_relations` (world.rs:58403-58415) consult only the
  quest-relation tables; `creature.npc_flags` is never checked on the quest half.
- Difference/reachability: Guard Didier (16226, npcflags=1, starts quest 9165 "Writ of Safe
  Passage") — upstream offers nothing through plain gossip; omangos lists the quest. Also
  breaks the dynamic pattern where a dbscript/EventAI removes the flag (e.g. mid-escort) to
  suppress the offer. 5 template-level carriers; script-toggled cases on top.
- Suggested fix: gate the quest half of `build_gossip` (and `send_prepared_quest`'s gossip
  entry path) on `creature.npc_flags & npcflag::QUESTGIVER`.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Quest half of build_gossip requires the live UNIT_NPC_FLAG_QUESTGIVER. Commit da0f7e36. Test: world::gossip_state::tests::a_giver_without_the_questgiver_flag_lists_no_quests.

## F7: `gossip_menu_option.option_broadcast_text` ignored [severity: minor]
- C++: ObjectMgr.cpp:9307 loads `option_broadcast_text`/`box_broadcast_text`;
  Player.cpp:11677-11689 — when set, the row text comes from
  `BroadcastText::GetText(loc_idx, gender)` (gendered: creature's gender picks `text1`),
  overriding `option_text`, with broadcast-text locales; only otherwise does
  `locales_gossip_menu_option` apply.
- Rust: the loader (npc.rs:273-306) does not select either broadcast column; `build_gossip`
  always serves `option_text` + `locales_gossip_menu_option`.
- Difference: 2178 of ~2500 option rows carry a broadcast id. enUS-visible text diffs on 6
  rows (menu 7208 "Friendly."/"Honored."/… vs "Friendly"/…; menu 1064 double-spacing; menu
  6917 id 3 male-empty/female-"Farewell." gender split), and for non-enUS sessions the
  broadcast-locale chain is bypassed entirely (`locales_gossip_menu_option` ships empty, so
  those 2178 rows have no translation source at all).
- Suggested fix: load the two broadcast ids and resolve them (gendered, own locale table)
  ahead of `option_text`, as `AddMenuItemBct` does.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): option_broadcast_text/box_broadcast_text loaded with broadcast_text forms+locales; rows read BroadcastText::GetText(locale, giver gender) and skip locales_gossip_menu_option (GossipOption::text_for). Commit da0f7e36. Test: world::gossip_state::tests::a_broadcast_text_row_reads_the_givers_gendered_broadcast_form.

## F8: Gossip hello does not pause a waypoint-walking NPC [severity: minor]
- C++: NPCHandler.cpp:337-339 — `if (uint32 pauseTimer = pCreature->GetInteractionPauseTimer())
  pCreature->GetMotionMaster()->PauseWaypoints(pauseTimer);` (per-creature
  `interactionpausetimer` override, world-config default; same call in the other interaction
  handlers).
- Rust: `gossip_hello` (gossip_state.rs:573-617) never touches movement. The config knob
  exists (`config.rs:785 interaction_pause_timer`, default 180000) but nothing reads it; the
  waypoint-pause machinery exists (`escort_state.rs paused`, used by dbscript command 32) but
  is not invoked on interaction.
- Reachability: every waypoint-patrolling interactable NPC — explicitly Zixil (3537, 60 s),
  Warlord Goretooth (9077), Jinar'Zillen (11317), plus the config default for all others.
  The traveling vendor walks away mid-browse.
- Suggested fix: on gossip hello (and the sibling interaction entries), pause the giver's
  waypoint schedule for `creature.interaction_pause_timer.unwrap_or(config)` ms via the
  existing `paused` set + a resume deadline.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by an earlier commit: gossip_hello pauses the giver via InteractionPauseTimer (now MapState::pause_for_interaction); verified by the batch agent at 226bb24c; verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F9: BG spirit guide gossip: missing hello script (2584) + unported SPIRITGUIDE arm [severity: minor]
- C++: scripts/battlegrounds/battlegrounds.cpp:99-103 — `GossipHello_npc_spirit_guide` casts
  SPELL_WAITING_TO_RESURRECT (2584) on the player and returns true (no menu ever shown), so
  Player.cpp:11884-11886's `GOSSIP_OPTION_SPIRITGUIDE` re-prepare arm is dead upstream.
- Rust: `SpiritGuideAi` (content/world_scripts/battlegrounds.rs:25) implements only
  `update` (heal channel) — no `on_gossip_hello`; so `gossip_hello` falls through to the
  default menu, and spirit guides (13116/13117, npcflags=64) match the menu-0 row whose
  literal text is "GOSSIP_OPTION_SPIRITGUIDE". Clicking it lands in `gossip_select`'s
  `other => close + warn` arm (gossip_state.rs:1123-1131) instead of upstream's re-prepare.
- Difference: every WSG/AB/AV ghost who clicks the spirit guide sees a debug-text gossip row
  and no 2584 cast from the gossip path (the revive queue itself still works via
  CMSG_AREA_SPIRIT_HEALER_QUEUE, bg__BattleGroundHandler#F9-fixed).
- Suggested fix: give `SpiritGuideAi` an `on_gossip_hello` that casts 2584 and returns
  handled=true, mirroring the upstream script.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): SpiritGuideAi::on_gossip_hello casts Waiting to Resurrect (2584) player-on-player and returns handled. Commit da0f7e36. Test: content world_scripts::battlegrounds::tests::talking_to_the_spirit_guide_queues_the_ghost_and_shows_no_menu.

## F10: Navigating back to the giver's default menu loses the quest list [severity: minor]
- C++: Player.cpp:11527 — `bool canSeeQuests = menuId == GetDefaultGossipMenuForSource(pSource)
  || forceQuests;` — quest visibility keys on the *menu id*, so a submenu option that routes
  back to the top-level menu shows the quests again.
- Rust: `gossip_select`'s GOSSIP arm calls `prepare_gossip(..., submenu, /*top_level=*/false)`
  (gossip_state.rs:1028-1035) — a boolean fixed at navigation time, so re-entering the
  default menu via an option omits the quest list (and the menu-0 fallback).
- Reachability: the AQ war-effort collection officers, both factions — e.g. Sergeant
  Stonebrow (15383, default menu 6599): 6599 → "What is an Alliance Commendation Signet?"
  (6700) → back-row `action_menu_id = 6599`; upstream re-shows the turn-in quest rows, omangos
  shows an empty-quest window. ~20 menus in the 6696-6714 block share the shape.
- Suggested fix: compute `top_level` inside `prepare_gossip` as
  `menu_id == default_gossip_menu_of(giver)` (keeping the explicit flag as `force_quests`).

# Flagged (needs judgment)
- **SMSG_AREA_SPIRIT_HEALER_TIME not pushed on gossip hello** (NPCHandler.cpp:341-342
  `isSpiritGuide() → SendAreaSpiritHealerQueryOpcode`). omangos answers the client-driven
  CMSG_AREA_SPIRIT_HEALER_QUERY (fixed per bg__BattleGroundHandler#F9), so the timer bar may
  still appear if the 1.12 client self-queries on interaction — needs a live client check
  before calling it a divergence; fix is one send in `gossip_hello`.
- **GO gossip quest-frame keying**: upstream reroutes to the quest frame when
  `!gossipMenu.GetMenuId() && !questMenu.Empty()` (Player.cpp:11766); `build_go_gossip` keys
  on "no surviving options && quests" (gossip_state.rs:869) — differs for a GO whose menu id
  is set but yields zero rows. GO-side gossip is inside the tracked ES-3/RA-4 area (which is
  itself stale, see below), so parking rather than filing.
- **No repo-side golden byte test** pins SMSG_GOSSIP_MESSAGE / SMSG_NPC_TEXT_UPDATE /
  SMSG_GOSSIP_POI: all three are gtker-typed (delegated per MAPPING, not on the known-broken
  list) and were verified field-by-field against GossipDef.cpp/QueryHandler.cpp in this audit,
  but nothing in-tree would catch a crate regression.

# Verified-faithful (checked, holds)
- Constants by number: GOSSIP_OPTION_* 1-17/99 (GossipDef.h:35-53) = npc.rs `option::*`;
  DEFAULT_GOSSIP_MESSAGE 0xffffff (GossipDef.h:31 vs npc.rs:28); UNIT_NPC_FLAG_* classic
  values (Unit.h:509-524 vs world.rs:17440-17452 — the 1.12 values, not the TBC comments in
  GossipDef.h); UNIT_FLAG_UNINTERACTIBLE 0x0200_0000.
- SMSG_GOSSIP_MESSAGE layout (guid, title u32, count, {index u32, icon u8, coded u8, text
  cstr}, quest count, {id, icon, level32, title}) matches GossipDef.cpp:166-203 via gtker;
  SMSG_GOSSIP_POI (flags, x, y, icon, data, name) matches :214-255; SMSG_GOSSIP_COMPLETE
  zero-length via send_raw; SMSG_NPC_TEXT_UPDATE eight pages of (prob f32, two cstrs with
  mutual empty-fallback, lang u32, 3×(delay,emote)) matches QueryHandler.cpp:292-373,
  including the "Greetings $N" unknown-id record and the npc_text_broadcast_text override
  branch (locales=false semantics), and em0_0/em0_1 = delay/emote matches the physical
  column order LoadGossipText consumes via SELECT *.
- Window-text selection: `menu_text`'s "highest satisfied conditionId wins, unconditioned
  only while none accepted" is line-identical to GetGossipTextId(menuId) (Player.cpp:11984-11997).
- Menu-id resolution: template `gossipmenuid` + dbscript SET_GOSSIP_MENU override
  (`override_gossip_menu_id`), menu-0 fallback only for empty top-level menus, npcflag row
  gate, condition gate with GM "(GM ON)" bypass, per-session locale for option text (pinned
  by in-module tests) — all match PrepareGossipMenu.
- Single-option auto-select: classic has NO lone-gossip-option auto-execute (checked
  HandleGossipHelloOpcode + SendPreparedGossip end-to-end); the only auto-open is the
  single-quest quest-frame case, which `send_prepared_quest` reproduces (greeting only for
  >1 quests, matching `MenuItemCount() > 1` with ALWAYS_SHOW_QUEST_GREETING default off).
- Pure questgiver reroute: `npc_flags & GOSSIP == 0 && quests non-empty → quest frame`
  matches SendPreparedGossip:11757-11761.
- Taxi: first-discovery silent learn (prior F2 fix) confirmed at gossip_state.rs:594-615;
  hello-time node learn placement is equivalent — zero flight masters carry a custom menu
  lacking an option_id=4 row (DB check), so learning before menu build is unobservable.
- box_money: exists in the 1.12 schema but upstream comments the read out
  (ObjectMgr.cpp:9373) and the 1.12 wire has no money field — Rust ignoring it is faithful.
- POI on non-GOSSIP options / dbscript on non-GOSSIP options: Rust is laxer than the
  switch placement suggests, but upstream fires `action_script` for ALL option kinds too
  (outside the switch), and 0 rows carry `action_poi_id` on a non-GOSSIP option — no
  reachable difference. Script fires deferred through the same queue in both (order vs the
  service packet unobservable).
- Script-menu routing: no COMPLETE-before-MESSAGE on script page-turns; composed menus'
  db/script index split; stale-plugin-menu eviction on native hello; dead-end gossip row
  credits TalkedToCreature (gossip_state.rs:1052-1055) — all match and are test-pinned.
- Spirit healer option: shown only dead, click re-queued with dead+distance re-check
  (per npc__NPCHandler prior verification); innkeeper/banker/auctioneer/petitioner/
  tabard/taxi click arms match OnGossipSelect's.
- Coded option: trailing CString read and forwarded; upstream equally only hands it to
  scripts (Player::OnGossipSelect ignores it).
- GOSSIP_MAX_MENU_ITEMS cap: max 19 options on any vanilla menu — the missing assert is
  unreachable.
- Menu clamp/close: `CloseGossip` clears state + sends complete; option index past the sent
  rows ignored on both sides (`m_gItems` bounds vs `options.get`).

# Acknowledged divergences
- Prior findings npc__gossip_trainer F1/F2/F3 verified fixed in the current tree.
- Menu state lives per-map in `GossipMenus` instead of a `PlayerMenu` on the session —
  documented owned-service idiom; observable option-index dispatch equivalent.
- SPIRITHEALER click skips the 17251 spell-visual indirection for the same resurrect
  outcome (documented in-code, re-checks dead+distance).

# Deferred (tracked)
- TalkedToCreature quest credit engine-wide: COVERAGE_outbound_opcodes#F2 (but see ledger
  note below — the gossip dead-end arm is now implemented).
- GO-side gossip: DUNGEON_AUDIT_engine_sweep#ES-3 + DUNGEON_AUDIT_raids_a#RA-4 (see ledger
  note — largely implemented now).
- Session locale for gossip strings: LOCALES_missing_layer#F1 (the per-session LocaleText
  machinery now exists for option text/POI/npc_text; the remaining hole is the
  broadcast-text lane, filed here as F7).

# Ledger & tag discrepancies
- BURNDOWN row COVERAGE_outbound_opcodes#F2 ("TalkedToCreature quest credit unported") is
  stale for this slice: `gossip_state.rs:1052-1055` credits the creature on a
  conversation-ending row via `questgiver_ops::talked_to_creature` (world.rs quest_credit),
  test-pinned (`a_conversation_ending_gossip_row_credits_the_creature_it_was_read_from`).
- DUNGEON_AUDIT rows ES-3/RA-4 ("gameobject gossip menus unimplemented") are stale:
  `build_go_gossip` + the GO select/dbscript path (source/target swap included) exist and
  are wired from `npc_hello`'s GameObject arm.
- taxi_state.rs:235 provenance cites "HandleGossipHelloOpcode `IsTaxi()` arm" — classic's
  HandleGossipHelloOpcode has no such arm; the learn lives in PrepareGossipMenu's
  GOSSIP_OPTION_TAXIVENDOR case (Player.cpp:11599-11602). Behavior equivalent (verified
  above), tag should point at PrepareGossipMenu.
- config.rs:785 `interaction_pause_timer` claims to model `InteractionPauseTimer` but no
  code consumes it (see F8).

# Out of scope
- GOSSIP_OPTION_BOT (99) PlayerBot arm — Do-NOT-port; the Rust hides the row like the
  non-bot upstream build.
- SD2 option ids 100-104 — no vanilla data rows; the `other` warn arm covers them.

# Coverage
- C++ symbols in slice: 27 (GossipMenu 9, PlayerMenu 8 incl. quest-list senders, QuestMenu 4,
  Player 6, WorldSession 3 handlers + GetNPCIfCanInteractWith/CanInteractNow as direct
  dependencies). Mapped via tags/inspection: all located; none MISSING as a unit — gaps are
  behavioral (F1-F10). SendQuestGiverQuestDetails/OfferReward/RequestItems bodies checked
  only as far as the menu embed requires (quest-audit territory).
- Delegated (gtker): SMSG_GOSSIP_MESSAGE, SMSG_GOSSIP_POI, SMSG_NPC_TEXT_UPDATE,
  CMSG_GOSSIP_SELECT_OPTION — layouts verified against the C++ writes this audit; no
  repo-side golden test (flagged).
- Data oracles used: vanilla.gossip_menu(_option), creature_template, quest_template,
  dbscripts_on_gossip, npc_text schema, broadcast_text, points_of_interest carriers.
- Tests run: none dispatched (no TEST_CMD); module-level tests inspected (locale, script
  routing, talk-credit pins).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): canSeeQuests = menu_id == default_gossip_menu_of(giver) || force_quests computed in prepare_gossip; QUESTGIVER-row condition failure clears it; GO path gets menu-0 fallback; default menu covers questgiver/goober GOs. Commit da0f7e36. Test: world::gossip_state::tests::navigating_back_to_the_default_menu_shows_the_quests_again.
