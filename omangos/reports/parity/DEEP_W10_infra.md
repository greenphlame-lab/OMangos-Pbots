---
area: deep parity W10 — infrastructure and Do-NOT-port re-check
slice: realmd/auth, World lifecycle, config keys and defaults, and every MAPPING.md Do-NOT-port entry
cpp_root: ../mangos-classic
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957
status: FIXED (deep-check minors batch 3, 2026-10-21)
checked: 2026-10-20
---

# Summary

Rust `6f1b4d2e`. Two self-verifying agents, about 0.38M tokens. The orchestrator spot-checked rt-02.

**CONFIRMED: 11** (0 critical, 4 major, 7 minor), of which
1 is a stale Do-NOT-port decision (dnp-01).

The majors:
- an idle shutdown never fires on a bot realm;
- fishing pools never fail (a config default that disagrees with upstream);
- the world never marks its realm offline or online;
- destroying a non-empty equipped bag strands its contents.

**Do-NOT-port decisions: 12 still hold.** Anticheat (movement detectors and Warden are rewritten
later, per MAPPING), Eluna (not in the current oracle), PlayerBot, SOAP/RA, PlayerDump, the character
DB cleaner, PacketLog, the debug commands, the core AuctionHouseBot (opt-in upstream), the extractors,
SoloCraft (gone from the oracle), and the `.server` leaves (ADR 0010). **1 is stale:** the stock
antispam name blacklist for guilds and charters is always on upstream and missing here. Wave 0's
tagging gaps (Transports.cpp, Bag.cpp) are tagging only.

Raw output: `deep_proofs/w10/w10_results.json`.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: [Bag.cpp coverage gap (Bag::IsEmpty consumers) / CMSG_DESTROYITEM] Destroying an equipped bag skips CanUnequipItem: a non-empty bag can be destroyed, which strands its contents [severity: major]
- Lead id: `dnp-02` (DIVERGENCE)
- Difference: Upstream runs CanUnequipItem before destroying anything in an equipment or bag position. That check refuses a non-empty bag (Bag::IsEmpty), unequipping armour in combat, a temporarily-looted item, and logout-in-progress. The port's destroy path has none of these checks. Destroying a full equipped bag deletes the bag and leaves its items pointing at an empty bag slot.
- C++: mangos-classic/src/game/Entities/ItemHandler.cpp:247-257 (HandleDestroyItemOpcode: `if (Player::IsEquipmentPos(pos) || Player::IsBagPos(pos)) { InventoryResult msg = _player->CanUnequipItem(pos, false); if (msg != EQUIP_ERR_OK) { SendEquipError(...); return; } }`). Entities/Player.cpp:9576-9593 (CanUnequipItem: HasTemporaryLoot gives ALREADY_LOOTED; !CanChangeEquipStateInCombat && IsInCombat gives NOT_IN_COMBAT; isLogingOut gives YOU_ARE_STUNNED; `!swap && IsBag() && !((Bag*)pItem)->IsEmpty()` gives EQUIP_ERR_CAN_ONLY_DO_WITH_EMPTY_BAGS). Bag::IsEmpty is Entities/Bag.cpp:174.
- Rust: bin/vanilla-world/src/server.rs:2463-2471 forwards ClientPacket::DestroyItem straight to map.destroy_item. crates/world-core/src/world.rs:64588-64651 (MapState::destroy_item) finds the item by (bag, slot) and removes it, then sends the destroy and deletes the item_instance row. It has no equipment/bag-position gate, no emptiness check on a container, and no combat or loot check. The equip_err constant CAN_ONLY_DO_WITH_EMPTY_BAGS (crates/world-core/src/inventory/equip_err.rs:97) has no reader. The port stores a bag's contents by container SLOT (MAPPING.md:198, character_inventory.bag = 19..22), so the contents keep bag=19..22 after the bag is gone.
- Example: A player has a 16-slot bag with items in equipped bag slot 19 and sends CMSG_DESTROYITEM(bag=255, slot=19, count=0). Upstream answers SMSG_INVENTORY_CHANGE_FAILURE CAN_ONLY_DO_WITH_EMPTY_BAGS and keeps everything. The port destroys the bag, and the 16 items stay in player.items and character_inventory with bag=19. A later bag equipped in slot 19 then 'contains' them, possibly more than its slot count. Likewise, an in-combat CMSG_DESTROYITEM on equipped chest armour succeeds instead of NOT_IN_COMBAT.
- Reachability: Every character with an equipped bag. Not measured: whether the stock 1.12 client checks emptiness itself before sending CMSG_DESTROYITEM. An addon or modified client using PickupBagFromSlot + DeleteCursorItem can always send it, so this is at least an integrity hole.
- Refutation attempt: I looked for an earlier guard. The server.rs dispatch arm calls destroy_item directly. The public MapHandle::destroy_item (world.rs:10649) only enqueues MapCommand::DestroyItem. The in-map destroy_item has no container or combat check. `rg CAN_ONLY_DO_WITH_EMPTY_BAGS` finds only its definition. Sell does have the IsEmpty guard (world.rs sell_item, `container_slots > 0 && items.iter().any(|o| o.bag == item.slot)`), which shows the rule was ported there but not here. Not in BURNDOWN: the destroy-related rows are about other things, and DEEP_W9#F9 is mail/auction of an equipped bag, a different path.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): New client_destroy_item (the opcode handler) in front of the ungated internal destroy_item: CanUnequipItem for equipment/bag positions (ALREADY_LOOTED, NOT_IN_COMBAT with CanChangeEquipStateInCombat exemptions, YOU_ARE_STUNNED while the session's logout countdown runs - passed through the command, CAN_ONLY_DO_WITH_EMPTY_BAGS) and ITEM_FLAG_NO_USER_DESTROY -> CANT_DROP_SOULBOUND. Commit d276ca9e. Test: world::tests::destroying_a_full_bag_worn_armour_in_combat_or_a_totem_is_refused (red shown by mutation to the old pass-through) (RED before, GREEN after).

