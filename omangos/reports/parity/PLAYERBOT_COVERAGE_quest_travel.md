# Playerbot Capability Parity — Questing, Travel & RPG/Living-World

Behaviour-presence coverage of the OMaNGOS Rust playerbot port against the C++ CMaNGOS
playerbots ("PlayerBots"). This is a *behaviour* map, not a symbol audit: the Rust port is a
re-architecture (Behaviour-Tree engine + BDI desires/intentions + a needs-driven travel
chooser), so PlayerBots class names deliberately do not match. "Faithful = functional, not literal."

Oracle root: `<upstream>/src/modules/PlayerBots/playerbot`
Port root:   `./crates/playerbot/src`

## Headline counts

| Status | Count |
|---|---|
| COVERED | 33 |
| PARTIAL | 6 |
| GAP | 7 |
| DIFFERENT-BY-DESIGN | 4 |

The core gameplay loop — accept quests, work objectives, turn them in, grind level-appropriate
mobs, potter around town like a real player, gather, train, fly/boat between continents — is
present and faithful. The genuine gaps cluster in two places: (1) the autonomous **travel
planner is deliberately narrowed** — it routes to repair/vendor/grind only, with the
quest/trainer/gather/explore/boss/AH/mail travel purposes gated off, so bots quest and gather
**opportunistically near where they grind** rather than pursuing a quest chain or ore vein across
a zone; and (2) a cluster of **niche living-world RPG sub-actions** (quest sharing, initiate-duel,
set-home-bind, autonomous mail, individual AH posting) are unported or stubbed.

