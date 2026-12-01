# Playerbot `World` surface audit — stubbed in-map actions

**Date:** 2026-06-20 · **Branch:** `playerbots/phase-a`

## Progress

Wiring the surface subsystem-by-subsystem (each: new `MapAccess` seam method(s) on `MapState` over
the real-player handler + `NativeWorld` override, gate-green, one commit):

- [x] **Reads** — `is_mounted`, `has_pet`, `knows_spell`, `get_unit_level`, `get_player_position`,
  `unit_kind`, `bot_item_count`.
- [x] **Vendor** — `sell_item`, `sell_grey_items`, `has_sellable_items`, `buy_from_vendor`,
  `repair_all`. (`get_item_info` deferred — needs an item-name source.)
- [x] **Loot** — `open_loot`, `take_all_loot` (solo creature corpses). (`loot_gameobject` + the
  group-roll trio deferred.)
- [x] **Social/chat** — `emote`, `do_text_emote`, `whisper`, `tell_player`, `bot_greet_nearby_player`.
  (`tell_addon`/`send_group_addon`/`bot_broadcast_random` deferred.)
- [x] **Group** — `accept_group_invite`, `invite_to_group`, `leave_group`, `give_leader`,
  `accept_ready_check`, `group_set_target_icon`, `find_dead_party_member` (routed through the world
  loop's `GroupRegistry` via the map task's `WorldHandle`).
- [x] **Mount/taxi (partial)** — `get_random_point_nearby`, `nearest_taxi_node_pos`. (`mount_up`,
  `dismount`, `bot_jump`, `take_taxi_toward` deferred — player mount-state / jump / taxi-pathing
  infra.)
- [x] **Runtime pets (partial)** — `pet_is_alive`, `pet_health_pct`, `pet_attack`. (`cast_pet_spell`,
  `summon_pet`, `revive_pet`, `feed_pet` deferred — pet cast pipeline + lifecycle.)
- [x] **Death/resurrection (partial)** — `release_spirit`, `reclaim_corpse`, `accept_resurrect`,
  `get_corpse_position`. (`use_spirit_healer` + `accept_summon`/`summon_to_player` deferred.)
- [x] **Equipment (partial)** — `equip_item`, `unequip_item`, `destroy_item`, `bot_weapon_enchanted`.
  (`equip_better_bags`, `auto_equip_upgrades` deferred — item-level comparison.)
- [x] **Bank (partial)** — `bank_deposit_item`, `bank_withdraw_item` (banker in range). (`bank_deposit`
  / `bank_withdraw` bulk heuristics deferred.)
- [x] **Mail (partial)** — `bot_mail_take_all`, `bot_mail_take_index` (mailbox in range). (`mail_item_to_master`
  / `send_mail_item` deferred — random bots are masterless.)
- [x] **Duel/trade** — `accept_duel`, `decline_duel`, `duel_state`, `accept_trade`, `trade_add_item`.
- [x] **Gathering (reads)** — `has_gathering_skill`, `get_spell_craft_item`. (`gather_node` done via
  gossip/GO; `start_fishing`/`update_fishing` deferred — fishing lifecycle.)
- [x] **Gossip/GO** — `gossip_hello`, `interact_npc`, `use_gameobject`, `gather_node`,
  `gameobject_position`, `nearby_gameobject_by_entry`. (`use_nearby_quest_object` deferred.)
- [x] **Quests (partial)** — `turn_in_quest`. (accept/abandon/is-grey/share/relation reads deferred —
  need the questgiver-relation lookup + grey formula + log-slot mapping.)
- [x] **Battleground (read)** — `is_in_battleground`. (`queue_bg`/`accept_bg_invite` deferred — need a
  bg_type / the pending invite's type, the BG-fill manager feature; `capture_bg_objective`/
  `get_bg_objective` deferred — BG-specific objective gameobjects.)
- [x] **Combat reads/actions** — `get_nearby_enemies`, `get_attackers`, `interrupt_own_cast`,
  `get_quest_log`, `bot_is_behind`, `bot_is_at_flank`, `can_attack`, `is_attackable`, `is_unit_cc`,
  `is_casting_interruptible`, `use_trinket`, `auto_shoot` (idempotent ranged auto-repeat),
  `potion_cooldown_ready`, `use_emergency_potion`. (`find_potion_in_bags` buff/utility-elixir
  classification, `add_aura`, `find_dispellable_target`, `bot_active_totem_mask` deferred.)