## F2: [World / shutdown (ShutdownServ idle mode)] Idle shutdown or restart never fires on a realm with playerbots, and ignores players at character select [severity: major]
- Lead id: `rt-01` (DIVERGENCE)
- Difference: The idle wait counts in-world characters, bots included, instead of upstream's socket sessions (active plus queued). On a bot realm the count never reaches zero, so the server never stops. A human at character select or in the login queue does not hold the stop either.
- C++: World.cpp:2063-2067 and :2094-2097: `if (!(m_ShutdownMask & SHUTDOWN_MASK_IDLE) || GetActiveAndQueuedSessionCount() == 0) m_stopEvent = true; else m_ShutdownTimer = 1;`. Only WorldSocket.cpp:571 calls `sWorld.AddSession`. Bot sessions live in sRandomPlayerbotMgr.UpdateSessions (World.cpp Update), outside m_sessions, so bots are never counted. A connected account at character select or in the queue is counted.
- Rust: crates/world-core/src/shutdown.rs `wait_for_empty` loops until `world.online_list().await.is_empty()`. world.rs:17010 `WorldCommand::OnlineList` returns every entry of `online` with `is_bot` set, and nothing filters bots out. `online` only holds characters in the world, not LoginQueue sessions.
- Example: Prod config infra/srv02/omangos/world.toml has `[playerbots] enabled = true` and `min_random_bots = 100`. Run `mangos-admin` shutdown with idle=true (and restart=true) after every human logs off. The countdown runs out, then `wait_for_empty` sees 100 or more bot entries every second forever, and the world never restarts. Reverse case on a bot-free realm: the only human sits at character select and the server stops under them, while upstream waits.
- Reachability: Operator-reachable on prod today. The gRPC ShutdownRequest.idle flag is exposed by bin/mangos-admin/src/main.rs:246/1701, and prod runs bots permanently.
- Refutation attempt: Checked whether bots log out when no humans are online (player-gated pools). Prod sets min_random_bots = 100, so bots stay. Checked whether upstream counts bots: World::AddSession is only called from WorldSocket, so it does not. Checked BURNDOWN: no row covers it. ADR 0010 moves shutdown to gRPC but keeps the idle semantics (ShutdownOptions.idle cites SHUTDOWN_MASK_IDLE).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): wait_for_empty polls new WorldHandle::active_and_queued_session_count (login queue active+queued socket sessions) instead of the in-world online list; test seam WorldHandle::scripted_sessions. Commit 5e5c15da. Test: shutdown::tests::the_idle_stop_counts_client_sessions_not_bots (RED before, GREEN after).

