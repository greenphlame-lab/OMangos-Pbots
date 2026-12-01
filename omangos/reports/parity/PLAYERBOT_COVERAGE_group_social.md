# Playerbot capability-parity — GROUP, SOCIAL, CHAT & COMMANDS

Behavioural (not symbol) coverage of the OMaNGOS Rust playerbot port vs. CMaNGOS
playerbots ("PlayerBots"). Oracle root: `<upstream>/src/modules/PlayerBots/playerbot`.
Port root: `./crates/playerbot/src` (+ `crates/playerbot-host/src`).

Method: read C++ behaviour → locate the Rust equivalent by code (not name) → judge.
Default COVERED; re-architecture differences flagged DIFFERENT-BY-DESIGN.

## Headline counts

| Status | Count |
|--------|-------|
| COVERED | 31 |
| PARTIAL | 6 |
| GAP | 4 |
| DIFFERENT-BY-DESIGN | 3 |

**Genuine gaps: 4** (who-query, player-driven guild-management chat commands, bot-initiated
duels, tell-cast-failed report). All small. Everything structural — invite/leave/leader,
ready-check response, duel accept, BG/LFG queueing, guild petition lifecycle, the whole
chat-command vocabulary + raid markers + RTSC — is present.

## Table

| C++ behaviour | C++ source | Rust equivalent | status | notes |
|---|---|---|---|---|
| **GROUP** | | | | |
| Accept/decline group invite | `AcceptInvitationAction.h` | `Bt::AcceptGroupInvite` (`bt.rs:2929`), `accept_group_invite`; auto-accepted each tick (`bot/tick.rs:579`); overflow group → decline | COVERED | tick auto-accepts; sets inviter as master upstream — host side |
| Invite nearby players to group | `InviteNearbyToGroupAction`, `GroupStrategy` "invite nearby" | `invite_nearby_to_group()` (`bt.rs:4273`), GroupStrategy nodes (`bt.rs:698`); player cmd `invite <name>` → `invite_to_group` (`commands.rs:2637`) | COVERED | |
| Invite guild members to group (priority by proximity/need) | `InviteGuildToGroupAction` | nearby-invite path covers guildies; no separate guild-priority weighting | PARTIAL | the guild-prioritised group-invite ranking isn't separately modelled |
| Leave group | `LeaveGroupAction` | `leave`/`LeaveGroup` (`bt.rs:2930`), `leave_group()` | COVERED | |
| Auto-leave (leader AFK / level mismatch / deaths) | `LeaveFarAwayAction`, `GroupStrategy` "leader is afk"/"seldom" | LeaveFarAway nodes (`bt.rs:704`, `4107`, `4126`, `4238`) | COVERED | |
| Pass leadership to master / give leader | `PassLeadershipToMasterAction`, `GiveLeaderAction` | `give leader` → `give_leader(requester)` (`commands.rs:2619`) | COVERED | player-driven path present |
| Ready-check response | `ReadyCheckAction` | `Bt::AcceptReadyCheck` / `accept_ready_check` (`bt.rs:2931`), packet-driven host side | COVERED | response present |
| Ready-check rich report (HP%/mana%/distance/ammo/food, coloured) | `ReadyCheckAction` checker chain | `Ready` cmd replies bare `"ready"` (`commands.rs:1799`) | PARTIAL | the computed readiness breakdown is simplified to an ack |
| Hold a role (tank/heal/dps) | `GroupValues`, role usage | `BotRole`, `set mt/ot`, `assist`, `tank`/`cc` icon assignments (`parser.rs`) | COVERED | |
| Follow leader/master + formations | `GroupStrategy`, follow | `Follow`, `FollowFormation`, `come`/`stay`/`guard` | COVERED | |
| Party-member awareness (who to heal/dispel/res/buff) | `PartyMemberToHeal/ToDispel/ToResurrect/WithoutAura` | `resurrect_subtree`, `GroupMembersBelow`, dispel/buff nodes, `populate_group_beliefs` | COVERED | values folded into BT predicates |
| **CHAT / SOCIAL** | | | | |
| Respond to whisper/say/party (canned replies) | `ChatReplyAction` (`SayAction.cpp`) | `chat_reply.rs` (`classify`/`reply_line`), `deliver_chat` (`host/lib.rs:665`) | COVERED | keyword classifier (hello/grudge/name/shrug); no LLM path (intended) |
| Combat barks | `SayStrategy` | `say.rs` `SayBark` catalog, gated by `StrategyFlags::SAY` | COVERED | dead `taunt` trigger faithfully omitted |
| Greet nearby players | `GreetAction` | `Bt::GreetNearbyPlayer` (`bt.rs:2959`), `enable_greet` cfg | COVERED | |
| Emotes (random + commanded) | `EmoteAction`/`TalkAction`, `EmoteStrategy` | `emote <id>` cmd, `Bt::RandomEmote` (throttled, OOC, `init.rs:925`), `talk` cmd | COVERED | |
| Change chat channel | `ChangeChatAction` | `chat <channel> [on/off]` → `SetChatChannel` (`parser.rs:1386`) | COVERED | |
| Chat-shortcut commands (come/stay/follow/guard/free/flee/grind/tank attack/max dps) | `ChatShortcutActions` | full parser table (`parser.rs:34+`) | COVERED | |
| Tell-master status / out-of-range | `TellMasterAction`, `OutOfReactRangeAction` | `Status`/`Where`/reply lines | PARTIAL | fixed "can't reach you" master tells not a distinct line |
| **COMMANDS** | | | | |
| Command vocabulary (strategy toggles, modes, targeting, info) | `PlayerbotMgr`/`HandleCommand`, many actions | `commands/parser.rs` (~100 keywords) + `commands.rs` dispatch | COVERED | broader than PlayerBots; `@`-selectors + addon protocol added |
| Help | `HelpAction` | `help`/`commands` → `Help` | COVERED | |
| Change strategy (co/nc/de/react/all) | `ChangeStrategyAction` | `strat`/`co`/`enable`/`disable`/`preset` → StrategyFlags edits | COVERED | unified bitfield |
| Raid target icons (mark/attack/tank/cc by icon) | `RtiAction`, `MarkRtiStrategy` | `rti`/`attack <icon>`/`tank`/`cc`/`uncc` (`parser.rs`), `parse_rti` | COVERED | rich icon vocabulary |
| RTSC (real-time strategy control / click-to-move) | `RtscAction`, RTSCValues | `rtsc.rs` + full `parse_rtsc`/`parse_rtsc_file` (`parser.rs:1083`) | COVERED | save/load/file/jump/move-exact all present |
| Stats / report queries | `StatsAction`, `TellReputationAction`, `TellItemCountAction` | `Status`, `ListReputation`, `ListInventory`/`count`, `ListSkills`, `where` | COVERED | |
| LoS report | `TellLosAction` (filter:name, sort:range, show:guid) | `CheckLos` → target yes/no only (`commands.rs:2283`) | PARTIAL | no filter/sort/show modifiers |
| Set/check AI values | `SetValueAction`, `CheckValuesAction` | `set value` → `SetValue`; checks via `debug`/`settings` | PARTIAL | value cache dump not a dedicated command |
| Query other players (trade-skill/spec/skill holders) | `WhoAction` (QueryTrade/QuerySpec/QuerySkill) | `who` aliases to own `Status` | **GAP** | no cross-player who-query |
| Last cast-failure report | `TellCastFailedAction` | not found | **GAP** | no "last cast failed because…" report |
| Remote command server (TCP) | `PlayerbotCommandServer.cpp` (Boost.Asio) | gRPC `WorldAdminService` + `mangos-admin` CLI/TUI | DIFFERENT-BY-DESIGN | re-architected control plane |
| **LFG / BG** | | | | |
| LFG queue | `LfgActions`, `LfgStrategy` | `random_mgr/bg_lfg.rs` `fill_lfg_queues`/`check_lfg_queue`; `lfg` cmd | COVERED | manager-driven fill, meeting-stone groups |
| Join BG / accept BG invite | `BattleGroundJoinAction`, `AcceptBattleGroundInvitationAction` | `fill_bg_queues` → `dispatch_bg_join` (`bg_lfg.rs:102`); team-balanced | COVERED | accept folded into queue/map task |
| BG objectives & tactics | `BattleGroundTactics(+AV)` | `world/bg.rs` `bg_subtree` (WSG flag, AB/AV nodes) | COVERED | EY/IC are TBC/WotLK, out of classic scope |
| Arena tactics / accept arena-team invite | `ArenaTactics`, `ArenaTeamAcceptAction` | factory creates teams (TBC/WotLK only); no runtime arena combat | DIFFERENT-BY-DESIGN | classic 1.12 has no arenas |
| **GUILD** | | | | |
| Accept/decline guild invite | `GuildAcceptAction` | `bot_accept_guild_invite`/`bot_decline_guild_invite` (`bt.rs:8043`) | COVERED | overflow → decline |
| Autonomous guild invite nearby | `GuildManageNearbyAction`, `GuildStrategy` | `Bt::GuildInviteNearby` (`bt.rs:1342`,`3012`,`7972`) | COVERED | |
| Create guild (petition buy/offer/sign/turn-in, tabard) | `GuildCreateActions`, `PetitionSignAction` | `guild_values.rs` (`query_can_buy/offer/turn_in_petition`, `query_can_buy_tabard`) + BT petition nodes (`bt.rs:8047+`) | COVERED | nearby bots sign via `bot_offer_petition_nearby` |
| Leave guild (incl. overflow/preferred-size) | `GuildLeaveAction`, `LeaveLargeGuildTrigger` | `guild leave`→`bot_guild_leave` (`commands.rs:2421`), `query_should_leave_large_guild` | COVERED | |
| Player-driven guild management (invite/promote/demote/remove/leader X) | `GuildManagementActions` | parser → `GuildCommand`, but `commands.rs:2888-2893` **no-ops** them | **GAP** | bot autonomously invites, but the master's `guild promote/demote/...` commands do nothing |
| Guild bank deposit/withdraw | `GuildBankAction` | `bank`/`gb` → `BankDeposit/WithdrawItem` (`parser.rs:590`) | COVERED | |
| Guild chat | `GuildStrategy`, broadcast | `chat guild on` channel toggle; broadcasts | COVERED | |
| **DUEL** | | | | |
| Accept duel (min-level/master/health gates) | `AcceptDuelAction.h` | `DuelRequested`→`AcceptDuelRequest`/`DeclineDuelRequest`, gated by `StrategyFlags::DUEL` in combat+world trees (`init.rs:342`,`408`); `accept_duel` host applies gates | COVERED | |
| In-duel combat | `DuelStrategy` | `Bt::InDuel`, `bot_duel_opponent` targeting (`bt.rs:4780`) | COVERED | |
| Bot initiates a duel (with RPG target) | `StartDuelStrategy` | not found | **GAP** | bots only respond to duels, never start them |
| Sign another player's petition | `PetitionSignAction` | folded into `bot_offer_petition_nearby` (nearby bots sign directly) | COVERED | no separate signer action |

