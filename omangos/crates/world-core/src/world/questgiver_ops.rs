//! Questgiver opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The `CMSG_QUESTGIVER_*` handlers a player runs at a quest giver — status/hello, quest-detail
//! query, accept, request-reward, complete, and choose-reward (the reward grant + item/xp/money/rep
//! payout). All fire on the opcode path (or gossip / quest-share), never on the 20 Hz tick. Grouped
//! here as module free functions over `&mut MapState` (the proven free-fn relocation pattern); the
//! deep quest-log / reward helpers they call stay on `MapState`. Byte-identical bodies, doc
//! comments, and `upstream:` provenance tags carried unchanged.

use shared::ObjectGuid;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::mail_ops;
use super::{
    Instant, MapState, QUEST_FLAGS_PARTY_ACCEPT, QuestPushResult, ScriptKind, apply_rate,
    quest_keeps_starter_item, quest_reputation_gain,
};
use crate::bot_host::MapAccess as _;
use crate::entities::{self, Entity};
use crate::mail;
use crate::quests;
use wire::server::quest_giver::{self, QuestItemRow, QuestRewardRow, RequestItems};

/// Maximum horizontal distance (yards) at which a human master's grouped companion bots mirror
/// quest accepts, speak-to credit, and turn-ins at a questgiver.
const COMPANION_QUEST_SYNC_RANGE: f32 = 60.0;

/// Outcome of [`choose_reward_inner`], distinguishing a clean completion from a bag-full refusal
/// (which a synced companion whispers to its master) and any other silent refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RewardOutcome {
    Rewarded,
    BagsFull,
    Refused,
}

/// Returns every living companion bot in `master`'s group on this map within
/// [`COMPANION_QUEST_SYNC_RANGE`]. Returns empty when `master` is itself a bot or ungrouped, so
/// autonomous bots never recursively trigger companion sync.
fn nearby_companion_bots(world: &MapState, master: ObjectGuid) -> Vec<ObjectGuid> {
    let Some(Entity::Player(master_player)) = world.sim.map.get(master) else {
        return Vec::new();
    };
    if master_player.is_bot {
        return Vec::new();
    }
    let master_pos = master_player.position;
    let Some(roster) = world.sim.group_rosters.get(&master) else {
        return Vec::new();
    };
    roster
        .iter()
        .copied()
        .filter(|&member| {
            member != master
                && matches!(world.sim.map.get(member), Some(Entity::Player(other))
                    if other.is_bot
                        && !other.is_dead()
                        && super::geometry::horizontal_distance(&master_pos, &other.position)
                            <= COMPANION_QUEST_SYNC_RANGE)
        })
        .collect()
}

/// Answers `CMSG_QUESTGIVER_STATUS_QUERY` with the giver's floating icon.
pub(crate) fn questgiver_status_query(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let status = world.dialog_status(player, giver);
    // upstream Eluna: CREATURE/GAMEOBJECT_EVENT_ON_DIALOG_STATUS — the queried questgiver, keyed
    // by entry, routed by giver kind.
    #[cfg(feature = "plugins")]
    match world.sim.map.get(giver) {
        Some(Entity::Creature(_)) => {
            world
                .sim
                .pending_plugin_events
                .push(PendingPluginEvent::CreatureDialogStatus {
                    entry: giver.entry(),
                    guid: giver,
                    player: player_guid,
                    status,
                });
        }
        Some(Entity::GameObject(_)) => {
            world
                .sim
                .pending_plugin_events
                .push(PendingPluginEvent::GameObjectDialogStatus {
                    entry: giver.entry(),
                    guid: giver,
                    player: player_guid,
                    status,
                });
        }
        _ => {}
    }
    // The status rides out as the integer it is. The reference writes its `uint8` parameter as a
    // plain `uint32` with no range check, and the value can come from a script hook — the typed
    // model's closed `QuestGiverStatus` turned anything it did not name into a DROPPED packet, so
    // the giver got no icon at all rather than an unrecognised one.
    // upstream: `PlayerMenu::SendQuestGiverStatus` (Entities/GossipDef.cpp:336-338).
    let (opcode, body) = quest_giver::questgiver_status(giver.raw(), u32::from(status));
    world.send_raw(player_guid, opcode, body);
}

/// Whether `player` may deal with quest giver `giver` through the accept / request-reward /
/// complete / choose-reward opcodes: a creature must be an interactable `UNIT_NPC_FLAG_QUESTGIVER`,
/// a game object an interactable `GAMEOBJECT_TYPE_QUESTGIVER`, and any other giver (a sharing
/// groupmate, an item) needs only the player alive. Called at the opcode boundary — the server's
/// own callers (quest sharing, bots) address givers they already resolved.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::CanInteractWithQuestGiver`.
pub(crate) fn can_interact_with_quest_giver(
    world: &MapState,
    player: ObjectGuid,
    giver: ObjectGuid,
) -> bool {
    if giver.is_creature() {
        world.npc_if_can_interact(player, giver, super::npcflag::QUESTGIVER)
    } else if giver.is_game_object() {
        matches!(world.sim.map.get(giver),
            Some(Entity::GameObject(go)) if go.go_type == entities::go_type::QUESTGIVER)
            && world.go_if_can_interact(player, giver)
    } else {
        matches!(world.sim.map.get(player), Some(Entity::Player(p)) if !p.is_dead())
    }
}

/// `CMSG_QUESTGIVER_HELLO`: the creature's gossip/quest menu, behind the same interaction gate,
/// waypoint pause and script hook as the gossip hello. The gate is
/// `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_NONE)`, which resolves creatures only, so a game
/// object or out-of-reach guid opens nothing.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestgiverHelloOpcode`
pub(crate) fn questgiver_hello(world: &mut MapState, player_guid: ObjectGuid, giver: ObjectGuid) {
    if !world.npc_if_can_interact(player_guid, giver, 0) {
        return;
    }
    // upstream: `if (uint32 pauseTimer = pCreature->GetInteractionPauseTimer())
    // pCreature->GetMotionMaster()->PauseWaypoints(pauseTimer)`.
    world.pause_for_interaction(giver);
    // upstream: `if (sScriptDevAIMgr.OnGossipHello(_player, pCreature)) return;`.
    let mut handled = false;
    world.dispatch_script(giver, |script, ctx| {
        handled = script.on_gossip_hello(ctx, player_guid);
    });
    if handled {
        return;
    }
    // upstream: `PrepareGossipMenu(pCreature, GetDefaultGossipMenuId())` + `SendPreparedGossip`.
    world.npc_hello(player_guid, giver);
}

/// Credits every incomplete quest objective that names creature `entry` for having been TALKED to
/// rather than killed — a "speak to" objective. `source` is the creature that was talked to, echoed
/// back in the tracker toast.
///
/// The bookkeeping is the same counter a kill advances: upstream's own comment on the flag pair is
/// "In fact `SpeakTo` and Kill are quite same: either you can speak to `mob:SpeakTo` or you can't:
/// Kill/Cast", and both arms walk `ReqCreatureOrGOId`/`ReqCreatureOrGOCount` and send
/// `SendQuestUpdateAddCreatureOrGo`. Two things differ from the kill arm, and both are load-bearing:
///
/// * **No raid gate.** `KilledMonsterCredit` refuses credit to a raid group on a quest that is not
///   raid-allowed; `TalkedToCreature` has no such test, so a raid group still gets talk credit.
/// * **Creatures only.** A game-object objective (a negative `ReqCreatureOrGOId`) and a
///   cast-at-creature objective (`ReqSpell != 0`) are both skipped, which falls out of passing a
///   positive `entry` with no cast spell.
///
/// Upstream additionally gates the whole walk on the internal `QUEST_SPECIAL_FLAG_SPEAKTO |
/// QUEST_SPECIAL_FLAG_KILL_OR_CAST` pair. That flag is set by `ObjectMgr::LoadQuests` for exactly
/// the quests that carry a non-zero `ReqCreatureOrGOId` (never from the DB — both bits sit above
/// `QUEST_SPECIAL_FLAG_DB_ALLOWED`), so it is a pure short-circuit: the objective loop's own
/// `reqTarget == entry` test cannot match on a quest without one. Nothing to model.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::TalkedToCreature`] (:13670-13715);
/// the flag derivation is Globals/ObjectMgr.cpp `ObjectMgr::LoadQuests` (:4618)
pub(crate) fn talked_to_creature(
    world: &mut MapState,
    player_guid: ObjectGuid,
    entry: u32,
    source: ObjectGuid,
) {
    let credit = i32::try_from(entry).unwrap_or(0);
    world.quest_credit(player_guid, credit, source, 0, false);
    for bot in nearby_companion_bots(world, player_guid) {
        world.quest_credit(bot, credit, source, 0, false);
    }
}

/// Sends the accept dialog for one quest (hand-serialized; the typed crate's reward records
/// miss the display-id field on the 1.12 wire). upstream: `SendQuestGiverQuestDetails`.
pub(crate) fn questgiver_query_quest(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
) {
    let Some(template) = world.sim.quest_store.get(quest) else {
        return;
    };
    // An item questgiver: the 1.12 client sends this query itself when a "This Item Begins a
    // Quest" item is used, with the item's guid as the giver — the details go back carrying
    // that same guid, so the client's Accept routes through the item too. Only the item's own
    // `startquest` may be detailed through it. upstream: `HandleQuestgiverQueryQuestOpcode`'s
    // `pObject->HasQuest(quest)` via `Item::HasQuest` (`GetProto()->StartQuest == quest_id`).
    if giver.is_item() {
        let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
            return;
        };
        let starts_quest = player.items.iter().any(|item| {
            item.guid == giver
                && world
                    .sim
                    .loot_state
                    .store
                    .item_template(item.entry)
                    .is_some_and(|t| t.start_quest == quest)
        });
        if !starts_quest {
            return;
        }
    }
    let rate_drop_money = world.sim.config.rate.drop.money;
    let (opcode, body) = quests::quest_details(giver.raw(), template, rate_drop_money, |item| {
        world
            .sim
            .loot_state
            .store
            .item_info(item)
            .map_or(0, |info| info.display_id)
    });
    world.send_raw(player_guid, opcode, body);
}

/// Accepts a quest into the log. upstream: `WorldSession::HandleQuestgiverAcceptQuestOpcode`
/// + `Player::AddQuest`.
pub(crate) fn questgiver_accept_quest(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
) {
    accept_quest_inner(world, player_guid, giver, quest, false);
}