## F3: [Config defaults (SkillFail.Possible.FishingPool)] Fishing pools can never fail: possible_fishing_pool defaults to false, upstream defaults to true [severity: major]
- Lead id: `rt-02` (DIVERGENCE)
- Difference: `SkillFail` derives `Default`, so `possible_fishing_pool` is false, and the generated example config and prod both ship false. Both of upstream's sources default it to true. With false, every failed catch roll next to a fishing hole is turned into a success, so fishing pools never fail at any skill.
- C++: World.cpp:641 `setConfig(CONFIG_BOOL_SKILL_FAIL_POSSIBLE_FISHINGPOOL, "SkillFail.Possible.FishingPool", true);` and mangosd.conf.dist.in:1541 `SkillFail.Possible.FishingPool = 1`. GameObject.cpp:1775-1783 only searches for a fishing hole to rescue a failed roll when the option is false.
- Rust: crates/world-core/src/config.rs:928-941 `#[derive(Debug, Clone, Default, ...)] pub struct SkillFail { ... pub possible_fishing_pool: bool }` gives false. world.rs:51960-51966 `hole_rescued = !success && ready && !config.skill_fail.possible_fishing_pool && lookup_fishing_hole_around(..)`. docs/config/world.example.toml:538 and infra/srv02/omangos/world.toml:538 both have `possible_fishing_pool = false`.
- Example: A character with fishing skill 1 casts into a fishing school in Stranglethorn (zone skill far above 1). Upstream: skill < zone level, so the cast fails and the fish escapes. Port: `success` is false, a hole is within 20 yd so `hole_rescued` is true, and the cast succeeds with pool loot every time.
- Reachability: Every player fishing a pool on the default or prod config.
- Refutation attempt: Ran a script comparing every world.example.toml default with both World.cpp setConfig defaults and mangosd.conf.dist. Other differences either match conf.dist (MiningSteps 0, GM.LogTrade, Corpse.AllowAllItemsShowInMasterLoot), are documented on purpose (MapUpdateInterval 500), or are the same value spelled differently (FogOfWar enums). This is the only gameplay key that disagrees with both upstream sources. No decision, register or BURNDOWN row mentions it.
- Verification: orchestrator: config.rs SkillFail derives Default (false); docs/config/world.example.toml:538 is false; cmangos World.cpp:641 defaults SkillFail.Possible.FishingPool to true
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): SkillFail gets an explicit Default with possible_fishing_pool = true (World.cpp:641); example config regenerated; prod infra repo untouched. Commits 97de95de, 55746dfa. Test: config::tests::a_fishing_pool_can_fail_by_default (RED before, GREEN after).

