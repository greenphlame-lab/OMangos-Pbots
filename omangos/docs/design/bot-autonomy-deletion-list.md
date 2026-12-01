# Bot autonomy deletion list (D25) — approved and carried out

**Status:** written 2026-10-22 as a proposal on the behaviour-registry branch (design D31,
[`bot-behaviour-modules.md`](./bot-behaviour-modules.md)); the owner's decisions were carried out
the same day, one subsystem per commit, with the tree-equivalence goldens re-blessed in each
commit that changes a tree. **The [outcome](#outcome-2026-10-22) section records what was done per
row**; the tables below are the proposal as approved, kept for the measurements.

## Outcome (2026-10-22)

Owner decisions: delete §1 but keep the human-ordered `quest` mode working; delete §2a, keep §2b;
delete §3 but keep factory guild assignment and every guild command that answers a human; delete
§4 as listed; delete §5 except the bank / mail errand leaves, the LFG leaves and the condition
vocabulary; wire every §6 capability as a behaviour module.

| § | Row | Outcome |
|---|---|---|
| 1 | FreeTime `quest` behaviour | **Deleted.** `quest_subtree` moved into `modes/quest_mode.rs`; the `quest` mode keeps every leaf (escort, turn-in, abandon grey, accept, use object, talk to NPC, loot container, buy quest items, loot, attack quest mob) |
| 1 | `quest_mode` | **Kept** (owner) — still quests |
| 1 | accept / abandon / turn-in / buy / talk leaves + their seam mutators | **Kept** (the quest mode uses them) |
| 1 | `say_quest_done`, `Bt::{AcceptQuests, TurnInQuest, AbandonGreyQuests, BuyQuestItems, TalkToQuestNpc}` | **Kept** (quest mode) |
| 1 | Travel planner giver / turn-in needs | **Deleted**; the objective need stays (D23) |
| 1 | `RpgErrands`' quest hand-in step | **Deleted** (an ungrouped bot handed in quests on its own through it) |
| 1 | `QDBG_*` counters, `QUESTING_BEHAVIOR_IMPLEMENTED` | **Deleted**; `QuestTakerFutileUntilMs` renamed `ServiceFutileUntilMs` |
| 1 | `bot_can_take_quest`, `bot_quest_title` | **Deleted in §3** (only the guild order pipeline read them) |
| 1 | Quest reads, share / reset / reward / factory quests, `Purpose::Quest` | **Kept** |
| 2a | `auction_economy`, `tick_ah_post` / `tick_ah_bid`, `RpgCraft` / `RpgEnchant` / `RpgTradeGive` / `RpgAcceptGive`, their `Bt` variants | **Deleted** |
| 2a | AH / trade-give / enchant-trade seams, `factory_config_auction_*`, `StrategyFlags::{AUCTION, RPG_CRAFT}` | **Deleted**, with the bot-side AH pricing only they used and the host `vendor_set` |
| 2a | `bot_nearest_auctioneer`, `has_auctionable_items` | **Deleted** (nothing kept a reason to read them); the AH travel need and `RpgTownChore`'s `ah_post` went too — the visible AH visit stays (interact, vendor junk) |
| 2a | config `[playerbots.auction] post_enabled` / `bid_enabled` | **Deleted** (`just docgen`) |
| 2a | `RpgTownChore`, `RpgErrands`, vendor, ammo, repair, `return_mail`, `accept_trade`, `item_usage` | **Kept** |
| 2b | Server AH bot | **Kept** (owner) |
| 3 | `guild_tasks`, the 13 guild / petition leaves, meeting travel + guild travel destinations, `guild_values.rs`, `item_usage`'s guild-share arm, `Bt::{InGuild, Guild*, …}`, `StrategyFlags::GUILD` | **Deleted** |
| 3 | Seam guild mutators and order queries | **Deleted** except the ones a `guild` command uses: leave / invite / promote / demote / remove / leader / join, pending invite, accept invite (all answer a human) |
| 3 | `guild` chat commands | **Kept, all of them** — each answers a human |
| 3 | Factory guild assignment (`init_guild`) | **Kept** (owner) |
| 3 | Guild reads for chat / inspect | **Kept** where still read; `bot_guild_motd`, `bot_guild_info` and the other now-unread reads went |
| 3 | World-core guild-share deficit aggregate (`guild_share.rs`, the world actor's share-list state, the maps' share report) | **Left in place** — inert (nothing publishes a share list) and in shared world-core code; the deficit cache is now gated on `playerbots`. A follow-up can delete it |
| 4 | `step_bot_actions` → `step_first_randomize`; `change_strategy` / teleport windows, `scheduler.rs`, the stats counters | **Deleted**, except a bot's FIRST randomize (no `randomize` row → one factory pass, row written with no expiry): without it a new random bot would never leave level 1 |
| 4 | `dispatch_randomize` | **Kept** as the first-randomize dispatch (not deleted as listed) |
| 4 | Config `min/max_randomize_time`, `min/max_change_strategy_time`, `teleport_min/max_interval` | **Deleted**; `enable_random_teleports` kept for Phase 3 (now unread) |
| 4 | `factory::randomize`, `step_bot_lifecycle`, teleport cache, `dispatch_random_teleport_for_level`, `bg_lfg`, console commands | **Kept** |
| 5 | 14 `strategies/` builders, `combat/reactive.rs`, `world/travel.rs`, `encounters/bt_overrides.rs` | **Deleted** (no golden change) |
| 5 | `FormPartyNearby`, polled training / talents, `AutoEquipUpgrades` / `EnchantEquipment`, random-NPC visit, BG / arena / dungeon leaves, `Gossip` / `BuyFromVendor` / `RandomSay`, `Fish`, the `WorldBuffTravel` … `AcceptGroupInvite` group | **Deleted** with the seams only they used |
| 5 | `tick_bank_deposit` / `tick_bank_withdraw` / `tick_mail_item` + variants + seams | **Kept** (owner, Phase 4 errands) |
| 5 | `tick_lfg_join` / `tick_lfg_accept`, the condition vocabulary | **Kept** |
| 6 | Racials | **Wired**: `combat_reactions::racials` — `racial_escapes` (915) and `racial_boosts` (810) |
| 6 | Buff / utility potions | **Wired**: `maintenance::use_consumables` (345, `consumables` strategy now in every kit) and `combat_reactions::utility_potion` (865) |
| 6 | Bag-full junk destroy | **Wired**: `maintenance::destroy_junk` (65, `maintenance` strategy in the free-bot kit) |
| 6 | CC on RTI / nearest | **Wired**: `auto_cc` is now `Sel[CcCastOnRti…, CcCastOnNearest…]` per class, standing down for the coordinator (`coordinator_cc` wins); `Bt::AutoCc` removed |
| 6 | Accept a summon | **Wired**: `maintenance::accept_summon` (390) — master, group leader or GM only; new read seam `pending_summoner` |
| 6 | Answer a ready check | **Wired**: the server now forwards the prompt to bot members; `maintenance::answer_ready_check` (385) answers ready |
| 6 | Rogue poisons out of combat | **Fixed**: `maintenance::rogue_poisons` (325); the leaf now uses the poison item on the weapon (new seam `use_item_on_weapon`) |

D25 ([`bot-role-and-raid-coordination.md`](./bot-role-and-raid-coordination.md) §16): *real
autonomous questing, economy beyond the visible errands, guild chores and the random-manager
re-randomize / change-strategy cycle are removed.* Anything ambient life reuses (D23 wild bots:
fight zone mobs at quest hubs / objectives, loot, gather a node, sit and eat, move on, return to
town; D24 town life: visible errands, idle social, chatter, arrive/leave) is **KEPT** and marked so
below. D26–D29 (get-a-group, dungeon driving, quest help) reuse is marked too.

How this was measured: the reachable `Bt` variants are those in the assembled trees of all 30
class/spec pairs (a throw-away walk over `build_bot_trees`, not committed), plus the encounter and
command modules that construct `Bt` nodes directly. Line counts are `wc -l` for whole files and a
fn-span count (doc comment + attributes + body) for parts of files; seam counts sum the matching
functions across `playerbot-world/src/world.rs` (trait), `playerbot-world/src/mock.rs`,
`playerbot-host/src/native_world.rs` and world-core's `bot_host.rs` / `world/bot_ops.rs` /
`world/map_data_reads.rs` / `world/bot_decide.rs`.

## Summary

| # | Subsystem | Delete (≈ lines) | Keep (reused) | Decision needed |
|---|---|---|---|---|
| 1 | Autonomous questing (the quest-log loop) | ≈ 1 050 | objective mob / object / escort leaves (D23, D29) and the quest **data** reads | `quest` mode? |
| 2 | Bot-character AH trading + bot-to-bot trade/craft | ≈ 1 100 | town chore loop (walk to AH / bank / trainer / inn), vendor, repair, mail-return | the server AH bot (≈ 3 700) |
| 3 | Guild chores | ≈ 3 900 | guild *membership* reads used by chat / inspect | factory guild assignment (432) |
| 4 | Random-manager re-randomize / change-strategy / idle-teleport cycle | ≈ 410 | `factory::randomize` (creation + level-up), the teleport cache (Phase 3 placement) | — |
| 5 | Code no tree mounts (dead builders, leaves, variants) | ≈ 900 | the generic condition vocabulary | — |
| 6 | **Not autonomy — unwired capabilities** (recommend wiring, not deleting) | 0 | racials, buff/utility potions, bag-full recovery, rogue poisons out of combat, accepting summons | wire or delete each |

Totals are approximate (± 10 %); the exact diff is shown in each deletion commit.

---

## 1. Autonomous questing — the quest-log loop

A free bot accepting, working, abandoning and turning in quests on its own (`free_time::quest`).
D23 replaces it with *plausible questing*: fighting the mobs at quest hubs and objectives without a
quest log. D29 (quest help) needs the objective-mob, object and escort parts **for the master's
quests**.

| Item | Path | Lines | Delete / Keep |
|---|---|---|---|
| `quest` behaviour + `quest_subtree` (FreeTime, priority 700) | `crates/playerbot/src/behaviours/free_time/quest.rs` | 62 | Delete |
| `quest_mode` behaviour (`BehaviorMode::Quest`, an explicit mode) | `crates/playerbot/src/behaviours/modes/quest_mode.rs` | 20 | **Decide** — a human-commanded mode; deleting it also drops the `quest` mode command |
| `tick_accept_quests`, `tick_abandon_grey_quests` | `crates/playerbot/src/engine/bt/quest.rs:1-89` | ≈ 90 | Delete |
| `tick_attack_quest_mob` | `crates/playerbot/src/engine/bt/quest.rs:90-219` | ≈ 130 | **Keep** — D23 (fight objective mobs) / D29 (master's objectives) |
| `tick_turn_in_quest` + turn-in cooldown helpers | `crates/playerbot/src/engine/bt/town.rs:205-342` | 136 | Delete |
| `say_quest_done` (turn-in chat line) | `crates/playerbot/src/engine/bt/misc.rs:50-67` | 18 | Delete |
| `Bt::{AcceptQuests, TurnInQuest, AbandonGreyQuests, BuyQuestItems, TalkToQuestNpc}` + their interpreter arms | `engine/bt.rs`, `engine/bt/interpreter.rs:1115-1170` | ≈ 60 | Delete |
| `Bt::{UseQuestObject, LootQuestContainer, EscortQuestNpc, AttackQuestMob}` | same | — | **Keep** — D29 (click objects, defend escorts) |
| Travel planner quest needs (giver / objective / turn-in destinations) | `crates/playerbot/src/travel/planner.rs` (`evaluate_needs`, `QUESTING_BEHAVIOR_IMPLEMENTED`), `engine/bt/travel_select.rs::tick_choose_travel_target` | ≈ 70 | **Partial**: giver/turn-in destinations go; *objective* destinations are what D23 needs (rework in Phase 4, not delete) |
| `Purpose::Quest` | `crates/playerbot/src/bot/purpose.rs` | — | **Rework in Phase 4** (D23 purposes), not delete |
| Quest debug counters `QDBG_*` | `crates/playerbot/src/engine/bt/chores.rs` | ≈ 25 | Delete with the loop |
| Seam mutators: `accept_all_quests`, `bot_quest_accept_from`, `bot_quest_abandon`, `turn_in_quest`, `buy_quest_items`, `talk_to_nearby_quest_npc`, `npc_can_turn_in_quest`, `npc_has_available_quest`, `bot_can_take_quest`, `quest_is_eligible_for_bot`, `bot_quest_is_grey` | 7 seam files (see top) | ≈ 600 of the 1 376 quest-seam lines | Delete |
| Seam reads: `get_quest_log`, `bot_current_quest_ids`, `bot_incomplete_quest_req_items`, `is_quest_objective_creature`, `nearest_quest_container`, `use_nearby_quest_object`, `quest_title`, `quest_link` | same | ≈ 780 | **Keep** — D23 objective areas, D29 quest help and `quest?` |
| `share_quest`, `bot_reset_all_quests`, `bot_reward_quest_complete`, `bot_learn_quest_rewarded_spells` | same + `crates/playerbot/src/factory/quests.rs` (117) | — | **Keep** — commands and the factory's level-appropriate quest completion |

**References / what breaks:** `free_time` and `modes` registry entries, the goldens (quest branches
leave the World tree), the 9 quest leaf tests in `engine/bt/tests.rs` (removed with the code),
`crates/playerbot/src/travel/planner.rs` tests for quest needs, the `quest` mode command if
`quest_mode` goes. Nothing in combat or the group/coordinator path calls the loop.

## 2. Economy beyond the visible errands

### 2a. Bot characters trading on the AH, trading and crafting with each other — delete

| Item | Path | Lines | |
|---|---|---|---|
| `auction_economy` behaviour (FreeTime, 500) | `crates/playerbot/src/behaviours/free_time/auction_economy.rs` | 43 | Delete |
| `tick_ah_post`, `tick_ah_bid` | `crates/playerbot/src/engine/bt/rpg_economy.rs:94-193` | 161 | Delete |
| `rpg` sub-actions `RpgCraft`, `RpgEnchant`, `RpgTradeGive`, `RpgAcceptGive` (+ `is_give_junk`) | `rpg_economy.rs:287-507`, `behaviours/free_time/rpg.rs` (4 arms) | ≈ 230 | Delete (bot-to-bot trades and crafting are not a D24 errand) |
| `Bt::{AhPost, AhBid, AuctionPostEnabled, AuctionBidEnabled, RpgCraft, RpgEnchant, RpgTradeGive, RpgAcceptGive}` + arms | `engine/bt.rs`, `interpreter.rs` | ≈ 50 | Delete |
| Seam: `ah_post`, `ah_bid`, `bot_active_bid_count`, `bot_auction_buy_candidates`, `bot_auction_listings_for_items`, `bot_sell_multiplier`, `vote_auction_bid`, `factory_config_auction_{bid,post}_enabled` | 7 seam files | ≈ 600 of 748 | Delete |
| `StrategyFlags::{AUCTION, RPG_CRAFT}` and their kit entries | `crates/playerbot/src/bot/settings.rs`, `bot/init.rs` kits | ≈ 20 | Delete |

**Keep (D24 visible errands):** `RpgTownChore` (walk the AH → bank → trainer → inn circuit and
dwell — the *visible* AH visit), `RpgErrands` (vendor / repair / quest-giver walk-ups), vendor sell
(`sell_to_vendor`), ammo restock, repair, `bot_nearest_auctioneer` + `has_auctionable_items`
(only if the town loop keeps "has something to sell" as a reason to visit — Phase 4 decides),
`return_mail` (returns items a *human* mailed the bot), `accept_trade` (a human's gold gift) and
`item_usage.rs` (5 258 lines — the item valuation also drives vendor/equip decisions).

**What breaks:** the `rpg` subtree loses four arms (goldens change), the 2 AH leaf tests in
`engine/bt/tests.rs` and the RPG trade / craft / enchant tests, the `auction` / `rpg craft`
strategy names in `bot/settings.rs` (`StrategyFlags` name table) — a master typing `+auction`
gets "unknown strategy".

### 2b. The server AH bot — **owner decides** (recommendation: keep)

`crates/playerbot/src/random_mgr/ahbot.rs` + `ahbot/{buy,categories,config,mail,pricing,sell}.rs`
(2 585), `random_mgr/ah_mirror.rs` (388), `crates/playerbot-host/src/{ahbot_store,market}.rs`
(480), `crates/playerbot-world/src/ahbot_store.rs` (313) — ≈ 3 770 lines. This is upstream's
`AhBot` (`playerbot/ahbot/`): a system character that keeps the auction house stocked and buys
player listings. It is not a bot brain and no bot character runs it; humans see its effect (a
populated AH). Ticked from `random_mgr/update_loop.rs:285`; `bin/vanilla-world/src/playerbots.rs:299`
publishes the market mirror. Deleting it empties the AH for humans.

## 3. Guild chores

A bot founding guilds (charters, signatures), inviting / promoting / demoting / kicking, buying
tabards, publishing a guild share list and running guild craft / AH-buy / quest orders, and
travelling to guild-MOTD meetings.

| Item | Path | Lines | |
|---|---|---|---|
| `guild_tasks` behaviour (FreeTime, 600) | `crates/playerbot/src/behaviours/free_time/guild_tasks.rs` | 90 | Delete |
| 13 guild / petition leaves (`tick_guild_*`, `tick_buy_petition`, `tick_petition_*`) | `crates/playerbot/src/engine/bt/rpg_economy.rs` | 461 | Delete |
| Guild-meeting travel + guild travel destinations (`tick_guild_meeting_travel`, `parse_meeting*`, `meeting_active`, `refresh_guild_meeting`, `try_select_guild_travel_dest`, `set_guild_dest`) | `crates/playerbot/src/engine/bt/travel_select.rs` | 324 | Delete; `travel` behaviour loses its `GuildMeetingTravel` arm |
| The guild share / order value pipeline | `crates/playerbot/src/guild_values.rs` | 1 576 | Delete; `item_usage.rs` loses its guild-share KEEP arm (≈ 90 lines: `item_usage.rs:1627-1680`, `:2694-2700`, test `:3395`) |
| `Bt::{InGuild, Guild*, BuyPetition, PetitionOfferNearby, PetitionTurnIn, GuildMeetingTravel}` + arms | `engine/bt.rs`, `interpreter.rs` | ≈ 80 | Delete |
| Seam guild mutators and order queries (`bot_guild_{invite,promote,demote,remove,set_leader,leave}`, `bot_buy_petition`, `bot_offer_petition_nearby`, `bot_turn_in_petition`, `bot_buy_guild_tabard`, `bot_publish_guild_share_list`, `bot_guild_share_target`, `bot_guild_item_deficit`, `bot_accept_guild_quest_order`, `bot_accept/decline_guild_invite`, `bot_pending_guild_invite`) | 7 seam files | ≈ 1 300 of the 1 524 guild-seam lines | Delete |
| `StrategyFlags::GUILD` (`"guild"` strategy name) and its kit entries | `bot/settings.rs`, `bot/init.rs` | ≈ 20 | Delete; the `guild` chat commands in `commands.rs` / `commands/parser.rs` (59 + 20 mentions) are reviewed one by one at deletion — the ones answering a human stay |
| Factory guild assignment (`init_guild`: random bots join / form bot guilds at creation) | `crates/playerbot/src/factory/guild.rs` | 432 | **Decide** — membership is not a chore (guild tags read as real players), but it is what feeds the chores |
| Guild *reads* used elsewhere (`bot_in_guild`, `bot_guild_name`, `bot_guild_id`, `bot_guild_rank_name`, `say_guild`, `bot_guild_motd`) | seam | ≈ 220 | **Keep** while any bot can be in a guild (chat, inspect, `.bot` replies) |

**What breaks:** the 28 guild / petition / meeting tests in `engine/bt/tests.rs` and `guild_values.rs`'s own tests, the
`travel` behaviour's guild-meeting arm (goldens change), `item_usage` guild-share tests,
`crates/playerbot/src/random/host.rs:109` (guild id snapshot for `init_guild`) if the factory step
goes too.

## 4. Random-manager re-randomize / change-strategy / idle-teleport cycle

`random_mgr/process.rs::step_bot_actions`: on per-bot timers it (a) re-runs `factory::randomize`
(re-gears and re-specs a levelling bot every 6–24 h — the "gear churn" the owner already hated, see
`bot-event-driven-brain.md`), (b) "change strategy" — despite the name, teleports an idle bot to an
RPG hub or grind spot every 30–120 min — and (c) an idle grind-spot teleport. Phase 3 (D19–D22)
replaces all three with human-driven placement.

| Item | Path | Lines | |
|---|---|---|---|
| `step_bot_actions` (randomize / change_strategy / teleport windows) + `change_strategy_teleport` + their tests | `crates/playerbot/src/random_mgr/process.rs:184-296` + tests | ≈ 230 | Delete |
| `schedule_randomize`, `schedule_change_strategy`, `schedule_teleport` + tests | `crates/playerbot/src/random_mgr/scheduler.rs` | ≈ 70 | Delete |
| The `randomize` / `change_strategy` / `teleport` event counters | `crates/playerbot/src/random_mgr/stats.rs:132-140` | ≈ 10 | Delete |
| Config: `min/max_randomize_time`, `min/max_change_strategy_time` (+ `enable_random_teleports` if Phase 3 does not reuse it) | `crates/playerbot/src/config/{toml,typed}.rs`; generated example configs via `just docgen` | ≈ 30 | Delete |
| Seam `dispatch_randomize` (the periodic one; `dispatch_randomize_first`, `dispatch_refresh` stay) and its host impl | `crates/playerbot-world/src/random_mgr_world.rs`, `crates/playerbot-host/src/random_mgr_world.rs:699-746` | ≈ 70 | Delete |

**Keep:** `factory::randomize` itself (`crates/playerbot/src/factory/randomize.rs`, 729 — bot
creation, `FactoryOp::LevelUp`, GM commands), `step_bot_lifecycle` (login/logout ownership is
reworked in Phase 3, not deleted here), `random_mgr/teleport_cache.rs` (238) and
`dispatch_random_teleport_for_level` (Phase 3's teleport-near-player placement, D22, builds on
them), the BG / LFG queue fill (`random_mgr/bg_lfg.rs`, 584 — D26 reuses the LFG fill).

**What breaks:** `process.rs` / `scheduler.rs` / `stats.rs` tests for the removed windows. The
console commands in `random_mgr/commands.rs` stay (they use `dispatch_randomize_first`, which is
kept).

## 5. Code no tree mounts

Not behaviour anyone sees today — the registry migration made it visible. Deleting it changes no
tree (goldens unchanged).

| Item | Path | Lines | |
|---|---|---|---|
| 14 strategy builders nothing calls: `cc`, `close`, `consumables`, `guard`, `kite`, `loot`, `maintenance`, `mark_rti`, `mount`, `racials`, `ranged`, `rpg`, `stay`, `wander` | `crates/playerbot/src/strategies/*.rs` + `strategies.rs` | 275 + 12 | Delete (see §6 for the capabilities they were the only callers of) |
| `kite_subtree`, `close_subtree` | `crates/playerbot/src/combat/reactive.rs` (whole file) | 24 | Delete |
| `travel_subtree` | `crates/playerbot/src/world/travel.rs` | 15 | Delete |
| `tick_form_party_nearby` + `Bt::FormPartyNearby` (proximity auto-party, deliberately disabled) | `crates/playerbot/src/engine/bt/world_leave.rs:190-217` | ≈ 30 | Delete |
| Polled training: `tick_learn_trainer_spells`, `tick_apply_talent_build` + variants (the `LeveledUp` event now trains directly) | `crates/playerbot/src/engine/bt/town.rs:36-73` | ≈ 40 | Delete |
| Polled gear: `Bt::{AutoEquipUpgrades, EnchantEquipment}` (event-driven since Round 1) | `engine/bt.rs`, `interpreter.rs` | ≈ 15 | Delete |
| The removed random-NPC visit: `tick_rpg_visit`, `tick_rpg_interact` + `Bt::{RpgVisitNpc, RpgInteractNpc}` | `crates/playerbot/src/engine/bt/rpg_behavior.rs:85-93, 315-461` | ≈ 160 | Delete |
| Unmounted BG / arena / dungeon leaves: `tick_{queue_bg, defend_base, return_flag, assault_base, arena_engage_setup, arena_peel, dungeon_stay_near_tank, dungeon_avoid_breaking_cc}` + variants | `crates/playerbot/src/engine/bt/battleground.rs:37-144` | ≈ 110 | Delete (the live BG behaviour is `bg_mode`; the dungeon coordinator owns dungeon positioning) |
| `tick_lfg_join`, `tick_lfg_accept` + variants | `battleground.rs:13-28` | ≈ 16 | **Keep** — Phase 5 (D26) |
| Unmounted errand leaves: `tick_{gossip, buy_from_vendor, mail_item, bank_deposit, bank_withdraw, random_say}` + variants | `crates/playerbot/src/engine/bt/rpg_economy.rs:28-93` | ≈ 70 | **Decide** — D24's bank / mailbox errand may want `bank_*` / `mail_item` as the visible action; otherwise delete |
| `tick_fish` + `Bt::Fish` (superseded by `GoFishing` / `ContinueFishing`) | `crates/playerbot/src/engine/bt/gathering.rs:13-28` | 16 | Delete |
| `Bt::{WorldBuffTravel, DebugDumpState, MarkRti, MarkRtiCc, RtiAssist, RtiCcTargetSelect, CastCrowdControl, EncounterOverride, UseTrinket, EquipItem, UnequipSlot, AcceptGroupInvite}` and the leaf fns only they call (`tick_world_buff_travel`, `tick_debug_dump_state`, `tick_rti_assist`) | `engine/bt.rs`, `interpreter.rs`, `travel_select.rs:969-994`, `misc.rs:123-132`, `combat_engage.rs` | ≈ 200 | Delete (group invites are accepted by the tick itself, `bot/tick.rs:440`) |
| Unused condition vocabulary (≈ 36 variants: `IsAlive`, `IsGhost`, `UsesMana`, `TargetIsPlayer`, `PartyNoTank`, `InZone`, `QuestInLogActive`, …) | `engine/bt.rs`, `interpreter.rs` | ≈ 290 | **Keep** — cheap, tested node vocabulary for behaviour and encounter authors (D30 phases will use it) |

## 6. Not autonomy — unwired capabilities (recommend wiring, not deleting)

These came out of the reachability pass. Each was only ever mounted by a dead `strategies/` module
or a class branch no tree mounts, so **bots never do them today**. They matter for behaviour around
humans; deleting them would lose work.

| Capability | Leaf | Only caller | Note |
|---|---|---|---|
| Racial abilities in combat | `Bt::UseRacial` | `strategies/racials.rs` | Wire into `combat_rotation` / reactions |
| Buff / utility potions | `Bt::{UseBuffPotion, UseUtilityPotion, HasBuffPotionAvailable, PotionCooldownReady}` | `strategies/consumables.rs` | Emergency potions *are* wired (`emergency_potion`) |
| Bag-full recovery (destroy junk at ≥ 90 % bags) | `Bt::SmartDestroyJunk` | `strategies/maintenance.rs` | Relevant to D23 (wild bots loot) |
| CC on RTI / nearest | `Bt::{CcCastOnRti, CcCastOnNearest}` | `strategies/cc.rs` | `auto_cc` covers the reactive case |
| Accept a summon | `Bt::AcceptSummon` | nothing (no tree, no other caller in `playerbot`) | D26's meeting-stone summon needs it |
| Answer a ready check | `Bt::AcceptReadyCheck` | nothing in `playerbot` (the host only records answers for the coordinator, `playerbot-host/src/lib.rs:1103`) | Live-check whether bots answer ready checks at all |
| **Rogue poisons out of combat** | `Bt::ApplyPoisons` | `classes/rogue/{assassination,combat,subtlety}.rs::world_tree` | **A live bug:** `Kit::rotation` (and the old `class_bt`) only ever builds `ActiveFsm::Combat`, so the rogue `world_tree` is never mounted and rogues never apply poisons. Fix: a `maintenance` behaviour for rogue poisons (like `shaman_imbues`) |

---

**To approve:** strike or mark each row (Delete / Keep / Decide → choice). Each approved subsystem
lands as one commit: code + tests + seam methods across the crates + config keys (`just docgen`) +
the goldens re-blessed with `PLAYERBOT_BLESS_TREES=1` and the tree diff quoted in the message.