- [x] **More reads/actions** — `get_durability_pct`, `reputation_rank`, `pet_happiness`,
  `add_aura`, `remove_aura`, `set_facing`, `bot_remove_spell`, `get_nearby_npcs`,
  `get_nearby_gossip_npcs`, `gameobject_distance`, `bot_get_learned_skills`,
  `bot_get_reputation_list`. (`get_nearby_lootable`/`get_nearby_gatherables`,
  `bot_get_inventory`/`equipped`/`bank`/`mail` lists, `get_spell_name`/`get_item_info`/`resolve_*`
  name lookups deferred.)
- [x] **Item/spell lookups + list reads** — `get_item_info`, `resolve_item_by_name`,
  `get_spell_name`, `resolve_spell_by_name`, `bot_get_inventory`, `bot_get_equipped`,
  `bot_get_bank_items`, `bot_get_mail_items` (the full item-list family). (`resolve_player_by_name`
  cross-map directory, `bot_mail_summary` deferred.)
- [x] **Weapon read** — `bot_equipped_weapon_subclass` (in-memory item subclass for main/off/ranged).
- [ ] **AH bot** — `ah_post`, `ah_bid` deferred: a genuine economic-AI feature (auctioneer
  interaction + the AH price-mirror + which-item/which-auction decisions), not handler reuse. The
  deferred AH-mirror sub-project.

### First pass complete

Every audit subsystem has had its cleanly-reusable methods wired (16 slices). The remaining stubs
are the *infrastructure* gaps noted per slice above — each is a follow-up that needs new mechanics
(player mount-state, pet cast/lifecycle, fishing, questgiver relations, BG objectives, the AH-bot
economy), not a handler to reuse. The bot's core in-map interaction loop (talk, vendor, loot, gear,
group, pet basics, death recovery, bank, mail, duel/trade, gather, quest turn-in) is functional.

### Second pass — combat + reads + lookups (this session)

A further wave wired everything that was either a sibling-seam delegate, a pure in-memory read, or a
cold-path DB lookup mirroring an existing query: melee positioning (`bot_is_behind`/`at_flank`),
hostility/CC/interrupt reads (`can_attack`/`is_attackable`/`is_unit_cc`/`is_casting_interruptible`),
item-use combat (`use_trinket`, `auto_shoot`, `potion_cooldown_ready`, `use_emergency_potion`),
aura/orientation/spellbook actions (`add_aura`/`remove_aura`/`set_facing`/`bot_remove_spell`),
nearby-NPC flag scans + `gameobject_distance`, the durability/reputation/pet-happiness reads, the
skill/reputation/inventory/equipped/bank/mail list reads, the item/spell name lookups + resolves,
and `bot_equipped_weapon_subclass`. Detector count of real-stub-and-AI-called methods fell 73 → 54.

### Third pass — totems, scans, rolls, group reads (this session)

The last wave of clean reuse: `bot_active_totem_mask` (live totem-slot bitmask, slot→element
ordering verified against upstream `EffectSummonType`), `bot_mail_summary`, `find_food_drink_in_bags`
(in-memory spell-category match), `get_nearby_lootable` (dead-with-loot scan), `get_nearby_gatherables`
(CHEST + herbalism/mining `Lock.dbc` filter — completing the `get_nearby_*` family),
`get_tank_position` (existing `group_get_tank` + `unit_position`), and `get_pending_roll_count` +
`cast_loot_roll` (the explicit-vote group-roll path). Detector fell 54 → ~46.

The remaining stubs are genuine infrastructure features, not handler reuse, and several are coupled:
- **gear-evaluation cluster** — `auto_equip_upgrades`, `equip_better_bags`, `auto_loot_roll`,
  `buy_quest_items`, `find_potion_in_bags` (buff/utility classification): all need item-usability /
  upgrade scoring.
- **cross-map registry reads** — `get_unit_with_raid_icon`, `resolve_player_by_name`, the
  `factory_*guild*` cluster: reach the world loop via `script_services.world`, Phase-G-gated.