## F4: [realmd realm list / Master.cpp realm state] The world server never marks its realm offline or online, and never resets population at boot [severity: major]
- Lead id: `rt-03` (DIVERGENCE)
- Difference: Upstream mangosd clears REALM_FLAG_OFFLINE and zeroes population when it starts, and sets OFFLINE when it stops. The port's world server never writes realm.list.flags, and realmd sends the stored flags as they are. While the world server is down or crashed, the realm list keeps showing the realm online with its last population gauge.
- C++: Master.cpp:149 at boot: `UPDATE realmlist SET realmflags = realmflags & ~(REALM_FLAG_OFFLINE), population = 0, realmbuilds = ... WHERE id = realmID`. Master.cpp:277 at stop: `UPDATE realmlist SET realmflags = realmflags | REALM_FLAG_OFFLINE`. AuthSocket::LoadRealmlist sends `realmflags`.
- Rust: Searching for `UPDATE realm.list` finds only bin/realmd/src/admin/db.rs:520 (manual admin edit), world.rs:14193 (allowed_security_level) and world.rs:14278 (population, written only from AddSession/RemoveSession). bin/vanilla-world/src/main.rs neither sets nor clears an offline bit. bin/realmd/src/server.rs `load_realms` and `send_realm_list` pass `l.flags` through with only SPECIFYBUILD masked off, and realmd never checks realm.uptime or the world's gRPC liveness.
- Example: Prod world OOMs or is stopped for deploy, with realm 1 at flags = 96 and population 2.0 from a full evening. A player opens the realm list: upstream shows the realm red 'Offline'; the port shows it online and 'High', and the player gets 'unable to connect'. After restart the gauge stays at its pre-crash value until the first session changes it.
- Reachability: Every world restart, deploy or crash. Memory notes several prod OOM crashes.
- Refutation attempt: Looked for an alternative liveness signal: realm.uptime is written by track_uptime but realmd never reads it, and realm.list.grpc_port is only used by the admin client. ADR 0010, MAPPING 'Do NOT port' and DIVERGENCE_REGISTER say nothing on realm online state. No BURNDOWN row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): New world_core::world::mark_realm_online (clear REALM_FLAG_OFFLINE, population = 0) called right after the world spawns, and mark_realm_offline (set the bit) after the map drain (Master.cpp :149/:277). realmbuilds is not rewritten (client_builds is admin-owned). Commit b0e3efbd. Test: world::tests::the_world_marks_its_realm_online_at_boot_and_offline_at_stop (#[ignore] live DB; red shown with a no-op mutation) (RED before, GREEN after).

## F5: [Anticheat / guild names (MAPPING 'Do NOT port': Anticheat)] The stock antispam blacklist on guild and charter names is always on upstream and missing here [severity: minor]
- Lead id: `dnp-01` (DECISION_STALE)
- Difference: The Anticheat dir has one rule that does not depend on the Anticheat `Enable` switch. Upstream rejects any guild or charter name that contains an entry from the seeded `antispam_blacklist` table. The port has no blacklist at all. The MAPPING row ('Rewritten in Rust in a later phase; absent until then') treats Anticheat as a single opt-in subsystem, so this always-on rule went missing without anyone noticing.
- C++: mangos-classic/src/game/Entities/PetitionsHandler.cpp:100-105 (HandlePetitionBuyOpcode: `if (sAnticheatLib->ValidateGuildName(name))` sends GUILD_CREATE_S / ERR_GUILD_NAME_INVALID and returns before any charge). Guilds/Guild.cpp:114-118 (Guild::Create returns false, which covers petition turn-in and `.guild create`). Anticheat/module/libanticheat.cpp:249-253 (ValidateGuildName = sAntispamMgr.CheckBlacklist). libanticheat.cpp:216-223 (AnticheatLib::Reload, called from World.cpp:1424, always runs sAntispamMgr.LoadFromDB; there is no Enable gate). Antispam/antispammgr.cpp:199-235 (loads `SELECT string FROM antispam_blacklist` and uppercases each entry) and :308-345 (substring match against both the original and the normalized name; with the default NormalizeMask = 0 the match is case-sensitive). sql/base/realmd.sql:272-290+ seeds 211 entries, 93 of them letters only (GOLDPOWER, PVPBANK, MMOLORD, GOLDCOM, NAXXGAMES, OKOGAME, ...). Build check: src/game/CMakeLists.txt:27-30 removes the null Anticheat.cpp when USE_ANTICHEAT is undefined, so the stock build links NamreebAnticheat::AnticheatLib (libanticheat.cpp:1266).
- Rust: crates/world-core/src/world/petition_ops.rs:56-67: petition_buy checks only `petition::name_in_bounds(name, min_charter_name)`. No blacklist exists anywhere: `rg -i 'antispam|blacklist'` over crates/ and bin/ finds only playerbot gear and nav hits. No antispam_* table exists in any Postgres schema (information_schema lists only vanilla.warden_scans).
- Example: A player buys a guild charter named 'GOLDPOWER' (or 'PVPBANK', or any name containing 'MMOLORD'). Upstream answers ERR_GUILD_NAME_INVALID and sells nothing. OMaNGOS sells the charter, and the guild is founded at turn-in.
- Reachability: Any player can buy a charter (CMSG_PETITION_BUY) or turn one in. It only triggers for an all-caps name that contains one of the 93 letter-only seeded strings. That is a narrow set, and gold-seller-shaped by design.
- Refutation attempt: (1) Is it gated by Anticheat `Enable`? No. ValidateGuildName runs on the lib singleton, not on the per-session object, and Reload loads the blacklist unconditionally. (2) Is the stock build the null lib? No. The CMake `if(NOT USE_ANTICHEAT)` removes Anticheat.cpp, the null provider, so the module's GetAnticheatLib is the one linked, and the build tree has Anticheat/module object dirs. (3) Is the table empty in stock? No, realmd.sql seeds it. (4) Already filed? NPC_RECHECK_2026-08-07_services#F7 covers the silent too-short/invalid/exists refusals at buy time, not this blacklist. No BURNDOWN, DIVERGENCE_REGISTER, M4I or UPSTREAM_BUGS row mentions antispam or a blacklist.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): New realm.antispam_blacklist table seeded with upstream's 211 entries. It is loaded at boot into a NameBlocklists OnceLock; a failed load means empty lists, as upstream. A charter purchase answers ERR_GUILD_NAME_INVALID, and GuildRegistry::create refuses a name containing an entry (turn-in and .guild create). Matching is case-sensitive, as with NormalizeMask 0. Commit 30785c09. Test: world::petition_ops::charter_purchase_tests::a_spam_or_reserved_charter_name_is_refused, guilds::tests::a_spam_guild_name_is_not_founded, names::tests::a_guild_name_containing_a_blacklisted_string_is_spam.

## F6: [Transports.cpp coverage gap (ElevatorTransport / GenericTransport passengers)] Elevators (GAMEOBJECT_TYPE_TRANSPORT) never move server-side and never carry passengers, so a rider's server position stays stale [severity: minor]
- Lead id: `dnp-03` (DIVERGENCE)
- Difference: Upstream's ElevatorTransport::Update relocates the elevator object along its TransportAnimation path every tick and moves each passenger with it (UpdatePassengerPositions → PlayerRelocation). The port only ports the MO_TRANSPORT half of Transports.cpp. For an elevator, track_aboard refuses the guid, so a player standing still on a Thunder Bluff or Undercity lift keeps the server position from where they boarded.
- C++: mangos-classic/src/game/Entities/Transports.cpp:442-488 (ElevatorTransport::Create/Update: m_pathProgress from the TransportAnimation info, lerp between nodes, GameObjectRelocation, UpdatePassengerPositions). :504-560 (UpdatePassengerPosition: PlayerRelocation of each in-world passenger to the transport offset). MotionGenerators/MovementHandler.cpp:700-735 (an ONTRANSPORT movement packet looks up the GenericTransport, which includes elevators, and calls AddPassenger).
- Rust: crates/world-core/src/world.rs:29180-29197 (track_aboard): `if guid.high() != Some(HighGuid::MoTransport) { // Elevators (TRANSPORT type) wait on their own slice ... tracing::warn!(...); return; }`. Nothing records an elevator passenger. crates/world-core/src/transports.rs:1-10 covers only big MO_TRANSPORT boats and zeppelins (its header names Transports.cpp's Transport::Update/CalculateSegmentPos, which is the Wave-0 'tagged under TransportMgr' note). `rg -i elevator|TransportAnimation` finds only the create-block data0 comment (update/object_create.rs:148) and the GO type constant (entities.rs:1763). No tick moves a type-11 GO.
- Example: A player boards the Thunder Bluff Mesa Elevator (GO 11898/11899) at the bottom and stands still for the ride. Upstream moves the player's server position to the top along with the lift, so visibility grid, spell and aggro range checks and a logout save all use the top. In the port the server keeps the bottom position until the player sends their next movement packet, and every ONTRANSPORT packet that names the elevator logs a 'boarding not tracked' warning.
- Reachability: Measured in vanilla.gameobject: type-11 spawns include Mesa Elevator 11898 x4, 11899 x4, 47296, 47297 (Thunder Bluff), Undervator 20652/20655 (Undercity), Elevator 152614 x3, Scaffold Cars 149045/149046 x2 and Vator 80023. Thunder Bluff and Undercity are capital-city routes used constantly. The stale position is only player-observable for a rider who stays still, and it corrects itself on the next movement packet.
- Refutation attempt: The 1.12 client sends an absolute position in every movement packet as well as the transport offset, so any moving rider is correct. That limits the effect to riders standing still, hence minor. DEEP_W1_wire#F12 (OPEN) covers only the missing UPDATEFLAG_TRANSPORT and timestamp in the type-11 create block, not the server-side elevator movement or passenger relocation. DEEP_W5#F46 is about boats. No other BURNDOWN row mentions elevators.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-transport @51be1bcc, merged to main): c53d4adf: TransportAnimation.dbc is now loaded and elevator_position ports ElevatorTransport::Update (lerp, v*Matrix3(q), y flip, stationary origin). The map indexes its type-11 objects, and tick_elevators moves them on the create-block clock and carries their riders. An ONTRANSPORT packet that names an elevator records the rider instead of warning. Test: world::tests::an_elevator_carries_its_standing_rider_along_its_animation, transports::tests::an_elevator_node_is_turned_flipped_and_placed.

## F7: [realmd realm list / World::SetInitialWorldSettings] Realm-list icon and timezone ignore the world's GameType and RealmZone, and category is always sent as 0 [severity: minor]
- Lead id: `rt-04` (DIVERGENCE)
- Difference: Upstream's world server writes its GameType and RealmZone into the realmlist row at startup, and realmd derives the per-build realm category from the timezone. In the port the realm type comes only from the admin-edited realm.list.realm_type, which is never synced with `[server] game_type`. realmd hardcodes category 0, so the timezone column is dead.
- C++: World.cpp SetInitialWorldSettings (line 887 of the file): `UPDATE realmlist SET icon = %u, timezone = %u WHERE id = '%u'` with server_type/realm_zone. AuthSocket.cpp:938/1000 `GetRealmCategoryIdByBuildAndZone(_build, RealmZone(timezone))`, RealmList.cpp:85-104 (classic row: zone 2 'United States' gives 1, zone 3 gives 5, and so on).
- Rust: No writer of realm.list.realm_type or timezone outside the admin plane (bin/realmd/src/admin/db.rs:494-524). bin/realmd/src/server.rs send_realm_list `category: 0`. config.rs:244-247 `game_type`/`realm_zone` only drive in-world rules (continent.rs:508, world.rs:72340).
- Example: An operator sets `[server] game_type = 1` (PvP) in world.toml and leaves the realm row at its default realm_type 0. In-world PvP rules apply, but the realm list shows 'Normal'. Upstream advertises PvP automatically. Setting realm.list.timezone = 2 changes nothing on the wire (category stays 0, upstream sends 1).
- Reachability: Operator configuration of any non-Normal realm or non-default zone. Prod currently runs game_type 0 with realm_type 0, so it does not show today.
- Refutation attempt: Checked whether the admin plane is the documented sole owner of realm_type: ADR 0010 says nothing about it, and nothing reconciles the two values.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): At startup the world writes GameType (FFA-PvP is listed as PvP) and RealmZone into realm.list.realm_type and timezone. realmd sends category = GetRealmCategoryIdByBuildAndZone. SUPPORTED_BUILDS now carries each build's major version. Commit 4faa200e. Test: realmd server::tests::the_realm_category_derives_from_the_build_and_the_realm_zone (red seen); world::tests::an_ffa_pvp_realm_is_listed_as_pvp; world::tests::the_world_publishes_its_game_type_and_realm_zone_to_the_realm_list (live, run green).

## F8: [realmd RealmList::UpdateRealms] INVALID realms are listed and disallowed flag bits are not masked [severity: minor]
- Lead id: `rt-05` (DIVERGENCE)
- Difference: Upstream drops realms flagged INVALID (0x01) from the list and masks the flags down to OFFLINE|NEW_PLAYERS|RECOMMENDED|SPECIFYBUILD. The port lists INVALID realms and passes every other bit (INVALID, FULL 0x80, 0x08, 0x10) to the client.
- C++: RealmList.cpp:182 `... FROM realmlist WHERE (realmflags & 1) = 0 ORDER BY name`. RealmList.cpp:202-206 `realmflags &= (REALM_FLAG_OFFLINE | REALM_FLAG_NEW_PLAYERS | REALM_FLAG_RECOMMENDED | REALM_FLAG_SPECIFYBUILD)`.
- Rust: bin/realmd/src/server.rs load_realms: `WHERE $1 = ANY(l.client_builds) AND l.allowed_security_level <= $3 ORDER BY l.id`, with no INVALID filter. send_realm_list: `flags: realm_flag_byte(row.flags) & !REALM_FLAG_SPECIFY_BUILD`.
- Example: An admin sets realm.list.flags = 1 to retire a realm. Upstream hides it. The port still lists it, with the INVALID bit on the wire. Setting flags = 0x80 shows 'Full' in the port, while upstream strips it.
- Reachability: Operator-only, through admin realm edits.
- Refutation attempt: Checked whether the admin plane rejects these bits: admin/db.rs update_realm binds `flags` unvalidated.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): Realms flagged INVALID (0x01) are no longer listed. The flag byte is masked to OFFLINE|NEW_PLAYERS|RECOMMENDED; SPECIFYBUILD is still dropped as before. Commit 4faa200e. Test: realmd server::tests::an_invalid_realm_is_not_listed, server::tests::disallowed_realm_flag_bits_are_masked_off_the_wire.

