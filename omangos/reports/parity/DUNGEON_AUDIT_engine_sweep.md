---
area: cross-cutting engine sweep (dungeon-mechanics audit patterns 1, 3, 4, 6)
slice: dbscripts executor + GameObject::Use dispatch + chest open routes + instance graveyards
cpp_root: ../mangos-classic
baseline: see UPSTREAM_SYNC.md (world-core)
status: FIXED (ES-1..ES-6 all resolved; ES-1/2/3/4/6 verified against the oracle and closed 2026-08-03)
checked: 2026-07-02
---

# Summary

Whole-DB / whole-engine sweep of four proven root-cause patterns. The mechanical P1 sweep
(51 despawn-then-reference candidates across all ten `dbscripts_*` tables) found the *data* is
well-formed — every candidate script despawns an actor only after its last use — but the sweep
surfaced three engine-level divergences that the recent one-off fixes (37b6bc62, 0880cd2d,
5c87eb5b, dfba0d3a) each patched one symptom of. The big one: **every GO-initiated dbscript runs
with (source, target) swapped relative to upstream** — upstream passes the *user* as source and
the GO as target for chest/goober/camera events, guid/template GO-use scripts, and GO gossip; the
port passes the GO as source. The DB rows are flag-tuned to upstream's convention (the same
Obsidion "attack player" step carries flags 0 in `on_quest_start` but flags 3 in the GO-gossip
script, precisely because the endpoint orders differ per trigger), so the reversal silently
no-ops or mis-targets a long list of steps and makes every "chest despawned before its +3s ambush
summon" bug possible in the first place. Second: the buddy resolver only knows creatures — GO
buddies (which upstream infers from the command for 9/11/12/13/27/40/43, plus `BUDDY_BY_GO`,
GO-by-guid, and the `buddy_entry==0 && BUDDY_BY_GUID` case) never resolve, killing ~210 steps
including the Zul'Farrak end-door barrel blast. Third: GO questgiver gossip menus are never
offered at all (Gnomeregan punch cards, BWL Orb of Command, Un'Goro pylons).

**6 CONFIRMED** (1 critical, 4 major, 1 minor), **4 FLAGGED**. P6 graveyard coverage verified
clean for all 26 instance maps (one flagged tie-break nuance).

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## ES-1: GO-initiated dbscripts start with source/target reversed [severity: critical] (pattern 1 + 3)
- C++:
  - `GameObject.cpp:1517` (CHEST) `StartEvents_Event(GetMap(), chest.eventId, user, this)` — source = **user**, target = GO;
    same at `:1645` (GOOBER) and `:1689` (CAMERA).
  - `GameObject.cpp:1448` `ScriptsStart(SCRIPT_TYPE_GAMEOBJECT_TEMPLATE, GetEntry(), spellCaster /*=user*/, this)`;
    `:1464`/`:1487`/`:1661` guid-keyed `SCRIPT_TYPE_GAMEOBJECT` — likewise (user, GO).
  - `Player.cpp:12042-12044`: creature gossip starts `(pSource, this)` but **GO gossip starts `(this /*player*/, pSource /*GO*/)`**.
- Rust: `crates/world-core/src/world.rs`
  - `use_chest` 77806-77812, `use_goober` 72931-72937, `use_camera` 72678: `start_dbscript(ScriptKind::Event, id, object_guid /*source*/, player_guid /*target*/)` — reversed.
  - go-template-use 72494-72500, guid-keyed door/button 72533-72539 and goober 72956-72962: `(object_guid, player_guid)` — reversed.
  - gossip_select 61401-61407: `(giver, player_guid)` for GO givers — reversed (correct for creatures).
- Difference / concrete inputs (data is authored to upstream's convention):
  - `dbscripts_on_gossip` 1045/1047/1049/105001/105002 (Gnomeregan Matrix Punchograph card upgrades, spells 11512/11525/11528/11545/11595), 2187 (Un'Goro pylon Tablet Transcript 15065), 6001 (Orb of Command — BWL teleport 23460): all `cmd 15, flags 4 (SOURCE_TARGETS_SELF)` → upstream the **player** self-casts; in Rust the GO "casts" on itself → nothing happens.
  - `dbscripts_on_go_template_use` 181332-181337 (Midsummer city flames, +1s cast, flags 4), 141812/141857-9 (Stone of Binding, flags 4), 142189 (Inconspicuous Landmark → Cortello's Riddle treasure, flags 4), 176751 (Kodo Bones trap 17960, flags 2 REVERSE — upstream GO casts at player; Rust player casts at GO), 180452/180515 (DMF cannons), 178965 (`cmd 0 TALK`, "Incantation of Celebras - force Player to say" — Maraudon scepter ritual; Rust makes the *GO* talk = no-op).
  - `dbscripts_on_gossip` 1282 step `66000 cmd 26 flags 3` "Obsidion - Attack Player": upstream target resolves to the original source = player; Rust resolves to the Altar of Suntara GO → `begin_attack(Obsidion, <GO>)` no-op. (The sibling `on_quest_start` 3566 copy carries flags 0 and works — proof the data encodes per-table endpoint order.)
  - **The delayed-summon stranding class (pattern 1)**: because Rust makes the GO the event source, `cmd 10 TEMP_SPAWN` needs the GO alive at fire time (`world.rs:45700-45703`), while upstream needs only the player. An emptied chest despawns immediately on loot release (`release_loot`, world.rs:78807-78812) and `despawn_gameobject` removes it from the map (74462), so: Dire Maul North **Ogre Tannin Basket** (event 8175, +5s Gordok Bushwacker), Stratholme **Premium Siabi Tobacco** (5225, +5s Fras Siabi) and **Blacksmithing Plans** (5300/5301), Deadmines **Defias Gunpowder** (619, +3s), **Trelane's** chest/footlocker/lockbox (415/416/417), **Benedict's Chest** (498) all lose their ambush if the chest is emptied within the delay (1-item chests: trivially). Consumable goobers despawn at use, so **Harpy Foodstuffs** (747, +5/25/40s) and **Loose Dirt Mound** (5759, +100ms!) *always* lose their summons; 37b6bc62 only saved non-consumables.
- Reachability: 20 chest-event templates, 12 instance goober-event templates, 20+ GO gossip scripts (see ES-2), all enumerated from the live DB above.
- Why not refuted: verified `StartEvents_Event`'s parameter names (`ScriptMgr.cpp:3410`), the Rust call sites, and the flag arithmetic on both sides for the same DB rows; also verified endpoint order **matches** upstream for spell/creature-death/quest/relay/movement/creature-gossip scripts, so this is specific to GO triggers.
- Suggested fix: pass `(player/user, object_guid)` for chest/goober/camera events, guid + template GO-use scripts, and GO-sourced gossip, exactly as upstream. This also fixes the stranded delayed summons without touching despawn semantics. Do NOT swap creature gossip.
- Resolution: every GO-initiated dbscript passed the GO as source. All six call sites in `crates/world-core/src/world.rs` now pass `(player_guid, object_guid)` — `gameobject_use`'s `ScriptKind::GoTemplateUse` and its DOOR/BUTTON `ScriptKind::GoUse`, `use_goober`'s `ScriptKind::Event` and `ScriptKind::GoUse`, `use_chest`'s `ScriptKind::Event`, and `use_camera`'s `ScriptKind::Event` — matching `GameObject::Use`'s `ScriptsStart(.., spellCaster /*=user*/, this)` (GameObject.cpp:1447-1448, 1463-1465, 1659-1660) and `StartEvents_Event(GetMap(), .., user, this)` (GameObject.cpp:1516-1517, 1640-1646). The creature-vs-GO gossip asymmetry is honoured explicitly in `crates/world-core/src/world/gossip_state.rs`: `let (script_source, script_target) = if giver.is_game_object() { (player_guid, giver) } else { (giver, player_guid) };` per `Player::OnGossipSelect`. Creature gossip is deliberately NOT swapped, so the flag arithmetic the DB rows are tuned to (SOURCE_TARGETS_SELF, REVERSE_DIRECTION) now resolves on upstream's endpoints; the delayed-summon stranding class falls out too, because the surviving player is the source.

## ES-2: dbscript buddy resolution has no gameobject buddies at all [severity: major] (pattern 1)
- C++: `ScriptMgr.cpp:1346-1650` `GetScriptProcessTargets` — buddy block gated on
  `buddyEntry || BUDDY_BY_POOL || BUDDY_BY_GUID`; by-guid resolves `GetGameObject(searchRadiusOrGuid)`
  when `!IsCreatureBuddy()`; by-entry runs a nearest-GO search. `ScriptMgr.h:549` `IsCreatureBuddy()`:
  commands 9/11/12/13/27/40/43 have **GO** buddies; flag 0x400 `BUDDY_BY_GO` forces GO.
- Rust: `world.rs:45503-45540` — gate is `step.buddy_entry != 0` only; by-guid uses
  `self.creature_guids` unconditionally; the search matches `Entity::Creature` only. `flag::BUDDY_BY_GO`
  is declared (dbscripts.rs) but only honoured inside cmd 31 TERMINATE (world.rs:46023).
- Difference / concrete inputs:
  - **Zul'Farrak end-door blast** (`dbscripts_on_creature_movement` 760713, map 209): Weegli casts Create Barrel (works), then `cmd 13 ACTIVATE_OBJECT buddy 141612 flags 1` (the barrel — a TRAP GO, would route to `spring_trap_object`) and `cmd 40` despawn — both steps skip because no creature 141612 exists. The barrel never detonates.
  - `dbscripts_on_spell` 19250 (Scourge structure): `cmd 40 buddy 177668` (SPELL_FOCUS GO) and two `cmd 9 datalong=0 buddy 177669/177670` (upstream: goGuid=0 falls back to the GO buddy, `ScriptMgr.cpp` cmd-9 validation) — all no-ops.
  - ~40 `on_quest_end` "Despawn" rows (996, 998, 4113-4467...) use `flags 23` = `BUDDY_BY_GUID` with `buddy_entry=0` and the GO db-guid in `search_radius` — Rust's `buddy_entry != 0` gate skips resolution entirely, then cmd 40 sees a non-GO target → no-op; the paired `cmd 27 GO_LOCK_STATE buddy 174602...` rows (32 steps) also never resolve their GO.
  - Others: event 1449 (The Binding summoning circles), event 9527 (Sack of Gold), on_relay 20 (Giant Softshell Clam), quest_end 1240/3463 ("desp/reload object"), Dorius 828401/828403 DarkIron GOs.
- Reachability: 210 steps across ~100 scripts (cmd 9: 4, 11: 3, 13: 122, 27: 31, 40: 45, 43: 5 with buddy_entry≠0), plus the `buddy_entry=0 + BY_GUID` rows. Counted from the live DB.
- Suggested fix: mirror `IsCreatureBuddy()` — resolve GO buddies by entry (nearest live GO) and by guid via `gameobject_guids` for the GO-typed commands and `BUDDY_BY_GO`; widen the gate to `buddy_entry != 0 || BY_GUID || BY_POOL`.
- Resolution: same landing as `DUNGEON_AUDIT_brd#BRD-2`, verified here independently. `resolve_script_buddies` in `crates/world-core/src/world.rs` branches on `Step::is_creature_buddy` (`crates/world-core/src/dbscripts.rs`: commands 9/11/12/13/27/40/43 always GO, 31/36/37 follow `BUDDY_BY_GO`) — a byte-for-byte mirror of `ScriptInfo::IsCreatureBuddy` (ScriptMgr.h:549-569) — resolves a by-guid GO buddy through `gameobject_guids` (finding it even while despawned, as `GetGameObject` does), and `resolve_entry_buddies` matches an `Entity::GameObject(go) if !creature_buddy && go.entry == step.buddy_entry` arm, with a `command == 9` extension that also scans `respawn.dormant_objects` / `respawning_objects` so RESPAWN_GAMEOBJECT can raise an unspawned GO. The `wants_buddy` gate in `run_script_step` is now `step.buddy_entry != 0 || step.data_flags & flag::BUDDY_BY_GUID != 0`, admitting the `buddy_entry == 0 && BUDDY_BY_GUID` on_quest_end rows the finding enumerated; `flag::BUDDY_BY_GO` is also read in the cmd-8 proximity search. BUDDY_BY_POOL stays unimplemented and is documented as carrying no classic row.

## ES-3: QUESTGIVER-GO gossip menus are never offered [severity: major] (pattern 3)
- C++: `GameObject.cpp:1491-1504` (QUESTGIVER arm) → `PrepareGossipMenu(this, questgiver.gossipID /*data3*/)` + `SendPreparedGossip` — a GO opens a gossip menu whose options fire services and `dbscripts_on_gossip`.
- Rust: `world.rs:72510-72512` QUESTGIVER → `send_prepared_quest` (61508) which only builds the quest list and returns when `quests.is_empty()`; `prepare_gossip` is never called with a GO giver, and `gossip_select`'s menu state can therefore never hold one.
- Difference: every interactive GO whose function is a gossip option does nothing on use. DB (type 2, `data3` joined to `gossip_menu_option.action_script_id`): Matrix Punchographs A-D (Gnomeregan punch-card quests), Orb of Command (BWL entry teleport), Altar of Suntara (Obsidion event, gossip route), Altar of Hakkar (ST, script 1288 — the statue puzzle itself is natively covered by `AntalarionStatue` content scripts), Northern/Western/Eastern Crystal Pylon (Un'Goro transcripts), Tablet of the Seven, Book "Soothsaying for Dummies", Field Repair Bot 74A schematic, Skeletal Remains of Kariel Winthalus (DM), Wooden Outhouse, Northridge Lumber Crate.
- Reachability: 20 distinct spawned GO templates with action-scripted menu options (query in audit session); several are in-dungeon (Gnomeregan, DM, BWL entrance).
- Suggested fix: in the QUESTGIVER (and goober `data19`, currently 0 spawned) arm, prepare the GO's gossip menu when `data3 != 0`, reusing the creature gossip pipeline; fire the gossip dbscript with (player, GO) endpoints per ES-1.
- Resolution: the QUESTGIVER arm went straight to `send_prepared_quest`, which returns when the quest list is empty, so a GO's gossip menu was never offered. `gameobject_use`'s `entities::go_type::QUESTGIVER` arm in `crates/world-core/src/world.rs` now reads `go.data.get(3)` and, when non-zero, calls `gossip_state::prepare_gossip(self, player_guid, object_guid, gossip_id, true)`, keeping `send_prepared_quest` as the plain-poster fallback — matching `GameObject::Use`'s QUESTGIVER arm `PrepareGossipMenu(this, GetGOInfo()->questgiver.gossipID)` + `SendPreparedGossip(this)` (GameObject.cpp:1491-1504). Field index checked by number: `questgiver.gossipID` is member 3 of the QUESTGIVER struct (GameObject.h:74-86). Combined with ES-1 the action-scripted GO menus now fire their `dbscripts_on_gossip` with (player, GO).

## ES-4: SCRIPT_COMMAND_DESPAWN_SELF despawns the resolved source; upstream despawns the target [severity: major] (pattern 1)
- C++: `ScriptMgr.cpp:2235-2250` — cmd 18 acts on `pTarget` (`((Creature*)pTarget)->ForcedDespawn(...)`), with a legacy swap to `pSource` only when a target exists but is not a unit.
- Rust: `world.rs:45909-45914` — pushes `source` to `pending_despawns` unconditionally.
- Difference: any row with `BUDDY_AS_TARGET` (0x1) and no `REVERSE` despawns the wrong actor. Concrete: `dbscripts_on_quest_end` 2118 ("Plagued Lands: Captured Rabid Thistle Bear - Despawn Creature", +7s, buddy 11836 flags 1) — upstream despawns the bear; **Rust despawns the questgiver** (Tharnariun Treetender, Darkshore) on turn-in. `on_creature_movement` 1091600 ("Winterfall runner - Despawn friend" ×2, flags 1) — Rust despawns the runner itself instead of the two friends.
- Reachability: 8 rows match `command=18 AND flags&1=1 AND flags&2=0 AND buddy≠0` (4 of them also blocked on unsupported spawn-group/string-id buddies, see flagged).
- Why not refuted: the common patterns (flags 7/23, or no buddy with a player target) resolve to the same actor on both sides — checked 496701, 3463, 1282, 3841701 step-by-step; only the flags-1 rows diverge.
- Suggested fix: despawn the resolved *target* when it is a creature, falling back to the source exactly like the upstream legacy branch.
- Resolution: cmd 18 pushed the resolved source into `pending_despawns` unconditionally. The `18 =>` arm of `run_script_command` in `crates/world-core/src/world.rs` now picks the TARGET when it is a creature, falls back to the source only when the target exists but is not a creature and the source is, and skips when neither endpoint qualifies — line-for-line with `SCRIPT_COMMAND_DESPAWN_SELF` (ScriptMgr.cpp:2236-2251: the legacy `if (pTarget && pTarget->GetTypeId() != TYPEID_UNIT && pSource && pSource->GetTypeId() == TYPEID_UNIT) pTarget = pSource;`, then `LogIfNotCreature(pTarget)`, then `((Creature*)pTarget)->ForcedDespawn(despawnDelay)`). The delay still comes from `datalong[0]`. The flags-1 rows the finding named (quest_end 2118's Rabid Thistle Bear, creature_movement 1091600's Winterfall friends) now despawn the buddy, not the questgiver/runner.

## ES-5: chests opened by Opening/lockpick never spring their linked trap [severity: major] (pattern 4)
- C++: `Spell::SendLoot` (CHEST) → `GameObject::Use` → chest arm `GameObject.cpp:1511` `TriggerLinkedGameObject(user)` before the event/loot — the trap fires however the chest is opened.
- Rust: the linked-trap trigger lives only in the interact path (`gameobject_use`, world.rs:72504-72506). The Opening/lockpick/key path (`open_lock` 77717 → `use_chest` 77796) fires the `data6` event and GO_ACTIVATED but not the `data7` linked trap. The 1.12 client opens chests by casting Opening (never raw `CMSG_GAMEOBJ_USE`), so the trap effectively never fires for these.
- Reachability: 27 locked+trapped chest templates, 300+ spawns: Blood of Heroes (158 spawns, WPL/EPL — the ambush *is* the mechanic), Serpentbloom (39, Wailing Caverns quest herb), Resonite Crystal (178104-6), Twilight Tablet Fragment, Kodo Bones, Pamela's Doll pieces, Chalice of Elune, Bauble Container...
- Suggested fix: move the `TriggerLinkedGameObject` call into `use_chest` (both routes converge there), matching the upstream chest arm ordering (trap, then event, then loot).
- Resolution: **FIXED** 2026-07-02 — `open_lock`'s CHEST route now runs the *full* `gameobject_use` pipeline instead of the `use_chest`+`open_chest_loot` subset: the routing rides the new pure `open_lock_route` (`world.rs:84627`, per `Spell::SendLoot`'s type switch), and on skill-gate success `open_lock` tails into `self.gameobject_use(caster, target)` (`world.rs:77957-77964`). Both routes converge on one implementation, so the `data7` linked trap (`trigger_linked_trap` in `gameobject_use`'s pre-switch block) now springs on Opening/lockpick opens, exactly once, in the upstream order (trap → data6 event → loot). Regression tests: `open_lock_routes_a_chest_through_the_full_use_pipeline` + 4 siblings (`world.rs:87074+`) pin the SendLoot routing table.

## ES-6: goober pageId (SMSG_GAMEOBJECT_PAGETEXT) unimplemented [severity: minor] (pattern 3)
- C++: `GameObject.cpp:1626-1631` — goober with `pageId` (data7) sends `SMSG_GAMEOBJECT_PAGETEXT` so the client opens the page window.
- Rust: no `SMSG_GAMEOBJECT_PAGETEXT` anywhere in world-core/wire (item pages exist; GO pages don't); `use_goober` has no page/gossip branch.
- Reachability: 2 spawned templates — The Lay of Ameth'Aran / The Fall of Ameth'Aran (Darkshore lore stones, quest 954's flavor; the quest credit itself flows through the goober credit path and works).
- Suggested fix: send the two-field packet (guid) from `use_goober` when data7 ≠ 0, mirroring the upstream priority page-over-gossip.
- Resolution: `SMSG_GAMEOBJECT_PAGETEXT` existed nowhere in world-core or wire. `use_goober` in `crates/world-core/src/world.rs` reads `object.data[7]` and, when non-zero, sends `SMSG_GAMEOBJECT_PAGETEXT { guid: Guid::new(object_guid.raw()) }` to the user ahead of the goober's spell/event/credit chain — matching `GameObject::Use`'s GOOBER arm, which writes an 8-byte packet carrying only the GO guid (GameObject.cpp:1626-1631). Field index checked by number: `goober.pageId` is member 7 of the GOOBER struct (GameObject.h:162-185). Upstream's `else if (info->goober.gossipID)` sibling stays unimplemented, which is safe: live DB 2026-08-03 counts ZERO spawned type-10 templates with `data19 != 0`.

# Flagged (needs judgment)

- **F-1 (P6) Instance graveyard multi-link tie-break.** `entities::entrance_graveyard` picks
  `LIMIT 1` ordered only by faction-match; upstream `GraveyardManager::GetClosestGraveyardHelper`
  (GraveyardManager.cpp:82-98) ranks cross-map candidates by 2D distance to
  `instance_template.ghostentrance{x,y}`. Zones with two links: SFK 209 (safe locs 97 vs 149),
  BFD 719 (92 vs 512), Scholomance 2057 (629 WPL vs 869 Caer Darrow), Deadmines 1581 (4 vs 389).
  A ghost can be sent to the far graveyard nondeterministically. Fix is cheap (the DB has the
  entrance coords) but needs a decision on whether to replicate the exact 2D ranking. live-verify.
  Resolution: not an upstream bug; the 2D entrance ranking is upstream's intended rule and is now
  ported (`closest_entrance_graveyard`, graveyard_db.rs, fixed in 5c0740eb for
  DEEP_W7_character_lifecycle#F4), so the far graveyard is no longer picked by row order.
- **F-2 (P3) SPELLCASTER `partyOnly` (data2) ignored** (`use_spellcaster`, world.rs:72615 doc'd
  as follow-up but untracked in any ledger). 0 static spawns; reachable only via player-summoned
  GOs — mage city portals 176296/176497-176501 and the Maraudon scepter portal 178404 — where the
  port also has no GO-owner tracking, so any bystander can take another group's portal. Needs the
  GO-owner infrastructure to fix faithfully; harmless-permissive today.
- **F-3 (P3) GO use-cooldown, goober lock gate, goober activation visuals.** `GameObject::Use`'s
  top-of-function `GetCooldown()` gate, the goober lock check (ZF gong's Sacred Mallet lock 459 —
  already acknowledged in 37b6bc62's commit message), and the goober `GO_STATE_ACTIVE` /
  custom-anim + auto-close swing (`GameObject.cpp:1608-1620`) are all absent — gongs re-ring
  freely and don't animate. Partly acknowledged; the visual part needs a live client check.
- **F-4 (P1) Despawned spawns become unresolvable to later script steps.** `despawn_creature`
  (59306) / `despawn_gameobject` (74462) remove the entity from the map, while upstream keeps a
  respawn-pending static spawn in the object store (`Creature::ForcedDespawn` → `RemoveCorpse`,
  Creature.cpp:1996; GOs stay in-world despawned), so upstream scripts can still address them by
  guid. After ES-1's endpoint fix, **no current DB row hits this** (the mechanical sweep's other
  51 candidates were all refuted case-by-case), but it is the latent engine-semantics gap behind
  both prior one-off fixes and will bite future ports (e.g. cmd 41 RESPAWN + BUDDY_IS_DESPAWNED
  patterns, 0 rows today). Fix would be architectural (dormant-entity store already exists for
  script-spawned GOs); judgment call on cost vs. latent risk.
- (sub-item of ES-2, listed for sizing) Unsupported buddy modes with data presence:
  `ALL_ELIGIBLE_BUDDIES` 0x200 (19 steps — port picks one nearest instead of all),
  `BUDDY_BY_SPAWN_GROUP` 0x100 (4 steps — Aged Kodo caravan despawns), `BUDDY_BY_STRING_ID` 0x800
  (1 step), `BUDDY_BY_POOL` 0x080 (0 steps). The by-guid creature buddy also skips upstream's
  alive-check (dead buddy should skip the step).

# Verified-faithful (checked, holds)

- **P1 mechanical sweep**: all 51 despawn-then-later-step candidates enumerated (SQL over all ten
  tables); each was either refuted step-by-step (496701 Hendel, 3841701 Jezelle summoning class,
  1282/3566 Obsidion archaeologist despawns, 3463 Kalaran swap, 8447 Remulos — despawned buddies
  are never referenced afterwards) or reduced to ES-1/ES-2/ES-4 engine causes. No pure data bug.
- Rust cmd-18 flag arithmetic for the common patterns (flags 7, 23, 4) resolves the same despawnee
  as upstream — checked against `GetScriptProcessTargets` order (AS_TARGET → REVERSE → SELF).
- Endpoint order for non-GO triggers matches upstream: spell (caster, target — SpellEffects.cpp:1532),
  creature death (victim, killer — Unit.cpp:1410), quest start/end (giver, player — Player.cpp:12818),
  creature gossip (creature, player — Player.cpp:12042), creature movement (creature, self/escortee),
  relay (source, target).
- `use_chest` (dfba0d3a) is reached from both the interact arm (72514) and the Opening/lockpick/key
  spell path (open_lock 77786; keys and Pick Lock both land in effect `OPEN_LOCK`/`OPEN_LOCK_ITEM`
  → open_lock, world.rs:38353); the `data6` event + GO_ACTIVATED fire on every route. The
  DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER `Spell::SendLoot` → `Use()` redirect exists (77725-77735).
  All 20 chest-event and 12 instance goober-event templates enumerated.
- SUMMONING_RITUAL (5c87eb5b): ownerless first-user flow matches `GameObject.cpp:1794-1851`
  (m_firstUser, castersGrouped group gate, reqParticipants incl. summoner, persistent data3);
  the warlock owner path is intact. No sibling regression.
- MEETINGSTONE: level band on both user and target, same-group + selection gates match
  `GameObject.cpp:1883-1911`; spell 23598.
- FISHINGNODE: owner-gated (`use_fishing_node` world.rs:51100 `owner != player_guid` return)
  matching `GetOwnerGuid()` check at GameObject.cpp:1700; fishing-hole redirect + depletion present.
- TRAP: ownerless trap casts from/on the victim — upstream's `owner ? owner : user` collapses to
  the same for DB spawns; charges/cooldown handled (`arm_trap_cooldown`).
- CAMERA: data1 cinematic + data2 event match the camera struct (GameObject.h); only the endpoint
  order (ES-1) diverges.
- GENERIC / DOOR / BUTTON / QUESTGIVER / CHAIR arms match their upstream switch arms (BG button
  intercept present via `bg_intercept_go_use`; linked-trap indices data3/data7/data2/data12
  verified against `GetLinkedGameObjectEntry`).
- Goober quest-gate ordering (upstream `break` skips reward+guid-script+spell; Rust gates only the
  credit): **unreachable** — 0 spawned goobers with `questId>0` and a spell or guid script (DB).
- Goober gossipID (data19): 0 spawned templates → no finding.
- Deliberate no-op commands (2/4/5/21) and unported rare commands (19/30/33/41/46/49/50/55) have
  zero DB rows — faithful by unreachability; cmd 27/43 implemented but GO-buddy-blocked (ES-2).
- **P6 graveyard coverage**: parsed AreaTable.dbc for all 26 instance maps; every reachable
  instance zone has a `game_graveyard_zone` link — 209, 717, 718, 719, 491, 722, 721, 1337, 1417,
  796, 1176, 2057, 1977, 2017, 2100, 2437, 2557, 2677, 2717, 3428, 3429, 3456, and the map-0
  areas 1583 (LBRS/UBRS), 1584 (BRD), 25 (BRM) → safe loc 636; Onyxia 2159 has per-faction links
  (631/189). Deadmines' unlinked zones (206/207/208/210/1579) are legacy "Unused" areas — the live
  areas 1581/1582 resolve to linked 1581. `area_zone`'s single-level parent walk suffices (vanilla
  AreaTable nests once). No instance map has on-map `world_safe_locs` rows, so the ad7ded5d/8650ea34
  fallback always engages; no map-link (`link_kind=1`) rows exist, so ignoring `link_kind` is
  currently harmless. Default-graveyard fallback (safe loc 4/10) matches `GetClosestGraveYard`.

# Acknowledged divergences

- 37b6bc62's commit message already flags the un-ported ZF gong re-summon gate + Sacred Mallet
  lock (folded into F-3).
- `use_spellcaster`'s doc comment declares partyOnly/charges a follow-up (F-2) — but no ledger
  entry tracks it (see below).

# Deferred (tracked)

- None of the in-scope gaps appear in UPSTREAM_SYNC.md's partial-port notes for world-core;
  nothing to list.

# Ledger & tag discrepancies

- `use_spellcaster` partyOnly/charges follow-up exists only as a code comment (world.rs:72609-72614),
  not in UPSTREAM_SYNC.md — untracked gap.
- `crates/world-core/src/dbscripts.rs` documents `flag::BUDDY_BY_GO` as supported ("commands that
  accept either") but the resolver never reads it (only cmd 31 does) — the doc overstates coverage.

# Out of scope

- None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in slice).

# Coverage

- P1: all ten dbscripts tables swept mechanically (despawn cmds 18/40 × later steps; cmd-18 flag
  divergence; unsupported buddy-flag census; chest/goober event delay census). Executor read:
  `start_dbscript`/`tick_dbscripts`/`run_script_step` (world.rs:45432-46601) vs
  `ScriptMgr.cpp` `HandleScriptStep`/`GetScriptProcessTargets`/`ExecuteDbscriptCommand`.
- P3: every arm of the Rust `gameobject_use` dispatch (72435-72563) + helpers compared against
  `GameObject::Use` (GameObject.cpp:1419-1993): DOOR, BUTTON, QUESTGIVER, CHEST, GENERIC, TRAP,
  CHAIR, SPELL_FOCUS, GOOBER, CAMERA, FISHINGNODE, SUMMONING_RITUAL, SPELLCASTER, MEETINGSTONE,
  FISHINGHOLE (via bobber). FLAGSTAND/FLAGDROP are BG-intercepted upstream-equivalently.
- P4: open routes traced: interact, Opening spell, Pick Lock, key items (all → effect 33 →
  `open_lock`), dbscript ACTIVATE_OBJECT (cmd 13 arm), plus linked-trap and event coverage per route.
- P6: AreaTable.dbc parsed (1081 records); `game_graveyard_zone` (190 rows) + `world_safe_locs` +
  `instance_template` cross-checked for all 26 instance maps and both factions.
- Tests run: none available for these paths (read-only audit; no TEST_CMD supplied).