- **mount** (`mount_up`/`dismount`): DONE after merging main's mount model (aura_side_effects on
  SPELL_AURA_MOUNTED). `mount_up` uses a bag mount item; `dismount` removes the mount aura.
- **terrain** (`is_indoor`): DONE after merging main's namigator indoor query (`NavMap::is_indoors`).
  `World::is_indoor` became `&mut self` (the nav query lazily loads its tile).
- **BG objectives** (`accept_bg_invite`/`queue_bg`/`capture_bg_objective`/`get_bg_objective*`),
  **fishing lifecycle** (`start_fishing`/`update_fishing`), **taxi/travel** (`take_taxi_toward`/
  `cross_continent_travel`/`find_travel_dests`), **pet lifecycle** (`summon_pet`/`accept_summon`),
  **routing** (`use_spirit_healer`/`use_meeting_stone`), **bank bulk** (`bank_deposit`/`withdraw`),
  **AH economy** (`ah_post`/`ah_bid`), **config-driven world buffs** (`get_needed_world_buffs`),
  **jump** (`bot_jump` — needs a jump-movement broadcast), **marker summon**
  (`bot_summon_marker_creature` — async creature load races the scale set), **addon chat**
  (`tell_addon`/`send_group_addon` — no `CHAT_MSG_ADDON` wire path), **random chatter**
  (`bot_broadcast_random` — needs the `ai_playerbot_texts` seed + General-channel posting),
  **masterless mail** (`mail_item_to_master`).
- **classic no-ops to leave** — `bot_runes_ready_mask`, `lfg_join`/`lfg_accept`, `bot_cheat_mask`,
  `debug_dump_state`.

### Fourth pass — post-merge mount/indoor + escort + host logs (this session)

After merging main: `mount_up`/`dismount` (main's `SPELL_AURA_MOUNTED` model), `is_indoor` (main's
`NavMap::is_indoors`, made `World::is_indoor` `&mut self`), `active_escort_npc` (map-local `escorts`
scan), and `bot_write/append/read_log_file` (host-side file I/O with a path-traversal guard, unit
tested). Detector fell ~46 → ~40.

### Fifth pass — gear-evaluation cluster + world-buff refactor (this session)

The "AI-layer decisions" bucket turned out to be **metadata/quality-based, not stat-weight-based**, so
all four gear methods are world-core seam reads after all: `auto_equip_upgrades` (quality+item-level
over worn, gated by `inventory::usable_by` for class/race/level/proficiency), `equip_better_bags`
(largest spare backpack bags into empty bag slots, `container_slots` in memory), `auto_loot_roll`
(need a usable upgrade / greed uncommon+ / pass, via `item_template` metadata + the real
`record_loot_roll`), and `find_potion_in_bags` (buff vs utility by the on-use aura; vanilla lumps
potions/elixirs at subclass 3, confirmed against the DB). `get_needed_world_buffs` was the one true
AI-layer case: it is now computed in the `ApplyWorldBuffs` tick from `config::world_buffs` +
`has_aura`, and the `World` stub removed. Detector fell ~40 → 35. Plus `active_escort_npc` (map-local
`escorts` scan) and `bot_write/append/read_log_file` (host-side, path-guard tested).

### Sixth pass — registry reads + routing + fishing (this session)