## F9: [WorldSession::SendMotd] MOTD sends a blank system line for each empty '@' segment [severity: minor]
- Lead id: `rt-06` (DIVERGENCE)
- Difference: Upstream skips empty '@' segments (consecutive or trailing '@'). The port's `motd.split('@')` sends each empty segment as a blank CHAT_MSG_SYSTEM line.
- C++: WorldSession.cpp:877-891: `if (nextpos != pos) { PSendSysMessage(substr) }` and tail `if (pos < str_motd.length())`, so empty segments produce nothing.
- Rust: crates/world-core/src/world/chat_state.rs:132-135 `motd.split('@').filter(move |_| !empty)` only filters a wholly empty MOTD.
- Example: MOTD `Welcome!@@Raid tonight@`: upstream sends 2 lines; the port sends 4 ('Welcome!', '', 'Raid tonight', '').
- Reachability: Any operator MOTD (config `motd` or gRPC SetMotd) with doubled or trailing '@'.
- Refutation attempt: The test a_motd_splits_into_one_line_per_at_segment only covers non-empty segments.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): motd_lines now filters every empty '@' segment (doubled, leading, trailing), per SendMotd's nextpos != pos / pos < length guards. Commit ba701dfe. Test: world::chat_state::tests::empty_at_segments_of_a_motd_send_no_lines.