fn accept_quest_inner(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
    synced_companion: bool,
) {
    let Some(template) = world.sim.quest_store.get(quest).cloned() else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // An item questgiver (a looted "This Item Begins a Quest" note): the guid must be an item
    // the player owns whose template starts exactly this quest. upstream:
    // `HandleQuestgiverAcceptQuestOpcode`'s `pObject->HasQuest(quest)` via `Item::HasQuest`
    // (`GetProto()->StartQuest == quest_id`, Item.h) — `GetObjectByTypeMask` only ever
    // resolves an item guid to the player's own items.
    // A rejected giver or a quest the player cannot take drops any pending share offer with it.
    // upstream: both of `HandleQuestgiverAcceptQuestOpcode`'s early returns run
    // `CloseGossip(); ClearDividerGuid();`.
    let item_giver = if giver.is_item() {
        let Some(owned) = player.items.iter().find(|item| item.guid == giver) else {
            world.sim.quest_dividers.remove(&player_guid);
            return;
        };
        if world
            .sim
            .loot_state
            .store
            .item_template(owned.entry)
            .is_none_or(|t| t.start_quest != quest)
        {
            world.sim.quest_dividers.remove(&player_guid);
            return;
        }
        Some((owned.entry, owned.bag, owned.slot))
    } else {
        None
    };
    if !world.quest_offer_available(player, &template) {
        if !synced_companion {
            // Name the refusal instead of closing in silence. The fork is upstream's evaluation
            // order: `CanTakeQuest` runs every other predicate first and answers
            // `SMSG_QUESTGIVER_QUEST_INVALID`; only once those all pass does `CanAddQuest` consult
            // `SatisfyQuestLog` and answer `SMSG_QUESTLOG_FULL`. So a full log with a wrong-race
            // quest reports the race, not the log.
            //
            // The reason byte is `INVALIDREASON_DONT_HAVE_REQ` (0), which is upstream's documented
            // "this is default case" and the only value every classic `Satisfy*` predicate that
            // lacks a specific code passes. Deriving the more specific codes means splitting
            // `can_take` into per-predicate verdicts, which is a larger change than this send.
            //
            // upstream: classic/src/game/Quests/QuestHandler.cpp
            // `HandleQuestgiverAcceptQuestOpcode` (:143, :156) →
            // `Player::SendCanTakeQuestResponse` (Player.cpp:13900) / `Player::SatisfyQuestLog`
            // (Player.cpp:12891).
            const INVALIDREASON_DONT_HAVE_REQ: u32 = 0;
            if world.quest_offer_available_ignoring_log_space(player, &template) {
                let (opcode, body) = wire::server::quest_log::questlog_full();
                world.send_raw(player_guid, opcode, body);
            } else {
                let (opcode, body) =
                    wire::server::quest_log::quest_invalid(INVALIDREASON_DONT_HAVE_REQ);
                world.send_raw(player_guid, opcode, body);
            }
            world.sim.quest_dividers.remove(&player_guid);
        }
        return;
    }
    // The groupmate whose share put this quest in front of the player hears that it was taken, and
    // the offer is spent. upstream: `if (Player* pPlayer = FindPlayer(GetDividerGuid()))
    // { pPlayer->SendPushToPartyResponse(_player, QUEST_PARTY_MSG_ACCEPT_QUEST); ClearDividerGuid(); }`
    if !synced_companion
        && let Some(&sharer) = world.sim.quest_dividers.get(&player_guid)
        && matches!(world.sim.map.get(sharer), Some(Entity::Player(_)))
    {
        world.send_push_to_party_response(sharer, player_guid, QuestPushResult::ACCEPT_QUEST);
        world.sim.quest_dividers.remove(&player_guid);
    }
    // The starting item is consumed on accept unless the quest wants it back: its entry is one
    // of the quest's required items or its source item (then the player keeps it, and the
    // source-item grant below sees it as already held). Destroyed *before* the log add so the
    // freed bag slot can receive the quest's source item, mirroring upstream's order.
    // upstream: `Player::AddQuest`'s `TYPEMASK_ITEM` branch (`DestroyItem(bag, slot, true)`
    // when `notRequiredItem`) ahead of `GiveQuestSourceItemIfNeed`.
    if let Some((entry, bag, slot)) = item_giver
        && !quest_keeps_starter_item(&template, entry)
    {
        world.destroy_item(player_guid, bag, slot, 0);
    }
    world.add_quest_to_log(player_guid, giver, quest);
    if synced_companion {
        // Synced companion accepts mirror the master's log entry without re-firing the giver's
        // quest-start / escort scripts or re-broadcasting party confirmations.
        return;
    }
    raise_party_accept_confirmations(world, player_guid, &template);
    // upstream: Player::AddQuest → quest_template.StartScript, unique by the questgiver
    // (Player.cpp:12534 `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE`).
    world.start_dbscript_with(
        ScriptKind::QuestStart,
        template.start_script,
        giver,
        player_guid,
        Instant::now(),
        super::ScriptExec::Source,
    );
    // A native script on the giver hears the accept (the doctor starts triage). A creature
    // giver runs its `CreatureScript`; a gameobject giver runs its `GoUseScript` (Anachronos's
    // Crystalline Tear, `go_beached_quest`) — `dispatch_script` is a no-op for a GO guid.
    // upstream: the `pQuestAcceptNPC` / `pGOQuestAccept` callbacks.
    world.dispatch_script(giver, |script, ctx| {
        script.on_quest_accept(ctx, player_guid, quest);
    });
    world.dispatch_go_quest_accept(giver, player_guid, quest);
    // upstream Eluna: CREATURE_EVENT_ON_QUEST_ACCEPT / GAMEOBJECT_EVENT_ON_QUEST_ACCEPT — the
    // same accept funnel, keyed by the questgiver's entry, routed by giver kind (creature vs
    // gameobject questgiver).
    #[cfg(feature = "plugins")]
    match world.sim.map.get(giver) {
        Some(Entity::Creature(_)) => {
            world
                .sim
                .pending_plugin_events
                .push(PendingPluginEvent::CreatureQuestAccept {
                    entry: giver.entry(),
                    guid: giver,
                    player: player_guid,
                    quest,
                });
        }
        Some(Entity::GameObject(_)) => {
            world
                .sim
                .pending_plugin_events
                .push(PendingPluginEvent::GameObjectQuestAccept {
                    entry: giver.entry(),
                    guid: giver,
                    player: player_guid,
                    quest,
                });
        }
        _ => {}
    }
    // Mirror creature/gameobject quest accepts to nearby grouped companion bots. Player-shared
    // quests are already auto-accepted for bots in `push_quest_to_party`, and item-started quests
    // require owning the drop item.
    if giver.is_creature() || giver.is_game_object() {
        sync_companion_bots_accept(world, player_guid, giver, &template);
    }
}

/// Auto-accepts `template` for each nearby grouped companion bot that qualifies, whispering the
/// master when accepted or when blocked solely by a full quest log.
fn sync_companion_bots_accept(
    world: &mut MapState,
    master: ObjectGuid,
    giver: ObjectGuid,
    template: &quests::QuestTemplate,
) {
    for bot in nearby_companion_bots(world, master) {
        let (can_take, log_full_only) = match world.sim.map.get(bot) {
            Some(Entity::Player(other)) => {
                if world.quest_offer_available(other, template) {
                    (true, false)
                } else {
                    (
                        false,
                        world.quest_offer_available_ignoring_log_space(other, template),
                    )
                }
            }
            _ => (false, false),
        };
        if can_take {
            accept_quest_inner(world, bot, giver, template.entry, true);
            if matches!(world.sim.map.get(bot), Some(Entity::Player(other))
                if other.quest_slot(template.entry).is_some())
            {
                let msg = format!("Quest accepted: {}", template.title);
                world.bot_whisper(bot.raw(), master.raw(), &msg);
            }
        } else if log_full_only {
            let msg = format!("Cannot accept {} — my quest log is full.", template.title);
            world.bot_whisper(bot.raw(), master.raw(), &msg);
        }
    }
}

/// A `QUEST_FLAGS_PARTY_ACCEPT` quest raises a confirmation box on every groupmate who could take
/// it the moment one member accepts: each gets `accepter` as their divider (so their
/// `CMSG_QUEST_CONFIRM_ACCEPT` routes back to it), an empty `SMSG_GOSSIP_COMPLETE` to shut whatever
/// window they have open, and the box itself. A no-op for every other quest.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp
/// `WorldSession::HandleQuestgiverAcceptQuestOpcode`'s `QUEST_FLAGS_PARTY_ACCEPT` arm
/// (+ classic/src/game/Entities/Player.cpp `Player::SendQuestConfirmAccept`)
fn raise_party_accept_confirmations(
    world: &mut MapState,
    accepter: ObjectGuid,
    template: &quests::QuestTemplate,
) {
    if template.flags & QUEST_FLAGS_PARTY_ACCEPT == 0 {
        return;
    }
    let roster = world
        .sim
        .group_rosters
        .get(&accepter)
        .cloned()
        .unwrap_or_default();
    for member in roster {
        // upstream: `pPlayer->CanTakeQuest(qInfo, true)`, the same gate the accept itself ran.
        // Server-side bots have no client to answer `SMSG_QUEST_CONFIRM_ACCEPT` (putting one in
        // `quest_dividers` would leave it permanently BUSY on later shares); nearby companion bots
        // are auto-accepted directly by `sync_companion_bots_accept`.
        let eligible = match world.sim.map.get(member) {
            Some(Entity::Player(other)) => {
                !other.is_bot && world.quest_offer_available(other, template)
            }
            _ => false,
        };
        if !eligible {
            continue;
        }
        world.sim.quest_dividers.insert(member, accepter);
        // `PlayerMenu::CloseGossip` writes an empty `SMSG_GOSSIP_COMPLETE` and nothing else — it does
        // NOT clear the server-side menu, so routing this through the port's menu-clearing
        // `close_gossip` would introduce a divergence.
        let (opcode, body) = wire::server::gossip::gossip_complete();
        world.send_raw(member, opcode, body);
        let (opcode, body) = wire::server::quest_log::confirm_accept(
            template.entry,
            &template.title,
            accepter.raw(),
        );
        world.send_raw(member, opcode, body);
    }
}

/// The request-items screen's Continue button: a completable quest moves on to the reward
/// offer (re-sending the request screen here would loop the dialog forever).
///
/// upstream: `WorldSession::HandleQuestgiverRequestRewardOpcode`.
pub(crate) fn questgiver_request_reward(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
) {
    let Some(template) = world.sim.quest_store.get(quest).cloned() else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let status = player.quest_status(quest);
    let completable = status == quests::status::COMPLETE
        || (template.is_auto_complete() && status != quests::status::NONE);
    if !completable {
        return;
    }
    world.send_offer_reward(player_guid, giver, &template);
}

pub(crate) fn questgiver_complete_quest(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
) {
    let Some(template) = world.sim.quest_store.get(quest).cloned() else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // A repeatable quest not yet COMPLETE may be turned in without being held at all; everything
    // else asks whether the player could be rewarded right now. A quest the player does not hold
    // still gets its panel, just not completable.
    // upstream: classic/src/game/Quests/QuestHandler.cpp `HandleQuestgiverCompleteQuest`.
    let completable =
        if player.quest_status(quest) != quests::status::COMPLETE && template.is_repeatable() {
            world.can_complete_repeatable_quest(player_guid, &template)
        } else {
            world.can_reward_quest(player_guid, &template)
        };
    send_quest_giver_request_items(world, player_guid, giver, &template, completable, false);
}