The cross-map registry reads turned out deadlock-safe (the world loop answers them from its own
state with no map-task callback; `block_in_place` lets it run while the map task blocks): a
request→reply `WorldCommand` pattern now backs `resolve_player_by_name` (whisper directory) and
`get_unit_with_raid_icon` (group registry markers). `use_spirit_healer` (the spirit-healer npc-flag
is 0x20, distinct from REPAIR's 0x4000 — confirmed upstream) and `use_meeting_stone` reuse their
existing activate/join handlers after a nearby-NPC/GO scan. `start_fishing`/`update_fishing` cast the
bot's known fishing spell (found generically by its bobber-summon effect) and drive the bobber
through `use_fishing_node`. Detector fell 35 → 29.

### Seventh pass — pet summon + taxi routing (this session)

`summon_pet` moved to the AI (the demon choice is `ClassPrefs` config): a shared `cast_pet_summon`
helper casts the warlock's configured demon (via new `WarlockPet::summon_spell`, Imp fallback) or a
hunter's Call Pet, and the `World` stub was removed. `take_taxi_toward` became a real taxi-routing
subsystem: `nearest_taxi_node` for start/dest selection + `taxi_route` (Dijkstra over the new
`Dbc::taxi_edges`, restricted to discovered nodes) + the real `activate_taxi`. Detector fell 29 → 27.

### Eighth pass — BG queue side (this session)

The battleground *queue* side is wired: `queue_bg` picks a random level-eligible BG (WSG 10+/AB 20+/AV
51+) and routes `BgRequest::Join`; `accept_bg_invite` reads the pending invite's bg type from the
world loop's `pending_bg` matches (a new `PendingBgInvite` registry read, same deadlock-free pattern)
and routes `BgRequest::Port`. Detector fell 27 → 25.

The battleground *objective* side (`get_bg_objective` tactical selection, `get_bg_objective_pos`,
`capture_bg_objective`) is the remaining BG work and is interdependent: `get_bg_objective` must pick
*which* flag/node from the per-BG instance state (`bg_wsg`/`bg_ab`/`bg_av`) and the bot's role before
`capture_bg_objective` (a nearby-objective-GO use through the `bg_intercept_go_use` path) is
meaningful. A focused per-BG tactical build.

### Ninth pass — BG objectives + buy_quest_items (this session)

The BG cluster is complete: `get_bg_objective`/`get_bg_objective_pos`/`capture_bg_objective` via a new
`bot_nearest_bg_objective` (all AB/AV node banners by tracked guid + nearby WSG flags; capture routes
through `bot_use_gameobject`'s `bg_intercept_go_use`, which assaults contestable nodes / grabs the
enemy flag and no-ops an owned one — so "nearest objective" naturally captures). The objective-type
arg is the nearest objective for now (role-aware selection is the refinement). `buy_quest_items`
reads a nearby vendor's stock (`NpcStore::vendor_items`) and buys the still-needed quest objective
items it sells. Detector fell 25 → 21.

### The genuinely-remaining 21

After this conversation (73 → 21), what's left needs a dedicated subsystem, new infra, or is a
correct no-op — none is "clean wiring":
- **Subsystems w/ their own model/data**: AH economy (`ah_post`/`ah_bid` — auctioneer + price
  mirror), travel (`find_travel_dests` — grind/quest destination DB; `cross_continent_travel` —
  boat/zeppelin routing).
- **Fuzzy policy (guess could be harmful)**: `bank_deposit`/`bank_withdraw` — no crisp "excess/useful"
  definition.
- **Missing infra/data**: `tell_addon`/`send_group_addon` (no `CHAT_MSG_ADDON` wire path), `bot_jump`
  (no player jump-movement broadcast), `accept_summon` (no pending-summon state), `bot_broadcast_random`
  (needs the `ai_playerbot_texts` seed + channel post), `bot_summon_marker_creature` (async creature
  load races the scale set), `mail_item_to_master` (AI-layer `master_guid` + a send-mail seam).
- **Phase-G**: the `factory_*guild*` cluster (GuildRegistry design, gated).
- **Correct classic no-ops** (done): `bot_runes_ready_mask`, `lfg_join`/`lfg_accept`, `debug_dump_state`.

### Tenth pass — missing-infra: jump + marker (this session)

The two self-contained missing-infra items are done: `bot_jump` relays an in-place `MSG_MOVE_JUMP` to
onlookers (a server-pathed bot never physically sticks — this is the matching cosmetic), and
`bot_summon_marker_creature` summons the RTSC marker via `temp_summon_creature` (the `scale` arg is
template-fixed; overriding it would thread a field through the off-task summon load + ~11
`SummonScaling` sites — skipped for a debug marker). Detector fell 21 → 19.

The remaining missing-infra items are NOT self-contained:
- `accept_summon` — needs the whole `SMSG_SUMMON_REQUEST`/accept mechanic *and* a source (Ritual of
  Summoning); `bot_summon_to_player` currently teleports directly, with no pending-summon state.
- `bot_broadcast_random` — `ai_playerbot_texts` is the 862-row `PlayerbotTextMgr` help-text system,
  not simple chatter; needs that subsystem ported + General-channel posting, and the "idle
  suggestion" source is unclear.
- `mail_item_to_master` — AI-layer (`master_guid` in `BotState`) + a new send-mail-item seam +
  mailbox + master-name resolution + an item-selection heuristic.
- `tell_addon`/`send_group_addon` — no `CHAT_MSG_ADDON` wire path, and inert without a client control
  addon (which does not exist yet).

### Where the clean wiring ends

Every method that is a sibling-seam delegate, a pure in-memory/map read, a cold-path DB lookup, or
host-side I/O is now wired. The ~40 that remain each need a **decision or a new subsystem**, not
mechanical wiring, and split three ways:

1. **AI-layer decisions** — DONE (fifth pass). The gear four were metadata-based seam reads; only
   `get_needed_world_buffs` was a true AI refactor.
2. **Cross-map registry reads** (`resolve_player_by_name`, `get_unit_with_raid_icon`, the
   `factory_*guild*` cluster): the group reads work because the roster is mirrored onto the map; the
   whisper directory / raid-icon / guild state is **not** mirrored, so these need a request→reply
   `WorldCommand` (a blocking cross-task read from the sync bot tick — deadlock analysis required).
   The guild cluster is Phase-G-gated.
3. **New engine subsystems**, each with its own prerequisite: fishing (the bot must learn the
   fishing cast spell), spirit-healer (the spirit-healer NPC-flag identification), BG objectives,
   taxi pathing, AH economy, pet resummon lifecycle, jump movement, random-chatter text seed.

## Finding

The native in-map `World` impl ([`NativeWorld`](../../crates/playerbot-host/src/native_world.rs))
overrides **156** of the trait's methods but leaves **193** at their trait default. Of those,
**132 are pure stubs** (`None` / `false` / `0` / `Vec::new()` / no-op) **that the behaviour-tree AI,
the chat-command handler, and the encounter scripts actually call** (verified by `interface.<m>(` /
`world.<m>(` call sites in `crates/playerbot`).

Concretely: the port wired the **read** surface (vitals, position, auras, threat), the **combat**
surface (cast/attack/taunt), **movement**, and the **factory** (gear/stats/spells/pets at creation),
but left the bot's entire **interaction** surface at default. So an in-map bot can move, fight, and
greet, but `has_pet()` always returns `false`, `knows_spell()` always returns `true`,
`turn_in_quest()`/`sell_item()`/`accept_group_invite()`/`loot_*()`/`mount_up()` are all no-ops, etc.

This is not a set of "G-tails" — it is the unfinished half of the Phase-D `World`-surface port. Each
gap needs (usually) a new `MapAccess` seam method in
[`bot_host.rs`](../../crates/world-core/src/bot_host.rs) + a `NativeWorld` impl that drives the
existing world-core action path (the same paths real players use), the way the fishing-spot,
movement, and combat methods were wired.

## How the fishing fix is the template

`nearest_fishing_spot` was one of these stubs (default `None`); restoring it
([`305af66c`](#)) meant: seed the data, load it host-side, and override the `NativeWorld` method to
serve it. Every entry below follows the same shape — wire the method to the real server path.

## Genuine classic no-ops (correct as stubs — leave)

| Method | Reason |
| --- | --- |
| `bot_runes_ready_mask` | death-knight runes — WotLK only |
| `lfg_join`, `lfg_accept` | LFG dungeon finder — WotLK only (classic uses `use_meeting_stone`) |
| `bot_cheat_mask` | reads `AiPlayerbot.BotCheats`; default 0 = no cheats is correct |
| `debug_dump_state` | developer console dump; no gameplay effect |

## Real gaps, by subsystem

Each of these returns a stub today and is called by the AI. Effort per subsystem is "new seam
method(s) + `NativeWorld` impl"; where the underlying world-core action does not yet exist for a
non-session-bound caller, that path must be built too.

### Quests (turn-in / accept / objective)
`accept_all_quests`, `bot_quest_accept_from`, `bot_quest_abandon`, `bot_quest_is_grey`,
`buy_quest_items`, `share_quest`, `turn_in_quest`, `npc_has_available_quest`,
`npc_can_turn_in_quest`, `talk_to_nearby_quest_npc`, `nearest_quest_container`, `accept_summon`

### Vendor / economy
`buy_from_vendor`, `sell_item`, `sell_grey_items`, `has_sellable_items`, `repair_all`,
`get_item_info`, `bot_item_count`

### Loot
`open_loot`, `take_all_loot`, `loot_gameobject`, `auto_loot_roll`, `cast_loot_roll`,
`get_pending_roll_count`

### Pets (runtime control — distinct from factory pet creation)
`has_pet`, `summon_pet`, `feed_pet`, `revive_pet`, `pet_attack`, `cast_pet_spell`, `pet_is_alive`,
`pet_health_pct`

### Bank
`bank_deposit`, `bank_deposit_item`, `bank_withdraw`, `bank_withdraw_item`

### Mail
`bot_mail_take_all`, `bot_mail_take_index`, `mail_item_to_master`

### Social / chat
`whisper`, `tell_addon`, `send_group_addon`, `do_text_emote`, `emote`, `bot_broadcast_random`,
`bot_greet_nearby_player`

### Group
`accept_group_invite`, `invite_to_group`, `leave_group`, `give_leader`, `group_set_target_icon`,
`accept_ready_check`, `find_dead_party_member`

### Duel / trade
`accept_duel`, `decline_duel`, `duel_state`, `accept_trade`, `trade_add_item`

### Battleground (objective play — the BG-fill cousin)
`accept_bg_invite`, `queue_bg`, `capture_bg_objective`, `get_bg_objective`, `is_in_battleground`

### Movement / mount / taxi
`mount_up`, `dismount`, `is_mounted`, `bot_jump`, `get_random_point_nearby`,
`take_taxi_toward`, `nearest_taxi_node_pos`, `get_player_position`

### Death / resurrection
`accept_resurrect`, `reclaim_corpse`, `release_spirit`, `use_spirit_healer`, `get_corpse_position`,
`summon_to_player`

### Combat actions / reads
`auto_shoot`, `add_aura`, `use_trinket`, `use_emergency_potion`, `potion_cooldown_ready`,
`interrupt_own_cast`, `is_casting_interruptible`, `can_attack`, `is_attackable`, `is_unit_cc`,
`find_dispellable_target`, `bot_active_totem_mask`, `bot_is_behind`, `bot_is_at_flank`

### Equipment (runtime)
`equip_item`, `unequip_item`, `equip_better_bags`, `auto_equip_upgrades`, `destroy_item`,
`bot_weapon_enchanted`

### Gathering / professions / fishing
`gather_node`, `has_gathering_skill`, `start_fishing`, `update_fishing`, `get_spell_craft_item`

### Gossip / NPC / gameobjects
`gossip_hello`, `interact_npc`, `use_gameobject`, `nearby_gameobject_by_entry`, `gameobject_position`

### Auction-house bot
`ah_post`, `ah_bid`

### Misc reads / resolves
`knows_spell`, `get_unit_level`, `unit_kind`, `get_spell_name`, `is_indoor`, `is_pvp_flagged`,
`resolve_item_by_name`, `resolve_player_by_name`, `resolve_spell_by_name`, `bot_use_hearthstone`,
`active_escort_npc`, `bot_guild_leave`

### Host log files
`bot_read_log_file`, `bot_write_log_file` (write to the host log dir; low priority)

### Cross-map guild factory cluster (already tracked)
`factory_bot_guild_id`, `factory_query_guild_summary`, `factory_guild_add_member`,
`factory_get_guild_rank_name` — the Phase-E-deferred `GuildRegistry`-access cluster.

## Recommendation

Complete the `World` action surface **one subsystem per slice**, in roughly this order (cheapest /
highest-value first): misc reads (`knows_spell`, `is_mounted`, `has_pet`, `get_unit_level`, … —
many already have a sibling seam method to delegate to), vendor, loot, quests, social, group,
mount/taxi, pets-runtime, death/resurrection, equipment, bank, mail, duel/trade, gather, gossip/GO,
BG objectives, then the AH bot. Each slice: add the `MapAccess` seam method(s), implement them on
`MapState` over the existing real-player action path, override `NativeWorld`, gate green.