## Behaviour table

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Accept quest from giver | `AcceptQuestAction`, `QuestAction` | `tick_accept_quests`, `world/quest.rs` `AcceptQuests` | COVERED | `MAX_ACTIVE_QUESTS=8` cap stops hub-milling; gated on `AutoAcceptQuest` setting |
| Work objective: kill quest mob | `QuestValues` (objective tracking) | `AttackQuestMob` (`tick_attack_quest_mob`) | COVERED | Loots its own kills first (`LootNearest`) |
| Work objective: use GO | `QuestAction` | `UseQuestObject` | COVERED | Throttled log scan |
| Work objective: speak-to NPC | `TalkToQuestGiverAction` | `TalkToQuestNpc` | COVERED | |
| Work objective: loot container | — (PlayerBots via loot) | `LootQuestContainer` | COVERED | e.g. Deathknell equipment boxes |
| Work objective: buy required item | — | `BuyQuestItems` | COVERED | Buys Coarse Thread etc. from nearby vendor — beyond PlayerBots |
| Turn in completed quest | `QuestAction`, `RpgEndQuestAction` | `tick_turn_in_quest` `TurnInQuest` | COVERED | Matches the right (npc,quest) pair; LOS hand-in through bars |
| Choose quest reward | `QuestRewardActions` | seam `bot_turn_in_quest` (world-core) | COVERED (seam) | Reward selection lives behind the World seam, not in the bot crate |
| Abandon trivial/grey quests | `DropQuestAction` | `AbandonGreyQuests` (`tick_abandon_grey_quests`) | COVERED | Auto-drops greys; PlayerBots `DropQuest` is a manual command — Rust automates it |
| Escort / timed quest pacing | `QuestStrategies` escort | `EscortQuestNpc` | COVERED | Follows escort NPC, combat handles ambushes |
| Share quest with party | `ShareQuestAction` | `Bt::ShareQuest` leaf | GAP | Leaf exists but `share_quest(0)` passes a placeholder id, host impl is the default stub, and it is wired into **no** subtree |
| Query/List quests (chat cmds) | `QueryQuestAction`, `ListQuestsActions` | — | DIFFERENT-BY-DESIGN | Player-facing debug chat commands; not part of autonomous behaviour |
| GM instant-complete quest | `AutoCompleteQuestAction` | — | DIFFERENT-BY-DESIGN | Cheat/config toggle, intentionally absent |
| **Travel to quest giver/objective/taker** | `ChooseTravelTargetAction`, `TravelStrategy` (Q purposes) | `planner.rs` quest purposes (gated) | **PARTIAL** | `QUESTING_BEHAVIOR_IMPLEMENTED=false` — quest purposes never raised; bots quest only where a giver is incidentally nearby, primary travel fallback is GRIND. Single biggest divergence |
| TravelTarget lifecycle FSM | `TravelMgr.h` `TravelTarget` | `travel/target.rs` | COVERED | Faithful PREPARE→READY→TRAVEL→WORK→COOLDOWN→EXPIRED port w/ retry/extend timers |
| Choose destination by purpose | `ChooseTravelTargetAction` | `tick_choose_travel_target`, `planner::evaluate_needs` | PARTIAL | Only REPAIR/VENDOR/GRIND (+guild orders) raised autonomously; TRAINER/GATHER/EXPLORE/BOSS/AH/MAIL purposes defined but not driven |
| Cross-zone node graph (A* over walk/portal/transport/flight) | `TravelNode.cpp/.h` (~3500 lines), `TravelMgr.cpp` | `travel/graph.rs` (same-map check only) | GAP / DIFFERENT-BY-DESIGN | No A* node graph; routing intelligence pushed to World seam (`cross_continent_travel`, walk-to-nearest-FM). Functional but no multi-hop node routing |
| Continental flight (taxi) | `TaxiAction`, `RpgTaxiAction` | `TakeTaxi` (`tick_take_taxi`), `strategies/travel.rs` | COVERED | Walks to nearest FM, single taxi; Running during flight so it won't fight the spline |
| Cross-continent boat/zeppelin | `TravelNode` transport links | `CrossContinentTravel` (`tick_cross_continent`) | COVERED | Walk-to-dock + core carries bot across |
| Meeting-stone summon queue | `UseMeetingStoneAction` | `UseMeetingStone`, `AcceptSummon` | COVERED | |
| Area-trigger fire / reach portal | `AreaTriggerAction`, `ReachAreaTriggerAction` | `ActivateAreaTrigger`, `ReachAreaTrigger` (`tick_guild_meeting_travel` area logic) | COVERED | Fires `CMSG_AREATRIGGER` standing on one; follows master through instance portals |
| Explore unvisited areas | `ChooseTravelTargetAction` EXPLORE | EXPLORE purpose defined, dropped from `evaluate_needs` | GAP | Deliberately removed (always resolved a ~1000y dest and shadowed local RPG); exploration only happens incidentally |
| Remember/discover taxi nodes at runtime | `RememberTaxiAction`, `RpgDiscoverAction` | `factory/taxi_nodes.rs` `InitTaxiNodes` | DIFFERENT-BY-DESIGN | Taxi mask pre-seeded at factory time instead of learned on visit |
| Teleport (anti-stuck / summon) | `TeleportAction` | anti-wedge teleport watchdog (`bot/tick.rs`) | COVERED | Relocates a genuinely stuck bot to its goal |
| Pick grind target (level band, elite skip) | `GrindTargetValue`, `GrindingStrategy` | `tick_grind` | COVERED | `-8..+2` level band, solo elite skip, avoid-mobs approach routing |
| Grind kill loop | `GrindingStrategy` | `grind_subtree`, `tick_grind` | COVERED | |
| Travel to a grind spot | `GrindTargetValue` | `TravelPurpose::GRIND` (primary fallback) | COVERED | Promoted to primary discretionary need while questing-travel is gated |
| Choose RPG target / possible targets | `ChooseRpgTargetAction`, `PossibleRpgTargetsValue` | `tick_rpg_visit` / `tick_rpg_interact` NPC scan | COVERED | Holds target until reached (continuous walk, no dither) |
| Move to RPG target | `MoveToRpgTargetAction` | inside `RpgVisitNpc`/`RpgInteractNpc` | COVERED | |
| Gossip-talk an NPC | `RpgGossipTalkAction` | `RpgInteractNpc`, `RpgVisitNpc` | COVERED | |
| Town errands (repair/sell/turn-in batched) | `RpgRepairAction`, `RpgSellAction`, errands | `RpgErrands` (`tick_rpg_errands`) + `town_errand` batching | COVERED | Batches all town chores in one visit before resuming |
| Heal a hurt friendly NPC | `RpgHealAction` | `RpgHeal` (`tick_rpg_heal`) | COVERED | Highest-weight rpg sub-action mirrored |
| Craft to pass time | `RpgCraftAction`, `SetCraftAction` | `RpgCraft` (`tick_rpg_craft`) | COVERED | Gated on `rpg craft` flag (OFF for random bots, as upstream) |
| Enchant another bot's gear | `RpgEnchantAction` | `RpgEnchant` (`tick_rpg_enchant`) | COVERED | |
| Trade useful/junk to a bot | `RpgTradeUsefulAction` | `RpgAcceptGive`, `RpgTradeGive` | COVERED | Accept-before-give ordering preserved |
| Emote | `RpgEmoteAction` | `RpgEmote` (`tick_rpg_emote`) | COVERED | |
| Wander purposefully | `WanderStrategy`, `MoveRandomAction` | `RpgWander` (`tick_rpg_wander`), `strategies/wander.rs` | COVERED | Short re-roll so legs string together |
| Stay / idle in place | `RpgStayAction` | `StopMoving`, Stay/Guard modes | COVERED | |
| Fishing | (rpg work/fishing) | `GoFishing`, `ContinueFishing`, `tick_fish` | COVERED | Sticky once a line is out |
| Suggest what to do (LFG/trade/rep chatter) | `SuggestWhatToDoAction` | `suggest.rs` `broadcast`, `suggest/texts.rs` catalog | COVERED | Full enUS catalog (suggest_something/instance/quest/trade/faction/sell), wired into BT |
| Queue BG via battlemaster | `RpgQueueBgAction` | `QueueBg` (`tick_queue_bg`) | COVERED | |
| Buy guild petition/charter | `RpgBuyPetitionAction` | `TravelPurpose::PETITIONER` + guild-creation actions | COVERED | |
| AI/LLM chat | `RpgAIChatAction` | `chat_reply.rs` canned catalog | DIFFERENT-BY-DESIGN | Canned reply/greeting catalogs, no LLM |
| Initiate a duel | `RpgDuelAction` | `AcceptDuelRequest`/`DeclineDuelRequest` only | GAP | Bot responds to duels but never starts one |
| Set home bind (hearth point) | `RpgHomeBindAction`, `SetHomeAction` | — | GAP | Hearthstone *use* exists; setting a new bind at an innkeeper does not |
| Autonomous mail (check/collect/send) | `RpgGetMailAction`, `CheckMail/Mail/SendMailAction` | manual command only | GAP | `MAIL` travel purpose defined but no autonomous mail behaviour |
| Individual AH buy/sell | `RpgAHBuyAction`, `RpgAHSellAction` | `item_usage.rs` price logic + `random_mgr/ah_mirror.rs` + guild AH orders | PARTIAL | AH price/profitability logic and population-level AH mirror exist; per-bot RpgAHSell/Buy posting routed through random_mgr/guild rather than an individual rpg sub-action |
| Gather nearby node (mine/herb/skin) | (gathering profession) | `GatherNode`, `gather_subtree`, `HasGatheringSkill` | COVERED | Out-of-combat throttled gather |
| Reveal gathering node (minimap track) | `RevealGatheringItemAction` | `RevealGatheringNode` | COVERED | |
| Travel to a gathering field | `ChooseTravelTargetAction` gather purposes | gather purposes defined, not raised | PARTIAL | Gathering is opportunistic (nearby nodes) only; no routing to ore/herb fields |
| Train skills at trainer | `TrainerAction`, `RpgTrainAction` | `tick_learn_trainer_spells` `LearnTrainerSpells` | COVERED | |
| Set/learn a craft skill (factory) | `SkillAction`, `SetCraftAction` | `factory/skills.rs`, `factory/init_trade_skills.rs` | COVERED | Trade skills seeded at creation |