/// The request-items panel for `template`, or — for a quest with no request text, or nothing to
/// hand in and `completable` — straight on to the reward offer. `close_on_cancel` is set when the
/// panel was opened directly from the giver (the lone-quest path), so cancelling it closes the
/// dialog instead of going back to a quest list.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverRequestItems`
pub(crate) fn send_quest_giver_request_items(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    template: &quests::QuestTemplate,
    completable: bool,
    close_on_cancel: bool,
) {
    let quest = template.entry;
    let required_items: Vec<QuestItemRow> = template
        .req_item
        .iter()
        .zip(&template.req_item_count)
        .filter(|&(&item, _)| item != 0)
        .map(|(&item, &count)| QuestItemRow {
            item,
            count,
            display_id: world
                .sim
                .loot_state
                .store
                .item_info(item)
                .map_or(0, |info| info.display_id),
        })
        .collect();

    // `HandleQuestgiverCompleteQuest` does call `SendQuestGiverRequestItems` unconditionally — but
    // that function is where the branch lives, and it skips its own packet entirely for a quest
    // with nothing to hand in: "We can always call to RequestItems, but this packet only goes out
    // if there are actually items. Otherwise, we'll skip straight to the OfferReward."
    // Sending REQUEST_ITEMS regardless leaves the client on a collection panel for a quest that
    // asks for nothing, and it never advances to the reward — every no-item turn-in is stuck.
    //
    // An earlier attempt at this short-circuit was reverted because the reward panel stuck open.
    // That is what happens if the no-items arm fires while the quest is not completable: the client
    // gets a reward offer it cannot accept. The reference guards on `Completable` for exactly that
    // reason, and the empty-text arm is unconditional because a quest with no request text has no
    // collection panel to render. Both conditions are reproduced verbatim here.
    // upstream: `PlayerMenu::SendQuestGiverRequestItems` (Entities/GossipDef.cpp:531).
    if template.request_items_text.is_empty() || (required_items.is_empty() && completable) {
        world.send_offer_reward(player_guid, giver, template);
        return;
    }

    // The four trailing flag words the client ANDs for its Complete button are constants in the
    // builder; only `completable` varies, and it rides the second of them.
    // upstream: `SendQuestGiverRequestItems` — 0x02, completable ? 3 : 0, 0x04, 0x08.
    let (opcode, body) = wire::server::quest_giver::request_items(&RequestItems {
        giver: giver.raw(),
        quest_id: quest,
        title: &template.title,
        request_items_text: &template.request_items_text,
        // The quest's COMPLETE or INCOMPLETE emote pair, chosen by `Completable`.
        // upstream: GossipDef.cpp `PlayerMenu::SendQuestGiverRequestItems` (:543-552)
        emote_delay: if completable {
            template.complete_emote.1
        } else {
            template.incomplete_emote.1
        },
        emote: if completable {
            template.complete_emote.0
        } else {
            template.incomplete_emote.0
        },
        close_on_cancel,
        // Only the CHARGE is shown: the reference clamps a paying quest's money to zero on this
        // panel. upstream: `GetRewOrReqMoney() < 0 ? -GetRewOrReqMoney() : 0`.
        required_money: template.rew_or_req_money.min(0).unsigned_abs(),
        required_items: &required_items,
        completable,
    });
    world.send_raw(player_guid, opcode, body);
}

/// Reward amounts a plugin has already had its say on, resolved by the caller *before* the turn-in
/// runs.
///
/// Quest rewards are the one modifier site that cannot simply defer: the amounts go both to the
/// player and into `SMSG_QUESTGIVER_QUEST_COMPLETE`, the panel the client shows. Hooking only the
/// grant would make the completion window disagree with the experience bar and the coin actually
/// banked; hooking both would apply the modifier twice. So the command arm resolves the pair once
/// through the hooks and hands it in here, and the turn-in uses it for the grant *and* the panel.
///
/// Always `None` in a build without the plugin layer — there is nobody to adjust anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RewardAdjust {
    /// The experience to grant.
    pub xp: u32,
    /// The signed money delta: positive pays out, negative charges a pay-quest.
    pub money: i64,
}

/// The experience and signed money delta a turn-in of `template` pays a level-`player_level`
/// character, with the server rates folded in.
///
/// The single implementation of both amounts, so the arm that offers them to a plugin and the turn-in
/// that grants them cannot drift apart.
///
/// Money: positive rewards add; negative (required money) subtracts; at the level cap the XP value
/// converts to money instead.
///
/// The money reward runs through the `GetRewOrReqMoney` accessor, which scales a *reward* by
/// Rate.Drop.Money and leaves a *charge* alone — the raw `rew_or_req_money` field must not be read
/// here (776 of the 4,245 vanilla templates pay out). At the level cap the XP value converts to
/// money, also scaled by Rate.Drop.Money, from the `max_level_money()` accessor, which yields 0 for a
/// `QUEST_FLAGS_NO_MONEY_FROM_XP` (0x100) quest — the raw `rew_money_max_level` field must not be read
/// here either (139 of the 4,245 vanilla templates carry that flag with a non-zero column).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RewardQuest`
///           — `GiveXP(..)` + `ModifyMoney(pQuest->GetRewOrReqMoney())`
///           + `ModifyMoney(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`.
pub(crate) fn quest_reward_values(
    template: &quests::QuestTemplate,
    player_level: u8,
    max_level: u8,
    config: &crate::config::ServerConfig,
) -> (u32, i64) {
    let xp = if player_level >= max_level {
        0
    } else {
        apply_rate(template.xp_value(player_level), config.rate.xp.quest)
    };
    let mut money = i64::from(template.rew_or_req_money_scaled(config.rate.drop.money));
    if player_level >= max_level {
        money += i64::from(crate::loot::scale_money(
            template.max_level_money(),
            config.rate.drop.money,
        ));
    }
    (xp, money)
}

/// Finishes a quest: required items leave, rewards land, money and XP pay out.
/// upstream: `Player::RewardQuest`.
pub(crate) fn questgiver_choose_reward(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
    reward: u32,
    adjust: Option<RewardAdjust>,
) {
    let _ = choose_reward_inner(world, player_guid, giver, quest, reward, adjust, false);
}