## F10: [realmd AuthSocket (security flags / token)] Per-account PIN and TOTP authenticator logon (account.token) is not supported [severity: minor]
- Lead id: `rt-07` (DIVERGENCE)
- Difference: Upstream reads account.token. If it is set, the challenge advertises SECURITY_FLAG_PIN (build <= 6141, which covers 1.12.1) or SECURITY_FLAG_AUTHENTICATOR (>= 8606), and the proof checks a TOTP code. The port has no token column and always sends security flags 0, so an operator cannot add a second factor to an account.
- C++: AuthSocket.cpp:500-530 (token reads `securityFlags = SECURITY_FLAG_PIN` / AUTHENTICATOR, grid seed and salt). :596-646 PIN/TOTP check via generateToken/VerifyPinData before verifyVersionAndFinalizeAuthentication.
- Rust: realm.account has no token column (`\d realm.account`). crates/wire/src/login.rs:250-270 `out.push(0); // security flags: no PIN, no matrix, no authenticator`, documented only in that doc comment.
- Example: An admin wants account X to need a PIN. Upstream: set account.token to a base32 secret; the 1.12.1 client shows the PIN grid and logon fails without the right code. Port: impossible, and the password alone logs in.
- Reachability: Operator security feature; upstream only exposes it through direct DB edits.
- Refutation attempt: Not in ADR 0010, M4I 'Intentional divergences', MAPPING 'Do NOT port' or DIVERGENCE_REGISTER. The only mention is a code comment, which is not a decision source.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): New realm.account.token column. The challenge advertises PIN (grid seed 0 + 16-byte salt) for builds up to 6141, or the authenticator for 8606 and later. The proof checks VerifyPinData or the TOTP authenticator answer (count of at most 16, else PinInvalid). Upstream's AsByteArray zero-byte drop and its four-byte refusal to 1.12.1 are fixed and documented as a U?? entry. This is a new feature, so there was no prior failing state. Commit dffcd7fa. Test: auth second_factor::tests (RFC 6238 vectors, PIN proof, grid remap, atoi, security flags), wire login::tests::the_logon_challenge_carries_the_second_factor_tail, realmd server::tests::the_second_factor_owed_follows_the_build_flags_and_token.

