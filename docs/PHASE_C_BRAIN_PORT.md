# Phase C: porting the Silvermoon Brain to OMaNGOS

Source: `greenphlame-lab/Greenbots`, branch `silvermoon` (1.8.28, commit 2893b91), about 16,450 lines in
`playerbot/silvermoon/` and `playerbot/strategy/silvermoon/`, plus hooks in `RandomPlayerbotMgr.cpp`,
`PlayerbotFactory.cpp`, `TravelMgr.cpp` and `TravelNode.cpp`. Target: `omangos/crates/playerbot*`.

## How the two engines line up

| Silvermoon (cmangos playerbots) | OMaNGOS (Rust) |
| --- | --- |
| Strategies + triggers + actions (`SilvermoonBrainStrategy`, `SurviveStrategy`) | Behaviour modules in priority trees (`playerbot/src/behaviours/<tree>/`, registry in `behaviours.rs`, design D31) |
| `RandomPlayerbotMgr::SilvermoonUpdate` / `SilvermoonProcessBot` / `SilvermoonFastProcessBot` (manager-thread ticks over every bot) | The random-bot manager (`playerbot/src/random_mgr/`, host in `playerbot-host/src/random_mgr_world.rs`) and per-bot `maintenance/` behaviours |
| AI values (`ItemUsageValue`, travel targets) | Blackboard + world view (`engine/blackboard.rs`, `engine/world_view.rs`), bot purpose (`bot/purpose`) |
| `TravelMgr` / `TravelNode` destinations | Travel planner (`playerbot-host/src/travel.rs`, world-core `bot_travel*`) and the quest index behind `free_time/quest_hub.rs` |
| Reads/writes through the core (`Player*`, `sObjectMgr`) | The `MapAccess` / `PlayerbotWorld` traits (`world-core/src/bot_host.rs`, `playerbot-world`), decided in parallel off a `&MapData` snapshot and applied as intents |
| `characters.silvermoon_*` tables | A new `silvermoon` Postgres schema (migrated with the id map, see Phase B) |
| SQL telemetry (`silvermoon_decisions`, `deaths`, `perf`) | Engine hooks still to add; the bot-debug decision trace is the natural source |

Rule for every port: the bot only does what a player could (no free money or items, see the economy rules in project memory),
it goes through the `MapAccess` seam rather than reaching into world state, and each system gets a test in upstream's style.

## Systems, in porting order

Status: ☐ not started · ◐ in progress · ☑ ported and measured against old Silvermoon.

### 1. Survival and recovery (first: it's the measured gap on the new server)
On Dec 1 the stock AI ran at about 1,720 deaths an hour with 800 bots (old bar under 1,700), one level 14 bot died 108 times in
30 minutes in the Badlands, and 10.5% of level 15+ bots sat in starter zones (bar under 5%).

| System | Silvermoon source | OMaNGOS counterpart | Gap |
| --- | --- | --- | --- |
| ◐ Death loop rescue (5 deaths in an hour, or 3 while losing money → struggling for 2h) | `Recovery.cpp` `SilvermoonRecoveryTick`, `SilvermoonMarkStruggling` | `bot/recovery.rs` (ticked from `bot/tick.rs`) | Struggling state ported; travel leg dropped when a struggle starts. Struggle hearth ported (`maintenance/struggle_hearth.rs`): hearth home once a minute while still near the struggle spot; a struggling ghost uses the hearth too (`death_recovery/struggle_ghost_hearth.rs`, stone must be ready, cooldown starts) since a bot reviving among mobs never lives through the cast (Ramonia, 61 deaths in 16 min after slice 8); the PvP-hotspot home check waits for the deaths table. Live Dec 1 before the hearth: recovery fired, Ramonia still died 53 times in 11 min |
| ◐ Zone fit (bot level vs zone level, struggle level drop) | `RelocateGoal.cpp`, `Hubs.cpp`, `SilvermoonStruggleLevelDrop` | `travel_select.rs` `level_fit_travel_dests`, `quest_hub.rs`, `World::find_travel_dests_at_level` | 4-level struggle drop ported; the stock travel index already fits level. Hub table not ported |
| ◐ Cash-out when broke with broken gear | `SilvermoonCashOut`, `SilvermoonBagSellValue` | `maintenance/cash_out.rs` (before `repair.rs`) | Ported: broken score ≥ 3 and money under a full repair → sell spare bag loot at the nearest vendor, then repair. The trip itself rides the stock repair need. Not measured yet |
| ◐ Ground guard, disengage, ghost rescue, fall-through rescue | `SilvermoonGroundGuard`, `SilvermoonDisengage`, `SilvermoonGhostRescue` | `engine/bt/guards.rs` `tick_should_flee` + `world/wild.rs` `disengage_due`; `step_out_of_collision.rs`, `death_recovery/quiet_recovery.rs` | Disengage ported: a wild solo bot in the open world flees 3+ attackers, 2 under 35% health, or a mob 4+ levels up under 50%, flee strategy or not (the stock give-up/retry timers apply). Ghost rescue: stock quiet recovery covers random bots (reclaim after 8 min, then log out); the on-the-spot revive waits for your characters' auto mode. Ground guard (instances) needs a terrain height read: not yet |
| ◐ Food and water restock | `SilvermoonBuySupplies`, `SilvermoonSupplies`, `SilvermoonSupplyBudget` | `maintenance/restock_supplies.rs` (world-core `bot_vendor_food_drink`, `bot_food_drink_count`) | Ported: buys from a vendor in 30y, water first for mana users, 10% of money per hour, never the repair fund. Grouped bots also shop (Silvermoon skipped them). Not measured yet |
| ◐ World PvP avoidance (2 PvP deaths in a zone in 30 min → avoid 1h) | `SilvermoonNotePvpDeath`, `SilvermoonAvoidedZone` | `bot/recovery.rs`, `struggle_hearth.rs` (hearth out), `travel_select.rs` (skip destinations within 600y of the death spots), world-core `bot_died_to_player` | Ported per bot. Server-wide PvP deaths per zone (relocation weighting, home-hotspot check) not yet. Not measured |