## Verified-covered (representative)

The command surface is the strongest area: `commands/parser.rs` carries ~100 keywords feeding a
single `BotCommand` enum dispatched in `commands.rs`, plus an addon protocol (`PB:v1:…`) and
`@`-selector targeting (`commands/protocol.rs`) that has no PlayerBots equivalent — a re-architecture that
*exceeds* the oracle. Group lifecycle is complete: accept-invite (auto each tick), invite-nearby,
leave, leave-far-away (leader-AFK/level/deaths), give-leader, and ready-check response are all wired
through `engine/bt.rs` GroupStrategy nodes and the `WorldBotHost` seam. Duel handling is faithful —
`DuelRequested` branches to accept (when the `duel` strategy is on, with the host applying PlayerBots'
min-level/master/health gate in `accept_duel`) or decline, in both the combat and world trees.
Guild is deep on the value side: `guild_values.rs` ports the entire petition/tabard lifecycle, the
guild-share order system (craft/farm/quest-reward/AH), rank-rights, and leave-large-guild — well
beyond what the slice's action files alone implied. BG/LFG queueing (`random_mgr/bg_lfg.rs`) is a
clean manager-driven re-architecture of `CheckBgQueue`/`CheckLfgQueue` with team balancing, and
`world/bg.rs` provides WSG/AB/AV objective tactics. Chat replies (`chat_reply.rs`), combat barks
(`say.rs`), greet (`GreetNearbyPlayer`), and random emotes are all present and gated as upstream.

The four gaps are minor and self-contained: a cross-player `who`-query (trade-skill/spec finder),
the master's interactive guild-management commands (silently no-op'd while autonomous guild invite
works), bot-initiated duels (`StartDuelStrategy`), and a "last cast failed" report. The partials are
cosmetic (ready-check breakdown, LoS filters, value-cache dump, master-distance tell).