## F11: [Operator docs (generated config / gm-commands)] Generated docs for player_limit, strict_version_check and .save are wrong [severity: minor]
- Lead id: `rt-08` (DIVERGENCE)
- Difference: Three operator-facing doc errors. (1) The real PlayerLimit doc paragraph was merged into pet_unsummon_at_mount's doc, and player_limit's own line says 'negative reserves slots for GMs', which contradicts the code (negative means minimum security level). (2) strict_version_check says it rejects builds not in the realmlist, but it is the EXE-hash integrity proof. (3) .save says there is 'no timer' for periodic saves, but PlayerSave.Interval is implemented.
- C++: World::SetPlayerLimit / GetPlayerSecurityLimit (negative = security level). AuthSocket::VerifyVersion (StrictVersionCheck = SHA1(A || exe hash) check). Player::Update m_nextSave (PlayerSave.Interval).
- Rust: crates/world-core/src/config.rs:368-387: the PlayerLimit paragraph sits above `pet_unsummon_at_mount`, and `player_limit` reads 'negative reserves slots for GMs'. The same appears in docs/config/world.example.toml:239-259 and prod world.toml. bin/realmd/src/config.rs:37 'Reject clients whose build is not in `realmd.realmlist`'. docs/gm-commands.md `.save` 'which this port has no timer for', while world.rs:24659 and config.rs:1049 implement PlayerSave.Interval.
- Example: An operator sets player_limit = -1 expecting 'reserve one GM slot', per the doc. Instead the realm is hidden from every player account (allowed_security_level = 1).
- Reachability: Every operator reading the shipped example or prod config.
- Refutation attempt: The docs are generated from these doc comments, so docgen --check passes. The defect is in the source comments.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB/config; write the failing test with the fix.

# Verified-faithful (checked, holds)