## Verified-covered (the load-bearing loop works)

I read the actual Rust implementations rather than trusting names. The quest loop is real and
complete in `world/quest.rs` + `engine/bt.rs:tick_accept_quests/tick_turn_in_quest/`
`tick_attack_quest_mob`: a bot accepts up to 8 quests, works use-object / speak-to / kill /
loot-container / buy-item objectives, loots its own kills, turns in to the correct (npc,quest)
pair with a relaxed LOS hand-in, says a line, and auto-abandons greys. The `TravelTarget` FSM in
`travel/target.rs` is a faithful port of PlayerBots' lifecycle with the same default timers and
retry/extend semantics. Grinding (`tick_grind`) reproduces `GrindTargetValue`'s level band and
elite-skip and adds avoid-mobs approach routing. The RPG/living-world layer is broad and present
(`world/rpg.rs` + the `tick_rpg_*` family): heal, craft, enchant, player-trade, errands with a
batched town-visit, gossip-visit, fishing, emote, wander, and `suggest.rs` broadcasting the full
upstream suggestion catalog. Gathering (`world/gather.rs`), node-reveal, trainer learning, taxi
flight, and cross-continent boats all have real wired implementations. Continental travel works
despite the missing node graph because the routing was moved behind the World seam.

The high-level "what to do" driver is `bdi/desires.rs` + `bdi/intentions.rs` (DIFFERENT-BY-DESIGN
vs PlayerBots' RpgStrategy): a masterless/groupless bot scores GrindMobs+Travel desires and the Follow
subtree's fall-through (quest → travel → grind → rpg) executes them, holding an intention for tens
of seconds with anti-oscillation cooldowns — the "stable purpose held for a long time"
living-world goal. This is a legitimate re-architecture, not a gap.