// One turn-in end-to-end; the length is the reward fan-out, not branching complexity.
#[expect(clippy::too_many_lines)]
fn choose_reward_inner(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    quest: u32,
    reward: u32,
    adjust: Option<RewardAdjust>,
    synced_companion: bool,
) -> RewardOutcome {
    // upstream: `MaxPlayerLevel` (quest XP converts to money at the cap).
    let max_level = world.sim.config.server.max_player_level;
    // No gossip-complete on the turn-in itself: the reward panel closes off the
    // `SMSG_QUESTGIVER_QUEST_COMPLETE` sent below, and a `SMSG_GOSSIP_COMPLETE` here would instead
    // leave that panel stuck open. The gossip menu of a gossip-driven giver was already closed
    // when its reward offer replaced it (see `questgiver_complete_quest`).
    let Some(template) = world.sim.quest_store.get(quest).cloned() else {
        return RewardOutcome::Refused;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return RewardOutcome::Refused;
    };
    let status = player.quest_status(quest);
    // A companion bot turning in alongside its human master may still be INCOMPLETE on a
    // non-repeatable, non-pay-gold quest (e.g. a drop-collection quest where the master finished
    // looting first). Repeatable and pay-gold quests stay strictly gated so they cannot be
    // farmed for free.
    let waive_objectives =
        synced_companion && !template.is_repeatable() && template.rew_or_req_money >= 0;
    let in_log = if waive_objectives {
        status != quests::status::NONE
    } else {
        status == quests::status::COMPLETE
            || (template.is_auto_complete() && status != quests::status::NONE)
    };
    // `CanRewardQuest(pQuest, reward, true)`: the quest must be complete and not yet rewarded, every
    // DELIVER item must be in the BAGS (a banked or sold-off item refuses with
    // `EQUIP_ERR_ITEM_NOT_FOUND`), and a "pay N gold" quest must still have the gold. A refusal
    // shows the reward panel again. upstream: classic/src/game/Quests/QuestHandler.cpp
    // `HandleQuestgiverChooseRewardOpcode` (:372-382) — `else SendQuestGiverOfferReward(..)`.
    let refusal = if !in_log {
        Some(super::RewardRefusal::Silent)
    } else if waive_objectives {
        if player.completed_quests.contains(&template.entry) {
            Some(super::RewardRefusal::Silent)
        } else {
            None
        }
    } else {
        world.reward_quest_refusal(player_guid, &template)
    };
    if let Some(refusal) = refusal {
        if !synced_companion {
            if refusal == super::RewardRefusal::ItemMissing {
                world.inventory_fail(player_guid, crate::inventory::fail::NOT_FOUND);
            }
            world.send_offer_reward(player_guid, giver, &template);
        }
        return RewardOutcome::Refused;
    }
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return RewardOutcome::Refused;
    };
    // The chosen reward indexes the non-zero choice list.
    let choices: Vec<(u32, u32)> = template
        .rew_choice_item
        .iter()
        .zip(&template.rew_choice_count)
        .filter(|&(&item, _)| item != 0)
        .map(|(&item, &count)| (item, count))
        .collect();
    let chosen = if choices.is_empty() {
        None
    } else {
        match choices.get(reward as usize) {
            Some(&pair) => Some(pair),
            None => return RewardOutcome::Refused, // out-of-range choice: ignore, like the reference
        }
    };
    let fixed: Vec<(u32, u32)> = template
        .rew_item
        .iter()
        .zip(&template.rew_item_count)
        .filter(|&(&item, _)| item != 0)
        .map(|(&item, &count)| (item, count))
        .collect();
    // The level before any grant: the payout AND the panel read it, so a turn-in that dings the cap
    // shows the experience it granted. Upstream re-reads the post-`GiveXP` level in
    // `SendQuestReward`; see `UPSTREAM_BUGS.md` (A turn-in that reaches the level cap shows no XP
    // and money it never paid).
    let player_level = player.level;
    // Capacity pre-check, run BEFORE the required items are taken and using the very placement walk
    // that will later place the reward: every reward is planned against ONE accumulator of already
    // claimed positions, so partial stacks and free slots are counted exactly where the grant will
    // find them — backpack, equipped bags, merges and fresh slots alike. A reward that cannot be
    // placed refuses the whole turn-in here, with the quest items still in the bag; an estimate that
    // disagrees with the grant is what let a turn-in destroy them and then hand back nothing.
    // upstream: `Player::CanRewardQuest` (Player.cpp:12499) calling `CanStoreNewItem(NULL_BAG,
    // NULL_SLOT, dest, ...)` once per reward against a shared `dest`, ahead of `RewardQuest`'s
    // `DestroyItemCount`.
    let mut reserved: Vec<(u8, u8)> = Vec::new();
    for &(item, count) in fixed.iter().chain(chosen.iter()) {
        match world.store_new_item_plan(player_guid, item, count.max(1), None, &reserved) {
            Ok(plan) => {
                reserved.extend(plan.destinations.iter().map(|&(bag, slot, _)| (bag, slot)));
            }
            Err(code) => {
                // The same `CanRewardQuest` refusal: the error, then the reward panel again.
                if !synced_companion {
                    world.inventory_fail(player_guid, code);
                    world.send_offer_reward(player_guid, giver, &template);
                }
                return RewardOutcome::BagsFull;
            }
        }
    }
    // Past every rejection gate above — the turn-in is committed from here on.
    #[cfg(feature = "metrics")]
    metrics::counter!("world_quests_completed_total").increment(1);

    if !synced_companion {
        // A native script on the giver hears the turn-in first (a creature collector; the Scarab
        // Gong GO is handled below). A handler that calls `ctx.suppress_quest_end()` fully consumed
        // the turn-in and suppresses the default DB completescript — Darkshore `npc_terenthis`
        // dedup-guards the DB-driven Selarin/Grimclaw summon this way. The flag is cleared before
        // the hook and read after. upstream: the `pQuestRewardedNPC` callback's `bool` return
        // gating `quest_template.CompleteScript`.
        world.sim.quest_end_suppressed = false;
        world.dispatch_script(giver, |script, ctx| {
            script.on_quest_rewarded(ctx, player_guid, quest);
        });
        // upstream: Player::RewardQuest → quest_template.CompleteScript, unique by the questgiver
        // (Player.cpp:12713 `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE`).
        if !std::mem::take(&mut world.sim.quest_end_suppressed) {
            world.start_dbscript_with(
                ScriptKind::QuestEnd,
                template.complete_script,
                giver,
                player_guid,
                Instant::now(),
                super::ScriptExec::Source,
            );
        }
        // upstream Eluna: CREATURE_EVENT_ON_QUEST_REWARD — the turn-in is committed (capacity
        // checks passed). Keyed by the questgiver's entry, only when the giver is a creature.
        #[cfg(feature = "plugins")]
        if matches!(world.sim.map.get(giver), Some(Entity::Creature(_))) {
            world
                .sim
                .pending_plugin_events
                .push(PendingPluginEvent::CreatureQuestReward {
                    entry: giver.entry(),
                    guid: giver,
                    player: player_guid,
                    quest,
                });
        }
    }
    // Take the required turn-in items (for a synced companion holding fewer than `required`,
    // `take_item` cleanly consumes whatever they carry and stops).
    for (&item, &required) in template.req_item.iter().zip(&template.req_item_count) {
        if item != 0 {
            world.take_item(player_guid, item, required);
        }
    }
    // Hand over the rewards. The push toasts the reward into the bag but stays out of the chat
    // log — the client's quest-completion feedback already announces it, so a visible push line
    // would double it. upstream: `Player::RewardQuest`'s `SendNewItem(..., showInChat = false)`.
    world.sim.grant_chat_suppressed = true;
    for &(item, count) in fixed.iter().chain(chosen.iter()) {
        if let Err(code) = world.give_item(player_guid, item, count.max(1)) {
            world.inventory_fail(player_guid, code);
        }
    }
    world.sim.grant_chat_suppressed = false;
    // The experience and money this turn-in pays. Taken from `adjust` when the caller already had a
    // plugin adjust them (see [`RewardAdjust`]), so the amount CREDITED and the amount the client is
    // shown below can never disagree — they are the same two values.
    let (xp, money_delta) = match adjust {
        Some(RewardAdjust { xp, money }) => (xp, money),
        None => quest_reward_values(&template, player_level, max_level, &world.sim.config),
    };
    if money_delta != 0 {
        world.change_money(player_guid, money_delta);
    }
    // The reward mail: 74 vanilla quests post one, and its `mail_loot_template` attachment is the
    // whole point of it — every one of those 74 templates has a loot row. The questgiver is the
    // sender: a creature addresses the client by `creature_template` entry, a gameobject giver by
    // its own. The mail is held for the template's `rewmaildelaysecs` (6 h for 52 of the 74, up to
    // 6 days, and immediate for one) before it is delivered.
    // upstream: classic/src/game/Entities/Player.cpp `Player::RewardQuest`
    //           — `MailDraft(mail_template_id).SendMailTo(this, questGiver,
    //             MAIL_CHECK_MASK_HAS_BODY, pQuest->GetRewMailDelaySecs())`.
    if template.rew_mail_template_id != 0 {
        // The giverless turn-in (`Player::CompleteQuest`'s `RewardQuest(qInfo, 0, this, false)` for
        // a `QUEST_FLAGS_AUTO_REWARDED` quest, and this port's `ObjectGuid::from_raw(0)` reward)
        // still mails: `MailSender(Object*)`'s `TYPEID_PLAYER` arm makes the receiver their own
        // sender on an ordinary `MAIL_NORMAL` envelope. Skipping it here would silently drop the
        // reward instead. upstream: `MailSender::MailSender(Object* sender, MailStationery)`.
        let (sender_type, sender_entry) = match world.sim.map.get(giver) {
            Some(Entity::Creature(creature)) => (mail::message_type::CREATURE, creature.entry),
            Some(Entity::GameObject(go)) => (mail::message_type::GAMEOBJECT, go.entry),
            _ => (mail::message_type::NORMAL, player_guid.counter()),
        };
        mail_ops::send_template_mail(
            world,
            &mail::TemplateMailSpec {
                receiver: player_guid.counter(),
                sender_type,
                sender: sender_entry,
                mail_template_id: template.rew_mail_template_id,
                money: 0,
                deliver_delay: i64::from(template.rew_mail_delay_secs),
            },
        );
    }
    let (opcode, body) = quest_reward_message(
        quest,
        &template,
        player_level,
        max_level,
        world.sim.config.rate.drop.money,
        xp,
        // Only the FIXED rewards (`RewItemId`) go in this list — never the chosen choice
        // item. upstream: `Player::SendQuestReward` loops `GetRewItemsCount()` (which counts
        // `RewItemId[]` only; choice items are `m_rewchoiceitemscount`, a separate tally). The
        // chosen item is announced solely by its `SMSG_ITEM_PUSH_RESULT`; listing it here too
        // made the client print a second "receive" line for a choice-reward turn-in.
        &fixed
            .iter()
            .map(|&(item, count)| QuestRewardRow { item, count })
            .collect::<Vec<_>>(),
    );
    world.send_raw(player_guid, opcode, body);
    // The quest leaves the log and joins the history. A repeatable quest goes back to
    // `QUEST_STATUS_NONE` so it can be taken again, but its turn-in is still recorded
    // (`m_rewarded`): a successor gated on it by `prevquestid` opens from here on.
    // upstream: classic/src/game/Entities/Player.cpp [Player::RewardQuest] —
    // `if (!pQuest->IsRepeatable()) SetQuestStatus(quest_id, QUEST_STATUS_COMPLETE);
    //  else SetQuestStatus(quest_id, QUEST_STATUS_NONE); q_status.m_rewarded = true;`
    let repeatable = template.is_repeatable();
    if let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) {
        if let Some(index) = player.quest_slot(quest) {
            player.quest_log.remove(index);
        }
        if repeatable {
            player.rewarded_repeatable_quests.insert(quest);
        } else {
            player.completed_quests.insert(quest);
        }
        let fields = quests::full_log_fields(&player.quest_log);
        world.send_quest_log_update(player_guid, &fields);
    }
    // upstream Eluna: the reward funnel of on_quest_status_changed — the quest was turned in.
    // upstream: `Player::RewardQuest`.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::QuestStatusChanged {
            player: player_guid,
            quest,
            change: crate::plugins::QuestStatusChange::Rewarded,
        });
    // When the caller already ran the hooks (`adjust`), grant through the NON-firing half: going
    // back through `grant_xp` would offer the same award to the plugins a second time and multiply
    // it twice. Otherwise this is the ordinary path and `grant_xp` owns the gate.
    if adjust.is_some() {
        world.apply_xp(player_guid, xp, None);
    } else {
        world.grant_xp(player_guid, xp, None, crate::hooks::XpSource::Quest);
    }
    let counter = player_guid.counter();
    let pool = world.sim.pool.clone();
    // Ordered per character so this REWARDED-save lands after the preceding COMPLETE-save (the
    // boost's finish_quest does both back to back). See [`crate::persist`].
    crate::persist::submit(u64::from(counter), async move {
        let result = if repeatable {
            entities::reward_repeatable_quest(&pool, counter, quest).await
        } else {
            entities::reward_quest(&pool, counter, quest).await
        };
        if let Err(err) = result {
            tracing::error!(counter, quest, ?err, "could not persist quest reward");
        }
    });
    // Reputation rewards land before the reward spell, list-indexed for the client.
    // upstream: Player::RewardReputation (quest arm).
    for (index, (&faction, &value)) in template
        .rew_rep_faction
        .iter()
        .zip(&template.rew_rep_value)
        .enumerate()
    {
        if faction != 0 && value != 0 {
            let gain = quest_reputation_gain(
                value,
                template.level(),
                player_level,
                world.sim.config.rate.reputation.gain,
                world.sim.config.rate.reputation.low_level_quest,
                world
                    .sim
                    .aura
                    .reputation_gain_aura_pct(player_guid, faction, false),
                // upstream: classic/src/game/Entities/Player.cpp [Player::CalculateReputationGain]
                world.sim.reputation.reward_rate.get(faction).quest_rate,
            );
            // A quest can suppress spillover for an individual reward index. upstream:
            // `Player::RewardReputation`'s `noSpillover = RewFactionFlags & (1 << i)`.
            if template.rew_faction_flags & (1 << index) != 0 {
                world.set_one_faction_reputation(player_guid, faction, gain);
            } else {
                world.modify_reputation(
                    player_guid,
                    faction,
                    gain,
                    crate::hooks::ReputationSource::Quest,
                );
            }
        }
    }
    // The reward spell, cast by the giver when it teaches/creates/targets the player,
    // otherwise world-cast. upstream: Player::RewardQuest tail.
    let reward_spell = if template.rew_spell_cast != 0 {
        template.rew_spell_cast
    } else {
        template.rew_spell
    };
    if reward_spell != 0
        && let Some(spell) = world.sim.spell_store.get(reward_spell)
    {
        const LEARN_SPELL: i32 = 36;
        const CREATE_ITEM: i32 = 24;
        // upstream: SpellTargetDefines.h — TARGET_UNIT is 25 (6 is TARGET_UNIT_ENEMY).
        const TARGET_UNIT: u32 = 25;
        const TARGET_UNIT_FRIEND: u32 = 21;
        let giver_casts = matches!(world.sim.map.get(giver), Some(Entity::Creature(_)))
            && spell
                .effect
                .iter()
                .zip(&spell.implicit_target_a)
                .any(|(&effect, &target)| {
                    effect == LEARN_SPELL
                        || effect == CREATE_ITEM
                        || target == TARGET_UNIT
                        || target == TARGET_UNIT_FRIEND
                });
        let caster = if giver_casts { giver } else { player_guid };
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(
            world,
            caster,
            reward_spell,
            player_guid,
            0,
            None,
            None,
            true,
        );
    }
    if !synced_companion {
        // The gameobject questgiver (the Scarab Gong) hears the turn-in here; the creature
        // `on_quest_rewarded` already fired above (where its suppression gates the completescript).
        // upstream: the `pQuestRewardedGO` callback.
        world.dispatch_go_quest_rewarded(giver, player_guid, quest);
        // …and so does the battleground the turn-in happened inside: Alterac Valley books its own
        // quests against the turning-in team's counters, which pays team reputation and — for the
        // armour-scrap chain — upgrades the guards at the graveyards that team holds. A no-op on
        // any other map.
        //
        // The reference declares and defines `BattleGroundAV::HandleQuestComplete` but never calls
        // it from anywhere (filed as U15 in `docs/porting/UPSTREAM_BUGS.md`), so none of it runs
        // there; `Player::RewardQuest` is where it belongs and this is that point.
        // upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
        // `BattleGroundAV::HandleQuestComplete`
        world.with_battleground(|bg, world| bg.handle_quest_complete(world, player_guid, quest));
    }
    // The quest is out of the log and into the history, so its objects go dark — and the next
    // link's, if this turn-in unlocked one, light up. Last statement of the reward, as upstream.
    // upstream: the trailing `// resend quests status directly` + `UpdateForQuestWorldObjects()`
    // of `Player::RewardQuest` (classic/src/game/Entities/Player.cpp:12766).
    world.update_for_quest_world_objects(player_guid);
    if !synced_companion {
        // Mirror the turn-in to nearby grouped companion bots that hold this quest, BEFORE the
        // follow-up chain query so any immediately accepted next link sees them as having finished
        // this prerequisite.
        sync_companion_bots_reward(world, player_guid, giver, &template);
        // A chain quest hands off to its next link when the same giver offers it: the client holds
        // the reward window open expecting the follow-up's details, so they must be sent or it
        // sticks open (a broken window on any turn-in that starts a chain, e.g. The Deathstalkers
        // → its next part). Gated on the giver actually starting the next quest and the player
        // being able to take it now — otherwise the window simply closes.
        // upstream: `HandleQuestgiverChooseRewardOpcode` — `GetNextQuest → SendQuestGiverQuestDetails`.
        let next = template.next_quest_in_chain;
        let offers_next = next != 0
            && world
                .giver_relations(giver)
                .is_some_and(|(starts, _)| starts.contains(&next));
        let can_take_next = offers_next
            && matches!(world.sim.map.get(player_guid), Some(Entity::Player(p))
                    if world.sim.quest_store.get(next).is_some_and(|nq| world.quest_offer_available(p, nq)));
        if can_take_next {
            questgiver_query_quest(world, player_guid, giver, next);
        }
    }
    RewardOutcome::Rewarded
}