- DECISION_HOLDS - Anticheat movement detectors, Warden and chat antispam/silence (MAPPING 'Anticheat: rewritten later'). The stock build does link the real NamreebAnticheat lib (src/game/CMakeLists.txt:27-30 drops the null Anticheat.cpp when USE_ANTICHEAT is undefined). But AnticheatLib::NewSession (libanticheat.cpp:241-247) hands out NullSessionAnticheat unless config `Enable` is true, and that defaults to false (module/config.cpp:68). The reference's own run conf has Enable = 0 and Warden.Enable = 0. Even with the dist conf (Enable = 1), every Movement.*.TickAction is 1 (INFO_LOG) and TotalAction is 0, so the detectors log rather than enforce. Movement.SpeedHack.Enable is loaded (config.cpp:70) but read nowhere. Movement::CheckTeleport is only reached when HandleAnticheatTests returns false, which is after the core has already dropped not-finalized-spline packets (MovementHandler.cpp:813). The port mirrors NullSessionAnticheat: CMSG_WARDEN_DATA is read and acknowledged (server.rs:5335-5350), SpeedChangeAck is effectively true, and IsSilenced is false. Core VerifyMovementInfo is ported at bin/vanilla-world/src/server.rs:3818-3946. Side note: the server.rs:5336 comment says the stock build has 'no USE_ANTICHEAT' and therefore NullSessionAnticheat. The conclusion is right, but the mechanism is the runtime Enable default, not the build flag.
- DECISION_HOLDS - Anticheat `.anticheat` GM command table (Chat.cpp:907), the `.pinfo` SendPlayerInfo line (Level2.cpp:2784) and `.reload anticheat` (Level1.cpp:2270). These are SEC_GAMEMASTER+ reporting on a subsystem that is disabled by default. No player-facing behaviour.
- DECISION_HOLDS - Eluna (game/LuaEngine). The directory does not exist in the current oracle (`ls src/game/LuaEngine` fails), and the WASM mod layer replaces it (ADR 0007).
- DECISION_HOLDS - game/PlayerBot. It is compiled only with BUILD_DEPRECATED_PLAYERBOT, which is forced OFF in several configurations (CMakeLists.txt:328-335), and the game CMake drops PlayerBot/ otherwise. The port carries its own crates/playerbot*.
- DECISION_HOLDS - mangosd SOAP/RA/CliRunnable. Ra.Enable = 0 and SOAP.Enabled = 0 by default (mangosd.conf.dist.in:1717,1724). The console runs the same chat-command handlers. ADR 0010 gRPC admin plane: bin/vanilla-world/src/admin.rs warns when it is bound to a non-loopback address with no auth (:731-735).
- DECISION_HOLDS - CharacterDatabaseCleaner. CleanCharacterDB defaults to 1 (World.cpp:481), but the cleaner acts only on saved_variables.cleaning_flags, and nothing in the oracle sets that (`rg CLEANING_FLAG|cleaning_flags` finds only the reader in CharacterDatabaseCleaner.cpp:36-46). It only deletes character_skills/character_spell rows whose ids are missing from the DBC or spell store. That is DB hygiene with no player-observable effect.
- DECISION_HOLDS - PlayerDump (.pdump load/write). SEC_ADMINISTRATOR only (Chat.cpp:574-575,940), operator tooling. ADR 0010 and dbtool cover the admin side.
- DECISION_HOLDS - PacketLog. PacketLogFile = "" by default (mangosd.conf.dist.in:422). It is a developer capture writer with no gameplay reach.
- DECISION_HOLDS - debugcmds `.debug` family. SEC_MODERATOR+ (Chat.cpp:924). The read-outs are covered by WorldInspectService. The rest is GM-only with no effect on normal play. ToggleTesting/`.debug bg` really is ported (WorldCommand::GmDebugBg, world.rs:11909/17604).
- DECISION_HOLDS - Core src/game/AuctionHouseBot. Opt-in: AuctionHouseBot::Initialize (AuctionHouseBot.cpp:45-52) disables both buy and sell when ahbot.conf is absent. The port substitutes the playerbots AHbot, also off by default. Note: MAPPING's AHBot row names playerbots/ahbot as its source, and the core src/game/AuctionHouseBot dir is not named in MAPPING. That is a tracking gap only.
- DECISION_HOLDS - extractors (contrib/extractor, vmap_extractor, mmap). tools/extractor exists, and nav is all-Rust per ADR 0013/0014.
- DECISION_HOLDS - SoloCraft. `rg -i solocraft|CalculateDifficulty src/game` finds nothing in the current oracle.
- Bag.cpp: the port tags its Bag symbols individually (Bag::SetSlot at update/field_updates.rs:250, Bag::RemoveItem at world.rs:19458, Bag::BuildCreateUpdateBlockForPlayer at world.rs:64817). The IsEmpty guard on the sell path is ported (world.rs sell_item, HandleSellItemOpcode:509). The destroy path is not (see dnp-02).
- `rt-09` In-game .server administration leaves are not ported: The in-game `.server shutdown/restart/idleshutdown/idlerestart/plimit/set motd/exit` commands are not ported. Shutdown, idle, restart, plimit and MOTD go through the gRPC admin plane instead.

# Coverage

- find:dnp: 13 checked-faithful items, 7 not covered (raw JSON)
- find:rt: 19 checked-faithful items, 10 not covered (raw JSON)
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-social @127c2a60, merged to main): The PlayerLimit paragraph is moved onto player_limit (a negative value is a minimum security level, not GM slots). strict_version_check is described as the EXE-hash integrity proof. .save describes the ported PlayerSave.Interval 20 s throttle. Docs regenerated. The prod world.toml lives in the infra repo and still has the old text. Commit fa618db1. Test: docgen --check (doc-comment-only fix; no behavioural test possible).