### 2. Economy
| System | Silvermoon source | OMaNGOS counterpart |
| --- | --- | --- |
| ◐ Sell in passing, junk trips, grey handling | `SilvermoonSellInPassing` | `maintenance/sell_in_passing.rs` (vendor within 30 yd, 150 when short of money or bags 3/4 full; greys, vendor-usage items, AH items it can't pay the deposit for, unused whites/greens when tight; wild solo bots only). The 30-minute long-distance junk trip waits for the goal brain |
| ☐ AH posting and pricing (1.8.25 rules), unsold tagging, trader | `SilvermoonTraderTick`, `SilvermoonTagUnsold` | AH bot (`random_mgr/ahbot`), off by default |
| ◐ Gear budget, vendor gear (white/vendor level only), weapon upgrade, bags | `SilvermoonVendorGear`, `SilvermoonWeaponUpgrade`, `SilvermoonBuyBag` | Bags ported for an empty bag slot (`maintenance/buy_bag.rs`: biggest of the 10/8/6-slot vendor bags within half the money above a full repair, vendor in 30 yd; `equip_bigger_bags` puts it on). Weapon upgrade ported (`maintenance/weapon_upgrade.rs`: best usable plain vendor one-hander at 1.5x the dps within 70% of the money above a full repair, vendor in 30 yd, replacing only a plain or broken one-hander or an empty hand). Not yet: replacing the smallest bag, the hourly bag trip, your characters (policies), vendor gear |
| ◐ Repair rules and weapon trips | `SilvermoonRepairNearby` | `maintenance/repair.rs`, `engine/bt/town.rs` `tick_repair`, world-core `bot_repair_all`: repairer within 60 yd, any wear repaired in passing, greys sold to the repairer first, weapons then chest/legs/head/shoulders/hands/feet repaired first when money is short, no walk with zero money; no repair pull or trip without money or within 30 minutes of a short repair (unless 5 silver earned since), `bot::policy::can_repair`. Broke go-home trips not yet |
| ◐ Mail in passing | `SilvermoonMailInPassing` | `maintenance/mail_in_passing.rs`: mail carrying money or items is taken at a mailbox within 40 yd, once a minute, out of combat and outside instances, after sell in passing. The "too little bag room → go sell first" order waits for the goal brain (sell in passing already sells when bags are 3/4 full) |
| ◐ Training (bots pay trainers, max 1 trip/h, 2/level) | `SilvermoonTrainNearby` | `behaviours/maintenance/train_class.rs` (class trainer within 60 yd, once a level then every 30 min, damage spells first, repair money kept); `world/trainer_ops.rs` `bot_train_at`; free level-up/login trainer spells off (`auto_learn_trainer_spells`); RPG trainer visit pays. Still to do: dedicated trainer trips (1/h, 2/level), profession policies |
| ☐ Hourly ledger | `silvermoon_ledger` | none |

### 3. Professions
☐ Learn/gather orders, craft pass (`SilvermoonCraftPass`), master crafters, gathering milestones, station walking. Source:
`Professions.cpp`, `SilvermoonMgr.cpp`. Counterpart: `gather_nodes.rs`, factory trade skills.

### 4. The goal brain
☐ Goal scorer (`GoalScorer.cpp`: XP per minute × risk × variety), crowd counts (`Crowd.cpp`), quest index (`QuestIndex.cpp`),
hubs and bot memory (`Hubs.cpp`), choose / recheck / request goal actions, quest-first priority, quest items on targets
(`QuestItems.cpp`), stale quest drop. Counterpart: bot purpose + `quest_hub.rs` + travel index.

### 5. Your characters
◐ Always-online alts ported (`ToggleAlwaysOnlineChars`, `.bot always`, old dashboard `set_always`): `AlwaysOnline` in
`bin/vanilla-world/src/playerbots.rs` logs each one in as a bot a minute after its owner last played it;
`WorldHandle::hand_character_to_player` logs the bot out and waits for its save when the owner logs that character in; bots play beside their owner on the same account. They play with the
random-bot brain until auto mode is ported.
☐ Auto mode, policies (`Policies.cpp`), action queue (`ActionQueue.cpp`), mercenaries (`Mercenary.cpp`), own-character
idle watch, away log and market messages.

### 6. Dungeons
☐ `.rndbot dungeon` parties, commitment, boss routes, LFG.

### 7. Addon protocol
☐ Server side of every SilvermoonBrain.lua message (SMPROF, SMGO and the rest), so the addon works unchanged.

## Measuring
Every ported system is compared with old Silvermoon's numbers on the running server (deaths/h, starter-zone share, gold
median and ledger, trips). Results go in `PORTING_STATUS.md`.