/// Auto-turns-in `template` for each nearby grouped companion bot that currently holds it in its
/// quest log, choosing the bot's best gear upgrade and whispering the master on completion or full
/// bags.
fn sync_companion_bots_reward(
    world: &mut MapState,
    master: ObjectGuid,
    giver: ObjectGuid,
    template: &quests::QuestTemplate,
) {
    for bot in nearby_companion_bots(world, master) {
        let holds_quest = matches!(world.sim.map.get(bot), Some(Entity::Player(other))
            if other.quest_status(template.entry) != quests::status::NONE);
        if !holds_quest {
            continue;
        }
        let bot_reward = world.bot_best_reward_choice(bot, template);
        match choose_reward_inner(world, bot, giver, template.entry, bot_reward, None, true) {
            RewardOutcome::Rewarded => {
                let msg = format!("Quest completed: {}", template.title);
                world.bot_whisper(bot.raw(), master.raw(), &msg);
            }
            RewardOutcome::BagsFull => {
                let msg = format!("Cannot turn in {} — my bags are full.", template.title);
                world.bot_whisper(bot.raw(), master.raw(), &msg);
            }
            RewardOutcome::Refused => {}
        }
    }
}

/// The turn-in confirmation the client renders as the quest-complete toast: the quest id, the
/// constant `0x03` word the reference always writes, then the XP/money pair and the fixed item
/// rewards.
///
/// Two details the field order hides:
///
/// * **At the level cap the XP is substituted by money** — the toast reads zero XP and the
///   `GetRewMoneyMaxLevel()` substitute (scaled by `Rate.Drop.Money`) is folded into the money
///   word, matching the `ModifyMoney` the caller ran. 3,493 of the 4,245 vanilla templates carry a
///   non-zero `rewmoneymaxlevel`.
/// * **The money word is a signed reinterpret, not a clamp** — a quest that *charges* money (69
///   vanilla templates) puts its two's-complement `int32` on the wire as `uint32`, exactly as the
///   oracle does. Only `SendQuestGiverRequestItems` clamps its own money word.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestReward`
fn quest_reward_message(
    quest: u32,
    template: &quests::QuestTemplate,
    player_level: u8,
    max_player_level: u8,
    rate_drop_money: f32,
    xp: u32,
    item_rewards: &[QuestRewardRow],
) -> (wire::ServerOpcode, Vec<u8>) {
    let money = template.rew_or_req_money_scaled(rate_drop_money);
    let below_cap = player_level < max_player_level;
    let money_reward = if below_cap {
        money
    } else {
        // upstream: `GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`, summed
        // in `int32` — wrapping mirrors the C++ two's-complement add.
        money.wrapping_add(
            i32::try_from(crate::loot::scale_money(
                template.max_level_money(),
                rate_drop_money,
            ))
            .unwrap_or(i32::MAX),
        )
    };
    quest_giver::quest_complete(
        quest,
        if below_cap { xp } else { 0 },
        money_reward.cast_unsigned(),
        item_rewards,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use shared::ObjectGuid;

    use super::{entities, quest_reward_message, quests, quests::QuestTemplate};
    use crate::entities::{Entity, QuestSlot};
    use crate::inventory;
    use crate::world::harness::TestMap;
    use crate::world::{BACKPACK_END, BACKPACK_START, BUILTIN_BAG, LootState};

    /// `QUEST_FLAGS_NO_MONEY_FROM_XP`, the bit that zeroes the max-level money substitute.
    const NO_MONEY_FROM_XP: u32 = 0x100;

    /// The item the quest asks for at turn-in.
    const REQ_ITEM: u32 = 4_001;
    /// The stackable item the quest hands back.
    const REWARD: u32 = 4_002;
    /// Filler that occupies a slot without matching either.
    const FILLER: u32 = 4_003;
    /// A plain 16-slot container (`ITEM_CLASS_CONTAINER` 1 / `ITEM_SUBCLASS_CONTAINER` 0) — the
    /// class/subclass pair `_CanStoreItem_InBag`'s `non_specialized` split and `ItemCanGoIntoBag`
    /// both key on, so a bag has to carry it to hold anything at all.
    const BAG: u32 = 4_004;
    /// The quest under test.
    const QUEST: u32 = 4_100;
    /// Every item here stacks to this.
    const STACK: u32 = 20;

    /// A [`TestMap`] whose stores know the items above and the collect-and-reward quest.
    fn quest_fixture() -> TestMap {
        let mut store = crate::loot::LootStore::default();
        for entry in [REQ_ITEM, REWARD, FILLER, BAG] {
            let info = crate::loot::ItemInfo {
                display_id: 0,
                stack_size: STACK,
                buy_price: 0,
                sell_price: 0,
                buy_count: 1,
                max_durability: 0,
                allowable_class: u32::MAX,
                allowable_race: u32::MAX,
                bonding: 0,
                food_type: 0,
                item_level: 1,
                quality: 1,
                required_reputation_faction: 0,
                required_reputation_rank: 0,
                required_honor_rank: 0,
                required_level: 0,
                spell_id_1: 0,
                spell_charges_base: 0,
                min_money_loot: 0,
                max_money_loot: 0,
            };
            let mut template = entities::ItemTemplate::test_zeroed();
            template.max_stack = STACK;
            if entry == BAG {
                template.item_class = 1; // ITEM_CLASS_CONTAINER
                template.item_subclass = 0; // ITEM_SUBCLASS_CONTAINER
            }
            store.push_item(entry, info, template);
        }
        let mut fixture = TestMap::new();
        fixture.map().sim.loot_state = LootState::new(Arc::new(store));
        let mut quest = QuestTemplate {
            entry: QUEST,
            ..QuestTemplate::default()
        };
        quest.req_item[0] = REQ_ITEM;
        quest.req_item_count[0] = 1;
        quest.rew_item[0] = REWARD;
        quest.rew_item_count[0] = 1;
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([quest]));
        fixture
    }

    /// One owned stack at `(bag, slot)`.
    fn stack(counter: u32, entry: u32, count: u32, bag: u8, slot: u8) -> entities::OwnedItem {
        let mut item = entities::OwnedItem::test_dummy(counter);
        item.entry = entry;
        item.count = count;
        item.bag = bag;
        item.slot = slot;
        item
    }

    /// How many of `entry` the player carries.
    fn held(fixture: &mut TestMap, player: ObjectGuid, entry: u32) -> u32 {
        match fixture.map().sim.map.get(player) {
            Some(Entity::Player(player)) => player.count_item(entry),
            _ => 0,
        }
    }

    /// A player whose every slot is occupied, with the only room for the reward being a partial
    /// stack inside an EQUIPPED BAG. Upstream's capacity check and its store are the same
    /// `_CanStoreItem` walk over one `ItemPosCountVec`, and that walk merges into every equipped bag
    /// (`_CanStoreItem_InBag`), so this turn-in completes: the required item is destroyed and the
    /// reward tops the bag stack up.
    ///
    /// The port had the two halves disagree — a stacking-aware pre-check that counted bag stacks,
    /// and a `give_item_at` that merged into the BACKPACK only. So the gate passed, the required
    /// items were destroyed, the grant then answered `EQUIP_ERR_INVENTORY_FULL`, and with no
    /// rollback and no mail the player was left with neither. 2,033 of the 21,812 live characters
    /// carry exactly this inventory shape.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanRewardQuest` (:12499-12535) →
    /// `Player::CanStoreNewItem`/`Player::_CanStoreItem` (:8877), applied by
    /// `Player::StoreNewItem` (:9977)
    #[tokio::test]
    async fn a_reward_that_only_fits_a_bag_stack_reaches_the_player_who_paid_for_it() {
        let mut fixture = quest_fixture();
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
            // A four-slot plain bag equipped in the first bag slot.
            let mut bag = stack(1, BAG, 1, BUILTIN_BAG, inventory::FIRST_BAG_SLOT);
            bag.container_slots = 4;
            player.items.push(bag);
            // Every backpack slot occupied — the turn-in items in the first, filler in the rest.
            // The quest asks for ONE of a stack of five, so paying it frees no slot: the inventory
            // is exactly as full after `DestroyItemCount` as the pre-check saw it.
            player
                .items
                .push(stack(2, REQ_ITEM, 5, BUILTIN_BAG, BACKPACK_START));
            for slot in (BACKPACK_START + 1)..BACKPACK_END {
                player
                    .items
                    .push(stack(100 + u32::from(slot), FILLER, 1, BUILTIN_BAG, slot));
            }
            // Every bag slot occupied too, one of them a PARTIAL stack of the reward item.
            player
                .items
                .push(stack(200, REWARD, STACK - 1, inventory::FIRST_BAG_SLOT, 0));
            for slot in 1..4 {
                player.items.push(stack(
                    210 + u32::from(slot),
                    FILLER,
                    1,
                    inventory::FIRST_BAG_SLOT,
                    slot,
                ));
            }
        });
        let giver = fixture.spawn_creature(|creature| creature.entry = 7_777);

        // Act — the player turns the quest in.
        super::questgiver_choose_reward(fixture.map(), player, giver, QUEST, 0, None);

        // Assert — the trade happened in full: item in, reward out, into the bag stack. The payment
        // is asserted FIRST so a regression reads as "the player paid and got nothing".
        assert_eq!(
            held(&mut fixture, player, REQ_ITEM),
            4,
            "exactly the required one was taken"
        );
        assert_eq!(
            held(&mut fixture, player, REWARD),
            STACK,
            "and the reward tops up the partial stack inside the equipped bag"
        );
        assert_eq!(
            match fixture.map().sim.map.get(player) {
                Some(Entity::Player(player)) => player.quest_status(QUEST),
                _ => quests::status::COMPLETE,
            },
            quests::status::NONE,
            "the quest left the log"
        );
    }

    /// The other half of the same invariant: when the reward genuinely cannot be placed, the refusal
    /// happens BEFORE `DestroyItemCount` and the player keeps the quest items. `_CanStoreItem`'s
    /// very first gate is `if (!pProto) return EQUIP_ERR_ITEM_NOT_FOUND`, so a reward entry with no
    /// `item_template` row refuses the turn-in outright rather than failing at the store.
    ///
    /// The port resolved the template only inside `make_new_item`, i.e. AFTER the required items
    /// were destroyed, so a content typo in `rewitemid` cost the player their quest items.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_CanStoreItem` (:8881-8886) under
    /// `Player::CanRewardQuest` (:12505)
    #[tokio::test]
    async fn a_reward_with_no_item_template_refuses_the_turn_in_before_taking_anything() {
        /// An entry the loot store has never heard of.
        const PHANTOM: u32 = 9_999;

        let mut fixture = quest_fixture();
        let mut quest = QuestTemplate {
            entry: QUEST,
            ..QuestTemplate::default()
        };
        quest.req_item[0] = REQ_ITEM;
        quest.req_item_count[0] = 1;
        quest.rew_item[0] = PHANTOM;
        quest.rew_item_count[0] = 1;
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([quest]));
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(2, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let giver = fixture.spawn_creature(|creature| creature.entry = 7_777);

        // Act
        super::questgiver_choose_reward(fixture.map(), player, giver, QUEST, 0, None);

        // Assert — nothing was taken and the quest is still turn-in-able.
        assert_eq!(
            held(&mut fixture, player, REQ_ITEM),
            1,
            "a reward that cannot be created must not cost the player their quest items"
        );
        assert_eq!(
            match fixture.map().sim.map.get(player) {
                Some(Entity::Player(player)) => player.quest_status(QUEST),
                _ => quests::status::NONE,
            },
            quests::status::COMPLETE,
            "the quest stays completable"
        );
    }

    /// The turn-in re-checks that every required item is in the BAGS: "prevent receive reward with
    /// quest items in bank". A COMPLETE quest whose items were banked (or sold off after
    /// completion) is refused with `EQUIP_ERR_ITEM_NOT_FOUND` naming the missing item, the reward
    /// panel is shown again, and nothing is taken or paid.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp
    /// `WorldSession::HandleQuestgiverChooseRewardOpcode` (:372-382) → Player.cpp
    /// `Player::CanRewardQuest` (:12391-12404, `GetItemCount(ReqItemId) < ReqItemCount`)
    #[tokio::test]
    async fn a_turn_in_with_the_quest_items_in_the_bank_is_refused() {
        let mut fixture = quest_fixture();
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
            // The one required item sits in the first core bank slot.
            player.items.push(stack(
                2,
                REQ_ITEM,
                1,
                BUILTIN_BAG,
                inventory::BANK_ITEM_START,
            ));
        });
        let giver = fixture.spawn_creature(|creature| creature.entry = 7_777);
        let _ = fixture.drain_packets(player);

        // Act
        super::questgiver_choose_reward(fixture.map(), player, giver, QUEST, 0, None);

        // Assert — nothing moved, the refusal and the reward panel went out.
        assert_eq!(
            held(&mut fixture, player, REQ_ITEM),
            1,
            "the banked item stays"
        );
        assert_eq!(held(&mut fixture, player, REWARD), 0, "no reward was paid");
        assert_eq!(
            fixture.sent_opcodes(player),
            vec![
                wire::opcodes::SMSG_INVENTORY_CHANGE_FAILURE,
                wire::opcodes::SMSG_QUESTGIVER_OFFER_REWARD
            ],
        );
        assert_eq!(
            match fixture.map().sim.map.get(player) {
                Some(Entity::Player(player)) => player.quest_status(QUEST),
                _ => quests::status::NONE,
            },
            quests::status::COMPLETE,
            "the quest stays in the log"
        );
    }

    /// Breadcrumbs: Westbrook Garrison Needs Help! (239) is a breadcrumb for Riverpaw Gnoll Bounty
    /// (11). It cannot be taken once 11 is done (no free XP), and holding it bars 11 until it is
    /// handed in.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestBreadcrumbQuest` +
    /// `Player::SatisfyQuestDependentBreadcrumbQuests`, both inside `Player::CanTakeQuest`
    #[tokio::test]
    async fn a_breadcrumb_follows_its_target_and_holding_it_bars_the_target() {
        const TARGET: u32 = 11;
        const BREADCRUMB: u32 = 239;

        // Arrange
        let mut fixture = TestMap::new();
        let target = QuestTemplate {
            entry: TARGET,
            max_level: 255,
            ..QuestTemplate::default()
        };
        let breadcrumb = QuestTemplate {
            entry: BREADCRUMB,
            max_level: 255,
            breadcrumb_for_quest: TARGET,
            ..QuestTemplate::default()
        };
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([
            target.clone(),
            breadcrumb.clone(),
        ]));
        let fresh = fixture.spawn_player(|_| {});
        let finished = fixture.spawn_player(|player| {
            player.completed_quests.insert(TARGET);
        });
        let holding = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: BREADCRUMB,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let offered = |fixture: &mut TestMap, who: ObjectGuid, quest: &QuestTemplate| {
            let map = fixture.map();
            let Some(Entity::Player(player)) = map.sim.map.get(who) else {
                panic!("the player is on the map");
            };
            let player = player.clone();
            map.quest_offer_available(&player, quest)
        };

        // Act + Assert
        assert!(offered(&mut fixture, fresh, &breadcrumb));
        assert!(offered(&mut fixture, fresh, &target));
        assert!(
            !offered(&mut fixture, finished, &breadcrumb),
            "a breadcrumb to a finished quest is not offered"
        );
        assert!(
            !offered(&mut fixture, holding, &target),
            "holding the breadcrumb bars its target until it is handed in"
        );
    }

    /// Turning in a REPEATABLE quest is remembered: upstream's `RewardQuest` sets the status back
    /// to `QUEST_STATUS_NONE` (so it can be taken again) but still sets `m_rewarded = true`, and
    /// `SatisfyQuestPreviousQuest` reads that bit directly. So a successor gated on a repeatable
    /// prerequisite (Aurius' Reckoning 5125 after The Medallion of Faith 5122, Talismans of Merit
    /// 7921 after Vanquish the Invaders! 7788) opens after the first turn-in — while the
    /// repeatable itself stays on offer.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::RewardQuest` (:12677-12683),
    /// `Player::SatisfyQuestPreviousQuest` (:12922)
    #[tokio::test]
    async fn a_repeatable_turn_in_opens_its_successor_and_stays_retakable() {
        /// The quest that names the repeatable as its `prevquestid`.
        const SUCCESSOR: u32 = 4_101;

        let mut fixture = quest_fixture();
        let mut repeatable = QuestTemplate {
            entry: QUEST,
            special_flags: 0x1, // QUEST_SPECIAL_FLAG_REPEATABLE
            max_level: 255,
            ..QuestTemplate::default()
        };
        repeatable.req_item[0] = REQ_ITEM;
        repeatable.req_item_count[0] = 1;
        let successor = QuestTemplate {
            entry: SUCCESSOR,
            prev_quest: i32::try_from(QUEST).expect("a small quest id"),
            max_level: 255,
            ..QuestTemplate::default()
        };
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([
            repeatable.clone(),
            successor.clone(),
        ]));
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(2, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let giver = fixture.spawn_creature(|creature| creature.entry = 7_777);
        let offered = |fixture: &mut TestMap, quest: &QuestTemplate| {
            let map = fixture.map();
            let Some(Entity::Player(player)) = map.sim.map.get(player) else {
                panic!("the player is on the map");
            };
            let player = player.clone();
            map.quest_offer_available(&player, quest)
        };
        assert!(
            !offered(&mut fixture, &successor),
            "the successor is gated before the turn-in"
        );

        // Act — the player turns the repeatable in.
        super::questgiver_choose_reward(fixture.map(), player, giver, QUEST, 0, None);

        // Assert
        assert!(
            offered(&mut fixture, &successor),
            "the rewarded repeatable satisfies the successor's prevquestid"
        );
        assert!(
            offered(&mut fixture, &repeatable),
            "and the repeatable itself can be taken again"
        );
    }

    /// The `index`-th little-endian word of a serialized body — the toast is all `u32`s, so
    /// every assertion below reads one out by position rather than off a typed struct.
    fn word(body: &[u8], index: usize) -> u32 {
        let at = index * 4;
        u32::from_le_bytes(
            body.get(at..at + 4)
                .and_then(|s| s.try_into().ok())
                .expect("the toast body is long enough for this word"),
        )
    }

    #[test]
    fn the_toast_carries_the_reference_constant_word() {
        // Arrange: any quest at all — all 4,245 vanilla templates take this word.
        let quest = QuestTemplate::default();

        // Act
        let (_, body) = quest_reward_message(42, &quest, 10, 60, 1.0, 500, &[]);

        // Assert: `data << uint32(0x03)`, not zero.
        assert_eq!(word(&body, 1), 0x03, "SendQuestReward writes 0x03");
    }

    #[test]
    fn a_quest_that_charges_money_keeps_its_sign_on_the_wire() {
        // Arrange: one of the 69 vanilla templates with a negative `reworreqmoney` — the player
        // PAYS at turn-in. Upstream reinterprets the int32 as uint32 and does not clamp.
        let quest = QuestTemplate {
            rew_or_req_money: -1000,
            ..QuestTemplate::default()
        };

        // Act
        let (_, body) = quest_reward_message(42, &quest, 10, 60, 1.0, 0, &[]);

        // Assert: two's complement of -1000, not the clamped 0.
        assert_eq!(
            word(&body, 3),
            (-1000_i32).cast_unsigned(),
            "uint32(GetRewOrReqMoney()) is a reinterpret, not a clamp"
        );
    }

    #[test]
    fn a_money_reward_is_scaled_by_the_drop_money_rate() {
        // Arrange: a positive reward — the only arm `Quest::GetRewOrReqMoney` scales.
        let quest = QuestTemplate {
            rew_or_req_money: 1000,
            ..QuestTemplate::default()
        };

        // Act
        let (_, body) = quest_reward_message(42, &quest, 10, 60, 2.5, 0, &[]);

        // Assert
        assert_eq!(word(&body, 3), 2500, "1000 * Rate.Drop.Money");
    }

    #[test]
    fn a_money_charge_ignores_the_drop_money_rate() {
        // Arrange: `GetRewOrReqMoney` returns `RewOrReqMoney` untouched when it is <= 0, so a
        // rate change never alters what a quest CHARGES.
        let quest = QuestTemplate {
            rew_or_req_money: -1000,
            ..QuestTemplate::default()
        };

        // Act
        let (_, body) = quest_reward_message(42, &quest, 10, 60, 2.5, 0, &[]);

        // Assert
        assert_eq!(
            word(&body, 3),
            (-1000_i32).cast_unsigned(),
            "the charge arm is unscaled"
        );
    }

    #[test]
    fn the_level_cap_substitutes_the_xp_reward_with_money() {
        // Arrange: 3,493 of the 4,245 templates carry a non-zero `rewmoneymaxlevel`.
        let quest = QuestTemplate {
            rew_or_req_money: 400,
            rew_money_max_level: 250,
            ..QuestTemplate::default()
        };

        // Act: the player is AT the cap.
        let (_, body) = quest_reward_message(42, &quest, 60, 60, 1.0, 1200, &[]);

        // Assert: XP reads zero and the substitute joins the money word.
        assert_eq!(word(&body, 2), 0, "no XP at the cap");
        assert_eq!(word(&body, 3), 650, "400 + 250");
    }

    #[test]
    fn below_the_cap_the_xp_reward_stands_and_no_money_is_substituted() {
        // Arrange: the same quest, one level short of the cap.
        let quest = QuestTemplate {
            rew_or_req_money: 400,
            rew_money_max_level: 250,
            ..QuestTemplate::default()
        };

        // Act
        let (_, body) = quest_reward_message(42, &quest, 59, 60, 1.0, 1200, &[]);

        // Assert
        assert_eq!(word(&body, 2), 1200, "XP below the cap");
        assert_eq!(word(&body, 3), 400, "no substitute below the cap");
    }

    /// The body byte-for-byte against `Player::SendQuestReward`'s writes: `uint32 questid`,
    /// `uint32(0x03)`, `uint32 XP`, `uint32 money`, `uint32 count`, then `(id, count)` per reward.
    #[test]
    fn the_toast_body_matches_the_reference_byte_for_byte() {
        // Arrange: a below-cap turn-in with two fixed item rewards.
        let quest = QuestTemplate {
            rew_or_req_money: 1200,
            ..QuestTemplate::default()
        };
        let rewards = [
            super::QuestRewardRow {
                item: 0x1234,
                count: 1,
            },
            super::QuestRewardRow {
                item: 0x5678,
                count: 4,
            },
        ];

        // Act
        let (opcode, body) = quest_reward_message(0x0BAD, &quest, 30, 60, 1.0, 1500, &rewards);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x0BAD_u32.to_le_bytes()); // questid
        expected.extend_from_slice(&0x03_u32.to_le_bytes()); // the constant word
        expected.extend_from_slice(&1500_u32.to_le_bytes()); // XP
        expected.extend_from_slice(&1200_u32.to_le_bytes()); // GetRewOrReqMoney()
        expected.extend_from_slice(&2_u32.to_le_bytes()); // GetRewItemsCount()
        expected.extend_from_slice(&0x1234_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes());
        expected.extend_from_slice(&0x5678_u32.to_le_bytes());
        expected.extend_from_slice(&4_u32.to_le_bytes());
        assert_eq!(opcode, wire::opcodes::SMSG_QUESTGIVER_QUEST_COMPLETE);
        assert_eq!(body, expected);
    }

    #[test]
    fn the_substituted_money_is_scaled_and_gated_by_the_no_money_from_xp_flag() {
        // Arrange: 139 vanilla templates carry QUEST_FLAGS_NO_MONEY_FROM_XP *and* a non-zero
        // `rewmoneymaxlevel`; `GetRewMoneyMaxLevel` yields 0 for them.
        let scaled = QuestTemplate {
            rew_money_max_level: 250,
            ..QuestTemplate::default()
        };
        let gated = QuestTemplate {
            rew_money_max_level: 250,
            flags: NO_MONEY_FROM_XP,
            ..QuestTemplate::default()
        };

        // Act
        let (_, scaled) = quest_reward_message(42, &scaled, 60, 60, 2.0, 0, &[]);
        let (_, gated) = quest_reward_message(42, &gated, 60, 60, 2.0, 0, &[]);

        // Assert
        assert_eq!(word(&scaled, 3), 500, "250 * Rate.Drop.Money");
        assert_eq!(word(&gated, 3), 0, "NO_MONEY_FROM_XP yields 0");
    }

    /// Turns in a quest whose template carries `rewmailtemplateid`, returning the world commands the
    /// map emitted. `mail_template` of `0` is the no-reward-mail control.
    fn turn_in_with_reward_mail(mail_template: u32) -> Vec<crate::world::WorldCommand> {
        let mut fixture = quest_fixture();
        let mut quest = QuestTemplate {
            entry: QUEST,
            rew_mail_template_id: mail_template,
            rew_mail_delay_secs: 86_400,
            ..QuestTemplate::default()
        };
        quest.req_item[0] = REQ_ITEM;
        quest.req_item_count[0] = 1;
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([quest]));
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(2, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let giver = fixture.spawn_creature(|creature| creature.entry = 7_777);
        // Drop the world commands the spawns themselves produced, so only the turn-in is observed.
        fixture.drain_world_commands();

        super::questgiver_choose_reward(fixture.map(), player, giver, QUEST, 0, None);
        fixture.drain_world_commands()
    }

    /// A quest whose `rewmailtemplateid` is set posts its reward mail at turn-in. 74 vanilla quests
    /// carry one — the Onyxia/Nefarian head turn-ins, the class epic chains — and the column was
    /// read **nowhere** in the port, so all 74 rewards silently never arrived.
    ///
    /// The mail's contents are pinned by `mail::tests` (which can inspect the row directly); what
    /// this pins is the *wiring*: that `RewardQuest` reaches the mail path at all.
    ///
    /// Mutation: deleting the `rew_mail_template_id` block from `questgiver_choose_reward`, or
    /// reverting `rew_mail_template_id` to a hard-coded 0 in the quest loader, fails this test.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::RewardQuest`
    /// (`MailDraft(mail_template_id).SendMailTo(this, questGiver, ...)`)
    #[tokio::test]
    async fn a_quest_with_a_reward_mail_template_posts_it_at_turn_in() {
        // Act
        let commands = turn_in_with_reward_mail(103);

        // Assert: the receiver's mail icon was lit — the mail exists.
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, crate::world::WorldCommand::MailDelivered { .. })),
            "a quest with rewmailtemplateid must post its reward mail"
        );
    }

    /// The control: an ordinary quest (no `rewmailtemplateid`) posts nothing, so the assertion above
    /// cannot pass on a path that mails after every turn-in.
    #[tokio::test]
    async fn an_ordinary_quest_turn_in_posts_no_mail() {
        let commands = turn_in_with_reward_mail(0);
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, crate::world::WorldCommand::MailDelivered { .. })),
            "a quest without rewmailtemplateid must not mail the player"
        );
    }

    /// The quest opcodes answer only a giver the player may deal with: an interactable creature
    /// flagged QUESTGIVER, an interactable QUESTGIVER game object, or — for a groupmate's share or
    /// an item — a living player.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::CanInteractWithQuestGiver`.
    #[tokio::test]
    async fn the_quest_opcodes_need_an_interactable_quest_giver() {
        const TEMPLATE: u32 = 1;
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, TEMPLATE);
            dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
            dbc.push_map(0, 0, false);
        });
        let player = fixture.spawn_player(|p| p.race = 1);
        let giver = fixture.spawn_creature(|c| {
            c.faction = TEMPLATE;
            c.npc_flags = 0x0002;
            c.position.x = 1.0;
        });
        let plain = fixture.spawn_creature(|c| {
            c.faction = TEMPLATE;
            c.position.x = 1.0;
        });
        let far = fixture.spawn_creature(|c| {
            c.faction = TEMPLATE;
            c.npc_flags = 0x0002;
            c.position.x = 200.0;
        });
        let board = fixture.spawn_gameobject(|go| {
            go.go_type = entities::go_type::QUESTGIVER;
            go.position.x = 1.0;
        });
        let chest = fixture.spawn_gameobject(|go| go.position.x = 1.0);
        let mate = fixture.spawn_player(|p| p.race = 1);
        let map = fixture.map();

        assert!(super::can_interact_with_quest_giver(map, player, giver));
        assert!(
            !super::can_interact_with_quest_giver(map, player, plain),
            "no QUESTGIVER flag"
        );
        assert!(
            !super::can_interact_with_quest_giver(map, player, far),
            "out of reach"
        );
        assert!(super::can_interact_with_quest_giver(map, player, board));
        assert!(
            !super::can_interact_with_quest_giver(map, player, chest),
            "not a quest giver"
        );
        assert!(super::can_interact_with_quest_giver(map, player, mate));
        if let Some(Entity::Player(p)) = map.sim.map.get_mut(player) {
            p.health = 0;
        }
        assert!(
            !super::can_interact_with_quest_giver(map, player, mate),
            "the dead deal with no one"
        );
    }

    /// `CMSG_QUESTGIVER_COMPLETE_QUEST` answers with upstream's own completability: an
    /// auto-complete quest the player does not hold is rewardable (so, asking for nothing, it goes
    /// straight to the reward offer), and an ordinary quest they do not hold still gets its
    /// request-items panel, just not completable.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `HandleQuestgiverCompleteQuest` —
    /// `CanCompleteRepeatableQuest` for a repeatable quest not yet COMPLETE, else `CanRewardQuest`.
    #[tokio::test]
    async fn completing_a_quest_asks_can_reward_quest() {
        const AUTO: u32 = 4_200;
        const ORDINARY: u32 = 4_201;
        let mut fixture = TestMap::new();
        let templates = [(AUTO, 0), (ORDINARY, 2)].map(|(entry, method)| QuestTemplate {
            entry,
            method,
            request_items_text: "Well?".to_owned(),
            ..QuestTemplate::default()
        });
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates(templates));
        let player = fixture.spawn_player(|_| {});
        let giver = fixture.spawn_creature(|_| {});
        let _ = fixture.drain_packets(player);

        super::questgiver_complete_quest(fixture.map(), player, giver, AUTO);
        assert_eq!(
            fixture.sent_opcodes(player),
            vec![wire::opcodes::SMSG_QUESTGIVER_OFFER_REWARD],
            "a rewardable auto-complete quest with nothing to hand in goes to the reward"
        );

        super::questgiver_complete_quest(fixture.map(), player, giver, ORDINARY);
        assert_eq!(
            fixture.sent_opcodes(player),
            vec![wire::opcodes::SMSG_QUESTGIVER_REQUEST_ITEMS],
            "an ordinary quest not held still shows its (not completable) panel"
        );
    }

    /// The request-items panel carries the quest's own emote pair: the INCOMPLETE pair while the
    /// quest cannot be handed in, the COMPLETE pair once it can.
    ///
    /// Derivation: `PlayerMenu::SendQuestGiverRequestItems` (GossipDef.cpp:543-552) writes, right
    /// after the title and request text C-strings, `int32(Completable ? GetCompleteEmoteDelay() :
    /// GetIncompleteEmoteDelay())` then `uint32(Completable ? GetCompleteEmote() :
    /// GetIncompleteEmote())`. A quest with `IncompleteEmote = (4, delay 0)` and
    /// `CompleteEmote = (5, delay 250)`, asked for an item the player lacks:
    /// `00 00 00 00 | 04 00 00 00`; holding the item: `FA 00 00 00 | 05 00 00 00`.
    ///
    /// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverRequestItems`
    #[tokio::test]
    async fn the_request_items_panel_plays_the_quests_own_emote() {
        let mut fixture = quest_fixture();
        let mut quest = fixture
            .map()
            .sim
            .quest_store
            .get(QUEST)
            .cloned()
            .expect("the fixture quest");
        quest.title = "T".to_owned();
        quest.request_items_text = "R".to_owned();
        quest.incomplete_emote = (4, 0);
        quest.complete_emote = (5, 250);
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([quest]));
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let giver = fixture.spawn_creature(|_| {});
        // guid 8 + quest 4 + "T\0" + "R\0" = 16: the delay word, then the emote word.
        let emote_words = |fixture: &mut TestMap| {
            fixture
                .drain_packets(player)
                .into_iter()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == wire::opcodes::SMSG_QUESTGIVER_REQUEST_ITEMS =>
                    {
                        body.get(16..24).map(<[u8]>::to_vec)
                    }
                    _ => None,
                })
        };
        let _ = fixture.drain_packets(player);

        super::questgiver_complete_quest(fixture.map(), player, giver, QUEST);
        assert_eq!(
            emote_words(&mut fixture),
            Some(vec![0, 0, 0, 0, 4, 0, 0, 0]),
            "not completable: IncompleteEmoteDelay, IncompleteEmote"
        );

        if let Some(Entity::Player(holder)) = fixture.map().sim.map.get_mut(player) {
            holder
                .items
                .push(stack(9, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
            if let Some(slot) = holder.quest_log.first_mut() {
                slot.status = quests::status::COMPLETE;
            }
        }
        super::questgiver_complete_quest(fixture.map(), player, giver, QUEST);
        assert_eq!(
            emote_words(&mut fixture),
            Some(vec![0xFA, 0, 0, 0, 5, 0, 0, 0]),
            "completable: CompleteEmoteDelay, CompleteEmote"
        );
    }

    /// Accepting a quest from an NPC or gameobject as a human master auto-accepts it for nearby
    /// living companion bots in the same group (within 60 yd), leaving out-of-range bots and
    /// human groupmates untouched, and never cascading when a bot accepts a quest.
    #[tokio::test]
    async fn master_accepting_quest_auto_accepts_for_nearby_companion_bot() {
        let mut fixture = quest_fixture();
        let mut quest = fixture
            .map()
            .sim
            .quest_store
            .get(QUEST)
            .cloned()
            .expect("the fixture quest");
        quest.title = "Reclaimers' Business".to_owned();
        quest.max_level = 255;
        fixture.map().sim.quest_store = Arc::new(quests::QuestStore::from_templates([quest]));

        let master = fixture.spawn_player(|_| {});
        let near_bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.position.x = 12.0;
        });
        let far_bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.position.x = 95.0;
        });
        let human_mate = fixture.spawn_player(|p| {
            p.position.x = 10.0;
        });
        let giver = fixture.spawn_creature(|_| {});
        fixture
            .map()
            .sim
            .group_rosters
            .insert(master, vec![near_bot, far_bot, human_mate]);
        let _ = fixture.drain_packets(master);

        super::questgiver_accept_quest(fixture.map(), master, giver, QUEST);

        assert!(
            matches!(fixture.map().sim.map.get(near_bot), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_some()),
            "nearby grouped companion bot must auto-accept the master's quest"
        );
        assert!(
            matches!(fixture.map().sim.map.get(far_bot), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_none()),
            "companion bot beyond sync range must not auto-accept"
        );
        assert!(
            matches!(fixture.map().sim.map.get(human_mate), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_none()),
            "another human groupmate must not be force-accepted"
        );
        assert!(
            fixture
                .sent_opcodes(master)
                .contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "companion bot must whisper acceptance to its master"
        );

        // Control: a bot accepting a quest must not auto-accept for another bot in its group.
        let bot_leader = fixture.spawn_player(|p| p.is_bot = true);
        let bot_follower = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.position.x = 5.0;
        });
        fixture
            .map()
            .sim
            .group_rosters
            .insert(bot_leader, vec![bot_follower]);
        super::questgiver_accept_quest(fixture.map(), bot_leader, giver, QUEST);
        assert!(
            matches!(fixture.map().sim.map.get(bot_leader), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_some()),
            "bot leader itself accepts normally"
        );
        assert!(
            matches!(fixture.map().sim.map.get(bot_follower), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_none()),
            "bot accept must not recursively sync to other bots"
        );
    }

    /// Turning in a completed quest as a human master auto-turns-in the same quest for nearby
    /// grouped companion bots (granting their rewards and recording completion), immediately
    /// unlocking the follow-up quest in the chain for them when the master accepts it.
    #[tokio::test]
    async fn master_turning_in_quest_auto_turns_in_completed_companion_quest() {
        const FOLLOW_UP: u32 = QUEST + 1;
        let mut fixture = quest_fixture();
        let mut first = fixture
            .map()
            .sim
            .quest_store
            .get(QUEST)
            .cloned()
            .expect("the fixture quest");
        first.title = "Reclaimers' Business".to_owned();
        first.rew_or_req_money = 500;
        first.next_quest_in_chain = FOLLOW_UP;
        let follow_up = QuestTemplate {
            entry: FOLLOW_UP,
            title: "The Karnitol Shipwreck".to_owned(),
            prev_quest: i32::try_from(QUEST).expect("quest id fits i32"),
            max_level: 255,
            ..QuestTemplate::default()
        };
        fixture.map().sim.quest_store =
            Arc::new(quests::QuestStore::from_templates([first, follow_up]));

        let master = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [1, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(1, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let companion = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.position.x = 8.0;
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [1, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(2, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let giver = fixture.spawn_creature(|_| {});
        fixture
            .map()
            .sim
            .group_rosters
            .insert(master, vec![companion]);
        let _ = fixture.drain_packets(master);

        super::questgiver_choose_reward(fixture.map(), master, giver, QUEST, 0, None);

        assert!(
            matches!(fixture.map().sim.map.get(companion), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_none()
                    && p.completed_quests.contains(&QUEST)
                    && p.money >= 500),
            "companion must complete the quest and receive its reward money"
        );
        assert_eq!(held(&mut fixture, companion, REQ_ITEM), 0);
        assert_eq!(held(&mut fixture, companion, REWARD), 1);
        assert!(
            fixture
                .sent_opcodes(master)
                .contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "companion must whisper turn-in confirmation to its master"
        );

        // Immediately accepting the follow-up quest must also auto-accept for the companion now that
        // the prerequisite is in `completed_quests`.
        super::questgiver_accept_quest(fixture.map(), master, giver, FOLLOW_UP);
        assert!(
            matches!(fixture.map().sim.map.get(companion), Some(Entity::Player(p))
                if p.quest_slot(FOLLOW_UP).is_some()),
            "companion must immediately qualify for and auto-accept the chain follow-up"
        );
    }

    /// A grouped companion bot still marked INCOMPLETE on a non-repeatable quest turns in alongside
    /// its master (consuming whatever partial quest items it carries), while a repeatable quest at
    /// INCOMPLETE is never auto-completed for free.
    #[tokio::test]
    async fn master_turning_in_quest_completes_incomplete_non_repeatable_but_not_repeatable() {
        const REPEATABLE: u32 = QUEST + 2;
        let mut fixture = quest_fixture();
        let mut normal = fixture
            .map()
            .sim
            .quest_store
            .get(QUEST)
            .cloned()
            .expect("the fixture quest");
        normal.title = "Some Assembly Required".to_owned();
        normal.req_item_count[0] = 5;

        let mut repeatable = normal.clone();
        repeatable.entry = REPEATABLE;
        repeatable.title = "Donation of Wool".to_owned();
        repeatable.special_flags = 0x1; // QUEST_SPECIAL_FLAG_REPEATABLE

        fixture.map().sim.quest_store =
            Arc::new(quests::QuestStore::from_templates([normal, repeatable]));

        let master = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [5, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player.quest_log.push(QuestSlot {
                quest: REPEATABLE,
                status: quests::status::COMPLETE,
                counts: [5, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(1, REQ_ITEM, 10, BUILTIN_BAG, BACKPACK_START));
        });
        let companion = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.position.x = 6.0;
            // Behind on the non-repeatable drop quest (2/5) and holding 0 items for the repeatable.
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::INCOMPLETE,
                counts: [2, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player.quest_log.push(QuestSlot {
                quest: REPEATABLE,
                status: quests::status::INCOMPLETE,
                counts: [0, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(2, REQ_ITEM, 2, BUILTIN_BAG, BACKPACK_START));
        });
        let giver = fixture.spawn_creature(|_| {});
        fixture
            .map()
            .sim
            .group_rosters
            .insert(master, vec![companion]);

        super::questgiver_choose_reward(fixture.map(), master, giver, QUEST, 0, None);
        assert!(
            matches!(fixture.map().sim.map.get(companion), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_none() && p.completed_quests.contains(&QUEST)),
            "incomplete non-repeatable companion quest must sync-complete with master"
        );
        assert_eq!(
            held(&mut fixture, companion, REQ_ITEM),
            0,
            "partial quest items held by companion must be consumed cleanly"
        );
        assert_eq!(held(&mut fixture, companion, REWARD), 1);

        super::questgiver_choose_reward(fixture.map(), master, giver, REPEATABLE, 0, None);
        assert!(
            matches!(fixture.map().sim.map.get(companion), Some(Entity::Player(p))
                if p.quest_slot(REPEATABLE).is_some()
                    && !p.rewarded_repeatable_quests.contains(&REPEATABLE)),
            "incomplete repeatable quest must NOT be auto-completed for free"
        );
        assert_eq!(
            held(&mut fixture, companion, REWARD),
            1,
            "companion must not receive a second reward from the unfulfilled repeatable quest"
        );
    }

    /// A companion bot whose bags cannot fit the quest's reward items keeps the quest in its log
    /// and keeps its required items intact, while whispering its master about the full bags.
    #[tokio::test]
    async fn master_turning_in_quest_refuses_companion_with_full_bags_and_keeps_items() {
        let mut fixture = quest_fixture();
        let master = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [1, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            player
                .items
                .push(stack(1, REQ_ITEM, 1, BUILTIN_BAG, BACKPACK_START));
        });
        let companion = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.position.x = 5.0;
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::COMPLETE,
                counts: [1, 0, 0, 0],
                explored: false,
                fail_at: 0,
            });
            // Occupy every backpack slot (stack of 2 REQ_ITEM so taking 1 frees no slot, filler in
            // the remaining 15 slots).
            player
                .items
                .push(stack(10, REQ_ITEM, 2, BUILTIN_BAG, BACKPACK_START));
            for offset in 1..16u8 {
                player.items.push(stack(
                    10 + u32::from(offset),
                    FILLER,
                    STACK,
                    BUILTIN_BAG,
                    BACKPACK_START + offset,
                ));
            }
        });
        let giver = fixture.spawn_creature(|_| {});
        fixture
            .map()
            .sim
            .group_rosters
            .insert(master, vec![companion]);
        let _ = fixture.drain_packets(master);

        super::questgiver_choose_reward(fixture.map(), master, giver, QUEST, 0, None);

        assert!(
            matches!(fixture.map().sim.map.get(master), Some(Entity::Player(p))
                if p.completed_quests.contains(&QUEST)),
            "master's own turn-in must still succeed"
        );
        assert!(
            matches!(fixture.map().sim.map.get(companion), Some(Entity::Player(p))
                if p.quest_slot(QUEST).is_some() && !p.completed_quests.contains(&QUEST)),
            "companion with full bags must keep the quest in its log"
        );
        assert_eq!(
            held(&mut fixture, companion, REQ_ITEM),
            2,
            "companion's required items must not be destroyed when bags are full"
        );
        assert_eq!(held(&mut fixture, companion, REWARD), 0);
        assert!(
            fixture
                .sent_opcodes(master)
                .contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "companion must whisper its master that its bags are full"
        );
    }

    /// The reported bug: a shared quest went into a bot's log silently. A bot gets no dialog and
    /// no divider, so the accept path's own "accepted" report never fired, and the sharer saw only
    /// "Sharing quest with …" and read it as the bot ignoring the quest. The sharer now hears the
    /// bot take it.
    #[tokio::test]
    async fn sharing_a_quest_with_a_bot_reports_that_the_bot_took_it() {
        const SHARED: u32 = 1050;
        let quest = QuestTemplate {
            entry: SHARED,
            flags: 0x8, // QUEST_FLAGS_SHARABLE
            max_level: 255,
            ..Default::default()
        };
        let mut fixture =
            TestMap::new().with_quest_store(quests::QuestStore::from_templates([quest]));
        let sharer = fixture.spawn_player(|player| {
            player.quest_log.push(QuestSlot {
                quest: SHARED,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let bot = fixture.spawn_player(|player| player.is_bot = true);
        fixture.map().sim.group_rosters.insert(sharer, vec![bot]);
        let _ = fixture.drain_packets(sharer);

        fixture.map().push_quest_to_party(sharer, SHARED);

        let has_it = matches!(
            fixture.map().sim.map.get(bot),
            Some(Entity::Player(player)) if player.quest_slot(SHARED).is_some()
        );
        let results: Vec<u8> = fixture
            .drain_packets(sharer)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::MSG_QUEST_PUSH_RESULT =>
                {
                    body.last().copied()
                }
                _ => None,
            })
            .collect();
        // QUEST_PARTY_MSG_SHARING_QUEST, then QUEST_PARTY_MSG_ACCEPT_QUEST.
        assert_eq!(results, vec![0, 2]);
        assert!(has_it, "the bot takes the shared quest");
    }
}
