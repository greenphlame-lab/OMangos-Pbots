//! Per-map open-gossip-menu state, extracted from [`MapState`](super::MapState).
//!
//! The gossip menu each player currently has open, across the three menu sources — the general
//! (DB/native) menu, a script-built menu, and a WASM-plugin menu — grouped into one owned sub-struct
//! so an option-click can be routed to the right handler. Pure data grouping; the gossip handlers
//! stay on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use shared::ObjectGuid;

use super::{
    GossipState, Instant, MapCommand, MapState, ScriptKind, can_reset_talents_of, npcflag,
    questgiver_ops, taxi_state, trainer_ops,
};
use crate::entities::Entity;
use crate::npc;

/// `CLASS_HUNTER`. upstream: classic/src/game/Globals/SharedDefines.h `Classes`.
const CLASS_HUNTER: u8 = 3;

/// The script-only gossip option ids `GOSSIP_OPTION_SD2_1..5`, shown with no checks.
/// upstream: classic/src/game/Entities/GossipDef.h `GOSSIP_OPTION_SD2_1` (100) .. `_5` (104).
const SD2_OPTION_FIRST: u32 = 100;
/// See [`SD2_OPTION_FIRST`].
const SD2_OPTION_LAST: u32 = 104;

/// Spirit Healer Res, the spirit healer's self-cast whose dummy effect asks the ghost to confirm.
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 17251`)
const SPIRIT_HEALER_RES: u32 = 17_251;

/// Builds the `SMSG_GOSSIP_MESSAGE` bytes from the already-filtered option and quest rows.
/// upstream: `PlayerMenu::SendGossipMenu`.
fn gossip_message_bytes(
    guid: ObjectGuid,
    title_text_id: u32,
    items: Vec<wire::server::gossip::GossipOption>,
    quests: Vec<wire::server::quest_giver::QuestMenuRow>,
) -> (wire::ServerOpcode, Vec<u8>) {
    let options = items;
    let quest_options: Vec<wire::server::gossip::QuestOption> = quests
        .into_iter()
        .map(|item| wire::server::gossip::QuestOption {
            quest_id: item.quest_id,
            icon: item.icon,
            level: item.level.cast_signed(),
            title: item.title,
        })
        .collect();
    wire::server::gossip::gossip_message(guid.raw(), title_text_id, &options, &quest_options)
}

/// A map's open-gossip-menu state (which menu each player has open, by source).
#[derive(Default)]
pub(crate) struct GossipMenus {
    /// The gossip menu each player currently has open, for option-click dispatch.
    pub(crate) menus: HashMap<ObjectGuid, GossipState>,
    /// Players viewing a SCRIPT-built gossip menu; their next gossip select routes to the script's
    /// `on_gossip_select` with the picked row's `(sender, action)`.
    pub(crate) script: HashMap<ObjectGuid, ScriptGossipMenu>,
    /// Players whose script menu, once built, also carries the giver's quest list — the
    /// `ScriptCtx::prepare_quest_menu` a `GossipHello_*` made before its rows. Consumed by the send.
    /// upstream: the `mQuestMenu` half of `PlayerMenu`, filled by `Player::PrepareQuestMenu` and
    /// shipped by the same `SendGossipMenu` that ships the rows.
    pub(crate) pending_quests: std::collections::HashSet<ObjectGuid>,
    /// Players whose script menu, once built, also carries the giver's **database** gossip options
    /// ahead of the script's own rows — the `Player::PrepareGossipMenu` a `GossipHello_*` made
    /// before appending with `ADD_GOSSIP_ITEM`. Holds the prepared wire rows and the option state
    /// the click dispatch needs for them; consumed by the send.
    ///
    /// Without this a composing script silently drops the DB half of its own menu. Upstream has
    /// three such handlers — `npc_simone_the_inconspicuous`, `npc_innkeeper`, and the unregistered
    /// `example_escort`.
    /// upstream: the `mGossipMenu` half of `PlayerMenu`, filled by `Player::PrepareGossipMenu` and
    /// shipped by the same `SendPreparedGossip` that ships the appended rows.
    pub(crate) pending_prepared:
        HashMap<ObjectGuid, (Vec<wire::server::gossip::GossipOption>, GossipState)>,
    /// Per-player open WASM-plugin gossip menu: the plugin that opened it plus the `(sender, action)`
    /// routing for each option (indexed by option position). The wire carries only the option index
    /// on select, so the map looks the chosen `(sender, action)` up here and routes it back to the
    /// owning plugin's `on_gossip_select`.
    pub(crate) plugin: HashMap<ObjectGuid, PluginGossipMenu>,
}

impl GossipMenus {
    /// Forgets `player`'s open option-click menu because the dialog is closing; the caller then
    /// sends `SMSG_GOSSIP_COMPLETE`. upstream: the menu reset behind `PlayerMenu::CloseGossip`.
    pub(crate) fn close(&mut self, player: ObjectGuid) {
        self.menus.remove(&player);
    }
}

/// What a native script may do to the world: a thin facade over the owning map task,
/// handed into every hook. Verbs are added as ported scripts need them.
///
/// One option of a WASM-plugin gossip menu: an icon, the row text, and the `(sender, action)`
/// routing pair echoed back to the plugin's `on_gossip_select`. upstream: `GossipMenuItem`.
pub struct GossipOption {
    /// `GossipOptionIcon` shown next to the row.
    pub icon: u8,
    /// The row's text.
    pub text: String,
    /// Routing sender id, echoed on select.
    pub sender: u32,
    /// Routing action id, echoed on select.
    pub action: u32,
}

/// A script-built gossip menu currently open for one player: the scripted creature that opened it
/// (so the select routes back to that script) and the per-row `(sender, action)` routing.
///
/// The wire carries only the clicked row's index, but upstream's `GossipSelect_*` is handed the
/// `(sender, action)` the row was *added* with — so the pair is stashed here at send time and
/// resolved on select. Routing on the index instead would misroute the moment a menu withholds a
/// conditional row: Andorov's vendor row sits at index 1 while his parley row is offered and at
/// index 0 once it is not.
///
/// upstream: the `GossipMenuItem` list behind `PlayerMenu::GetGossipMenu()`, read back by
/// `WorldSession::HandleGossipSelectOptionOpcode` (`GetItemSender` / `GetItemAction`).
pub(crate) struct ScriptGossipMenu {
    /// The scripted creature whose `on_gossip_select` the pick routes to.
    pub(crate) giver: ObjectGuid,
    /// `(sender, action)` for each row the SCRIPT added, indexed from [`Self::db_options`].
    pub(crate) routing: Vec<(u32, u32)>,
    /// How many database options sit ahead of the script's rows, from a
    /// [`ScriptCtx::prepare_gossip_menu`] earlier in the same hello. Rows below this index belong
    /// to the DB menu and dispatch through the normal service path; rows at or above it are the
    /// script's own. `0` for the ordinary case of a script menu that replaces the default entirely.
    ///
    /// upstream: one `mGossipMenu` holds both, `PrepareGossipMenu` having filled it before
    /// `ADD_GOSSIP_ITEM` appended — so the wire index spans both halves and the boundary is the
    /// count of prepared rows.
    pub(crate) db_options: usize,
}

impl ScriptGossipMenu {
    /// The `(sender, action)` the SCRIPT registered for wire row `index`, or `None` when that row
    /// is not the script's — either a database option sitting below [`Self::db_options`], or an
    /// index past the rows that were actually sent.
    ///
    /// The wire index spans both halves of a composed menu, so the script's own routing is offset
    /// by the count of prepared rows ahead of it. Both ends matter: forgetting the boundary sends
    /// database clicks to the script, and forgetting the subtraction reads the wrong routing slot
    /// (or none at all) for the script's own rows.
    ///
    /// upstream: `PlayerMenu::GossipOptionSender` / `GossipOptionAction`, which index the one
    /// `mGossipMenu` that `PrepareGossipMenu` and `ADD_GOSSIP_ITEM` both wrote into.
    pub(crate) fn route(&self, index: u32) -> Option<(u32, u32)> {
        usize::try_from(index)
            .ok()?
            .checked_sub(self.db_options)
            .and_then(|slot| self.routing.get(slot).copied())
    }

    /// Whether wire row `index` belongs to the script rather than to the database half.
    pub(crate) fn owns(&self, index: u32) -> bool {
        usize::try_from(index).is_ok_and(|slot| slot >= self.db_options)
    }
}

/// A WASM-plugin gossip menu currently open for one player: the plugin that opened it (so the
/// select routes back to it) and the per-option `(sender, action)` routing.
pub(crate) struct PluginGossipMenu {
    /// The `plugins.plugin` row id of the plugin that sent the menu. Read only by the plugin
    /// dispatch (the select routing), so it is dead without the `plugins` feature.
    #[cfg_attr(not(feature = "plugins"), expect(dead_code))]
    pub(crate) plugin_id: i32,
    /// `(sender, action)` for each option, indexed by the option's wire position.
    pub(crate) routing: Vec<(u32, u32)>,
}

/// What a shown gossip row does when clicked.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "the upstream gossip_menu_option column names"
)]
pub(crate) struct PreparedOption {
    pub(crate) option_id: u32,
    pub(crate) action_menu_id: i32,
    /// A `dbscripts_on_gossip` id fired on selection (`0` = none).
    pub(crate) action_script_id: u32,
    /// A `points_of_interest` marker sent on selection (`0` = none).
    pub(crate) action_poi_id: u32,
}

/// The DB-filtered gossip menu content, before it is serialized. Kept as the structured rows (not
/// pre-built wire bytes) because one caller sends it as-is
/// ([`prepare_gossip`]) and another only wants the row list to append a script's own rows onto
/// ([`super::MapState::prepare_gossip_menu`]).
pub(crate) struct GossipMenuContents {
    pub(crate) giver: ObjectGuid,
    pub(crate) title_text_id: u32,
    /// The `gossip_menu.script_id` of the row that supplied the title text (`0` = none).
    pub(crate) script_id: u32,
    pub(crate) items: Vec<wire::server::gossip::GossipOption>,
    pub(crate) quests: Vec<wire::server::quest_giver::QuestMenuRow>,
}

impl GossipMenuContents {
    /// Builds the `SMSG_GOSSIP_MESSAGE` bytes for this menu. upstream: `PlayerMenu::SendGossipMenu`.
    fn into_wire(self) -> (wire::ServerOpcode, Vec<u8>) {
        gossip_message_bytes(self.giver, self.title_text_id, self.items, self.quests)
    }
}

/// What an NPC interaction opens: a filtered gossip window, or the bare quest frame for pure
/// questgivers.
pub(crate) enum GossipWindow {
    Menu(GossipMenuContents, GossipState),
    QuestFrame,
}

// OMaNGOS plugin ABI (first-party; no CMaNGOS/Eluna counterpart): the mechanism that makes a
// value-returning hook possible at all. Eluna runs in-process and simply calls the script; a wasm
// guest needs the map state moved into its store, which only the map loop can do.
/// A reward whose amount a plugin may still change, computed at a site that cannot dispatch.
///
/// The amount-modifying hooks are *value-returning*, so unlike [`PendingPluginEvent`] they cannot be
/// fire-and-forget — and they cannot fire from the site that computed the amount either, because the
/// `MapState` shuttle needs an owned map and every reward site is a `&mut self` method. So the site
/// queues the computed amount here and returns; the map loop drains this **before** the plugin-event
/// queue, fires the modifier, and calls the matching `apply_*` with whatever the plugin decided.
///
/// Two invariants keep this honest:
///
/// * **Deltas, never targets.** A variant carries a *gain*, not a resulting value, so the `apply_*`
///   half re-reads current state. A queued target computed one loop-iteration earlier could be
///   stale.
/// * **Only queued when someone is subscribed.** Every site gates on the cached
///   [`RewardHooks`](crate::plugins::RewardHooks) first, so with no modifier plugin loaded the
///   reward is applied inline and the path is exactly what it was before this existed. That is the
///   whole safety argument for deferring a reward at all.
///
/// The observable cost when a plugin *is* subscribed: the reward lands one loop-iteration later
/// (same tick, ahead of any other command), so its packets now follow the rest of the triggering
/// event's packets rather than interleaving; and `apply_*` re-reads the player, so a player who died
/// or left the map in between silently loses the reward.
#[cfg(feature = "plugins")]
pub(crate) enum PendingReward {
    /// Experience for `player`. `source` is the kill (the slain unit, which is also what draws the
    /// rested pool, and its group rate), `None` otherwise; `reason` is what the plugin is told.
    Xp {
        player: ObjectGuid,
        amount: u32,
        source: Option<super::loot_state::KillXp>,
        reason: crate::hooks::XpSource,
    },
    /// Copper for `player`. `notify` carries the loot-money notice through to the apply.
    Money {
        player: ObjectGuid,
        amount: u32,
        notify: bool,
        source: crate::hooks::MoneySource,
    },
    /// Skill points for `player`'s `skill` line. `profession` picks the apply: a profession line goes
    /// through the ordinary `set_skill` funnel (which keeps the profession-slot counters), a combat
    /// line through the hand-rolled weapon/defense tail.
    SkillGain {
        player: ObjectGuid,
        skill: u16,
        gain: u16,
        source: crate::hooks::SkillSource,
        profession: bool,
    },
    /// Standing for `player` with `faction`, before spillover.
    Reputation {
        player: ObjectGuid,
        faction: u32,
        delta: i32,
        source: crate::hooks::ReputationSource,
    },
    /// Contribution points for `player`, with the rest of the PvP-credit context the apply needs.
    Honor {
        player: ObjectGuid,
        honor: f32,
        dishonorable: bool,
        is_kill: bool,
        victim: ObjectGuid,
        victim_rank: u32,
        source: crate::hooks::HonorSource,
    },
}

/// A plugin event raised mid-tick or mid-command (combat kills, etc.) that cannot dispatch inline:
/// the `MapState` shuttle needs an owned map, but these fire from inside `&mut self` methods. They
/// queue here and the map loop drains + dispatches them after the current command/tick, once `task`
/// is owned again. Only built with the `plugins` feature.
#[cfg(feature = "plugins")]
pub(crate) enum PendingPluginEvent {
    /// `player` killed the creature `guid` of `entry`. upstream Eluna: `on_kill_creature`.
    KillCreature {
        player: ObjectGuid,
        entry: u32,
        guid: ObjectGuid,
    },
    /// `killer` (a player) killed the player `killed`. upstream Eluna: `on_kill_player`.
    KillPlayer {
        killer: ObjectGuid,
        killed: ObjectGuid,
    },
    /// The player `victim` was killed by the creature `guid` of `entry`. upstream Eluna:
    /// `on_killed_by_creature`.
    KilledByCreature {
        victim: ObjectGuid,
        entry: u32,
        guid: ObjectGuid,
    },
    /// The player `player` entered combat (against `enemy`, 0 if undetermined). upstream Eluna:
    /// `on_enter_combat`.
    EnterCombat {
        player: ObjectGuid,
        enemy: ObjectGuid,
    },
    /// The player `player` left combat. upstream Eluna: `on_leave_combat`.
    LeaveCombat { player: ObjectGuid },
    /// The player `player` was removed from the map (logout / teleport-out / battleground port).
    /// upstream Eluna: `MAP_EVENT_ON_PLAYER_LEAVE`. Queued from `leave`, so the player is already
    /// off the map when the drain fires it (guid-only handle).
    MapPlayerLeave { player: ObjectGuid },
    /// The player `player` returned to life. upstream Eluna: `on_resurrect`.
    Resurrect { player: ObjectGuid },
    /// The player `player`'s state was persisted. upstream Eluna: `on_save`.
    Save { player: ObjectGuid },
    /// The player `player`'s zone changed to `zone`. upstream Eluna: `on_update_zone`.
    UpdateZone { player: ObjectGuid, zone: u32 },
    /// The player `player` looted `count` of item `entry` into their bags. upstream Eluna:
    /// `on_loot_item`.
    LootItem {
        player: ObjectGuid,
        entry: u32,
        count: u32,
    },
    /// The player `player` looted `amount` copper (their share). upstream Eluna: `on_loot_money`.
    LootMoney { player: ObjectGuid, amount: u32 },
    /// The player `player` equipped item `entry` into container `bag`, slot `slot`. upstream Eluna:
    /// `on_equip`.
    Equip {
        player: ObjectGuid,
        entry: u32,
        bag: u32,
        slot: u32,
    },
    /// The player `player` abandoned quest `quest` from their log. upstream Eluna:
    /// `on_quest_abandon`.
    QuestAbandon { player: ObjectGuid, quest: u32 },
    /// Quest `quest`'s status changed for `player` (`change`). upstream Eluna: the accept/complete/
    /// reward funnels aggregated as `on_quest_status_changed`.
    QuestStatusChanged {
        player: ObjectGuid,
        quest: u32,
        change: crate::plugins::QuestStatusChange,
    },
    /// The player `target` was challenged to a duel by `challenger`. upstream Eluna:
    /// `on_duel_request`.
    DuelRequest {
        target: ObjectGuid,
        challenger: ObjectGuid,
    },
    /// The duel between `initiator` and `opponent` went live. upstream Eluna: `on_duel_start`.
    DuelStart {
        initiator: ObjectGuid,
        opponent: ObjectGuid,
    },
    /// The duel ended: `winner` beat `loser` by `kind`. upstream Eluna: `on_duel_end`.
    DuelEnd {
        winner: ObjectGuid,
        loser: ObjectGuid,
        kind: crate::plugins::DuelEndType,
    },
    /// The player `player` discovered map `area`. upstream Eluna: `on_discover_area`.
    DiscoverArea { player: ObjectGuid, area: u32 },
    /// The player `player`'s reputation with `faction` changed to `standing` (the new total).
    /// upstream Eluna: `on_reputation_change`.
    ReputationChange {
        player: ObjectGuid,
        faction: u32,
        standing: i32,
    },
    /// The player `player`'s skill `skill` changed to `value`. upstream Eluna: `on_skill_change`.
    SkillChange {
        player: ObjectGuid,
        skill: u32,
        value: u32,
    },
    /// The player `player` learned rank `rank` of talent spell `spell`. upstream Eluna:
    /// `on_talents_change`.
    TalentsChange {
        player: ObjectGuid,
        spell: u32,
        rank: u32,
    },
    /// The player `player` reset their talents (`cost` copper charged). upstream Eluna:
    /// `on_talents_reset`.
    TalentsReset { player: ObjectGuid, cost: u32 },
    /// The player `player`'s carried money changed to `amount` total copper. upstream Eluna:
    /// `on_money_change`.
    MoneyChange { player: ObjectGuid, amount: u32 },
    /// The player `player` sent mail to `receiver`, attaching `money` copper. upstream Eluna:
    /// `on_send_mail`.
    SendMail {
        player: ObjectGuid,
        receiver: String,
        money: u32,
    },
    /// The player `player` opened a trade with `partner`. upstream Eluna: `on_trade_init`.
    TradeInit {
        player: ObjectGuid,
        partner: ObjectGuid,
    },
    /// The player `player` accepted its trade with `partner`. upstream Eluna: `on_trade_accept`.
    TradeAccept {
        player: ObjectGuid,
        partner: ObjectGuid,
    },
    /// The creature `guid` of `entry` died, killed by `killer`. Keyed by entry. upstream Eluna:
    /// `on_creature_death`.
    CreatureDeath {
        entry: u32,
        guid: ObjectGuid,
        killer: ObjectGuid,
    },
    /// The creature `guid` of `entry` entered combat against `target`. Keyed by entry. upstream
    /// Eluna: `on_creature_enter_combat`.
    CreatureEnterCombat {
        entry: u32,
        guid: ObjectGuid,
        target: ObjectGuid,
    },
    /// The creature `guid` of `entry` left combat. Keyed by entry. upstream Eluna:
    /// `on_creature_leave_combat`.
    CreatureLeaveCombat { entry: u32, guid: ObjectGuid },
    /// The creature `guid` of `entry` was spawned/respawned onto the map. Keyed by entry. upstream
    /// Eluna: `on_creature_spawn`.
    CreatureSpawn { entry: u32, guid: ObjectGuid },
    /// The creature `guid` of `entry` reset its AI (fresh spawn, or evade back to home). Keyed by
    /// entry. upstream Eluna: `CREATURE_EVENT_ON_RESET`.
    CreatureReset { entry: u32, guid: ObjectGuid },
    /// The creature `guid` of `entry` reached its home position after evading. Keyed by entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_REACH_HOME`.
    CreatureReachHome { entry: u32, guid: ObjectGuid },
    /// A creature of `summoner_entry` summoned `summon`. Keyed by the summoner's entry; the payload
    /// is the summoned creature. upstream Eluna: `CREATURE_EVENT_ON_JUST_SUMMONED_CREATURE`.
    CreatureJustSummoned {
        summoner_entry: u32,
        summon: ObjectGuid,
    },
    /// A creature of `summoner_entry` had its summon `summon` despawn. Keyed by the summoner's
    /// entry. upstream Eluna: `CREATURE_EVENT_ON_SUMMONED_CREATURE_DESPAWN`.
    CreatureSummonedDespawn {
        summoner_entry: u32,
        summon: ObjectGuid,
    },
    /// A creature of `summoner_entry` had its summon `summon` die. Keyed by the summoner's entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_SUMMONED_CREATURE_DIED`.
    CreatureSummonedDied {
        summoner_entry: u32,
        summon: ObjectGuid,
    },
    /// The creature `guid` of `entry` reached waypoint `point` (0-based index) on its native path.
    /// Keyed by entry. upstream Eluna: `CREATURE_EVENT_ON_WAYPOINT_REACHED`.
    CreatureReachWp {
        entry: u32,
        guid: ObjectGuid,
        point: u32,
    },
    /// The creature `guid` of `entry` received text-emote `text_emote` from `player`. Keyed by
    /// entry. upstream Eluna: `CREATURE_EVENT_ON_RECEIVE_EMOTE`.
    CreatureReceiveEmote {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        text_emote: u32,
    },
    /// `player` accepted `quest` from the creature questgiver `guid` of `entry`. Keyed by entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_QUEST_ACCEPT`.
    CreatureQuestAccept {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        quest: u32,
    },
    /// `player` turned in `quest` at the creature questgiver `guid` of `entry`. Keyed by entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_QUEST_REWARD`.
    CreatureQuestReward {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        quest: u32,
    },
    /// The creature `guid` of `entry` took `damage` from `attacker`. Keyed by entry. upstream Eluna:
    /// `CREATURE_EVENT_ON_DAMAGE_TAKEN`.
    CreatureDamageTaken {
        entry: u32,
        guid: ObjectGuid,
        attacker: ObjectGuid,
        damage: u32,
    },
    /// The creature `guid` of `entry` had its corpse removed from the map. Keyed by entry. upstream
    /// Eluna: `CREATURE_EVENT_ON_CORPSE_REMOVED`.
    CreatureCorpseRemoved { entry: u32, guid: ObjectGuid },
    /// The creature `guid` of `entry` (the caster) landed `spell` on `target`. Keyed by entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_SPELL_HIT_TARGET`.
    CreatureSpellHitTarget {
        entry: u32,
        guid: ObjectGuid,
        target: ObjectGuid,
        spell: u32,
    },
    /// The creature `guid` of `entry` (the victim) was hit by `caster`'s `spell`. Keyed by entry.
    /// upstream Eluna: `CREATURE_EVENT_ON_SPELL_HIT`.
    CreatureHitBySpell {
        entry: u32,
        guid: ObjectGuid,
        caster: ObjectGuid,
        spell: u32,
    },
    /// A dummy/script effect of `spell` slot `effect_index` from `caster` landed on the creature
    /// `guid` of `entry`. Keyed by entry. upstream Eluna: `CREATURE_EVENT_ON_DUMMY_EFFECT`.
    CreatureDummyEffect {
        entry: u32,
        guid: ObjectGuid,
        caster: ObjectGuid,
        spell: u32,
        effect_index: u32,
    },
    /// The creature `guid` of `entry` was summoned by `summoner`. Keyed by entry (the summon).
    /// upstream Eluna: `CREATURE_EVENT_ON_SUMMONED`.
    CreatureSummoned {
        entry: u32,
        guid: ObjectGuid,
        summoner: ObjectGuid,
    },
    /// `player` queried the questgiver status (`status`) of the creature `guid` of `entry`. Keyed by
    /// entry. upstream Eluna: `CREATURE_EVENT_ON_DIALOG_STATUS`.
    CreatureDialogStatus {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        status: u8,
    },
    /// The creature `guid` of `entry` was removed from the world while alive (despawn / temp-summon
    /// removal). Keyed by entry. upstream Eluna: `CREATURE_EVENT_ON_REMOVE`.
    CreatureRemove { entry: u32, guid: ObjectGuid },
    /// A per-tick AI update for the creature `guid` of `entry`. Keyed by entry; pushed only for
    /// entries a plugin registered (the `plugin_creature_entries` gate). upstream Eluna:
    /// `CREATURE_EVENT_ON_AIUPDATE`.
    CreatureAiUpdate { entry: u32, guid: ObjectGuid },
    /// The creature `guid` of `entry` had its combat target `victim` die. Keyed by entry. upstream
    /// Eluna: `on_creature_target_died`.
    CreatureTargetDied {
        entry: u32,
        guid: ObjectGuid,
        victim: ObjectGuid,
    },
    /// The gameobject `guid` of `entry` was used by player `user`. Keyed by entry. upstream Eluna:
    /// `on_gameobject_use`.
    GameObjectUse {
        entry: u32,
        guid: ObjectGuid,
        user: ObjectGuid,
    },
    /// The gameobject `guid` of `entry` was spawned onto the map. Keyed by entry. upstream Eluna:
    /// `on_gameobject_spawn`.
    GameObjectSpawn { entry: u32, guid: ObjectGuid },
    /// `player` accepted `quest` from the gameobject questgiver `guid` of `entry`. Keyed by entry.
    /// upstream Eluna: `GAMEOBJECT_EVENT_ON_QUEST_ACCEPT`.
    GameObjectQuestAccept {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        quest: u32,
    },
    /// `player` queried the questgiver status (`status`) of the gameobject `guid` of `entry`. Keyed
    /// by entry. upstream Eluna: `GAMEOBJECT_EVENT_ON_DIALOG_STATUS`.
    GameObjectDialogStatus {
        entry: u32,
        guid: ObjectGuid,
        player: ObjectGuid,
        status: u8,
    },
    /// The item `item` of `entry` was used by player `user`. Keyed by entry. upstream Eluna:
    /// `on_item_use`.
    ItemUse {
        entry: u32,
        item: ObjectGuid,
        user: ObjectGuid,
    },
    /// The time-limited item `item` of `entry` expired and was destroyed. Keyed by entry. upstream
    /// Eluna: `ITEM_EVENT_ON_EXPIRE`.
    ItemExpire {
        entry: u32,
        item: ObjectGuid,
        owner: ObjectGuid,
    },
    /// The item `item` of `entry` was removed from a player's bags (full destroy). Keyed by entry.
    /// upstream Eluna: `ITEM_EVENT_ON_REMOVE`.
    ItemRemove {
        entry: u32,
        item: ObjectGuid,
        owner: ObjectGuid,
    },
    /// The item `item` of `entry` was equipped (moved into an equipment slot) by `player`. Keyed by
    /// entry. upstream Eluna: `ITEM_EVENT_ON_EQUIP`.
    ItemEquip {
        entry: u32,
        item: ObjectGuid,
        player: ObjectGuid,
        slot: u32,
    },
    /// The item `item` of `entry` was unequipped (moved out of an equipment slot) by `player`. Keyed
    /// by entry. upstream Eluna: `ITEM_EVENT_ON_UNEQUIP`.
    ItemUnequip {
        entry: u32,
        item: ObjectGuid,
        player: ObjectGuid,
        slot: u32,
    },
    /// The battleground on this map went live (warmup ended). upstream Eluna: `BG_EVENT_ON_START`.
    BgStart,
    /// The battleground ended; `winner` is Horde 0, Alliance 1, or draw 2.
    /// upstream Eluna: `BG_EVENT_ON_END`.
    BgEnd { winner: u8 },
    /// The weather in `zone` changed to `weather_type`/`grade`. upstream Eluna:
    /// `SERVER_EVENT_ON_WEATHER_CHANGE`.
    WeatherChange {
        zone: u32,
        weather_type: u32,
        grade: f32,
    },
    /// A game event was activated (`active`) or deactivated. upstream Eluna:
    /// `SERVER_EVENT_ON_GAME_EVENT_START` / `_STOP`.
    GameEvent { event: u32, active: bool },
    /// `player` entered area-trigger `trigger`. upstream Eluna: the area-trigger server hook.
    AreaTrigger { player: ObjectGuid, trigger: u32 },
    /// The player `player` started casting spell `spell`. upstream Eluna: `on_spell_cast`.
    SpellCast { player: ObjectGuid, spell: u32 },
    /// The spell `spell` was cast by `caster`. Keyed by spell id. upstream Eluna:
    /// `SPELL_EVENT_ON_CAST`.
    CastSpell { spell: u32, caster: ObjectGuid },
    /// The spell `spell` landed on `target`, cast by `caster`. Keyed by spell id. upstream Eluna:
    /// `SPELL_EVENT_ON_HIT`.
    HitSpell {
        spell: u32,
        caster: ObjectGuid,
        target: ObjectGuid,
    },
    /// An aura from `spell` was applied to `target` by `caster`. Keyed by spell id. upstream Eluna:
    /// `SPELL_EVENT_ON_AURA_APPLICATION`.
    AuraApplicationSpell {
        spell: u32,
        caster: ObjectGuid,
        target: ObjectGuid,
    },
    /// A periodic aura from `spell` ticked on `holder` (caster `caster`). Keyed by spell id.
    /// upstream Eluna: `SPELL_EVENT_ON_PERIODIC_TICK`.
    PeriodicTickSpell {
        spell: u32,
        holder: ObjectGuid,
        caster: ObjectGuid,
    },
    /// A proc aura `spell` on `proccer` fired against `target`. Keyed by spell id. upstream Eluna:
    /// `SPELL_EVENT_ON_PROC`.
    ProcSpell {
        spell: u32,
        proccer: ObjectGuid,
        target: ObjectGuid,
    },
    /// One effect (`effect_index`) of `spell` was applied to `target` by `caster`. Keyed by spell
    /// id. upstream Eluna: `SPELL_EVENT_ON_EFFECT_HIT_TARGET`.
    EffectHitTargetSpell {
        spell: u32,
        caster: ObjectGuid,
        target: ObjectGuid,
        effect_index: u32,
    },
    // `on-give-xp` used to queue here as an after-the-fact notification. It is now a *modifier*
    // (Eluna's amount-returning form), so it rides `PendingReward::Xp` and fires before the award
    // lands — a queued notification could not honour a returned amount, because the XP was already
    // in the bar by the time it drained.
    /// The player `player` died to environmental damage (self-inflicted). upstream Eluna:
    /// `on_environmental_death`.
    EnvironmentalDeath { player: ObjectGuid },
}

/// Consumes `player`'s open plugin gossip menu, resolving the option at `index` to
/// `(plugin_id, sender, action)` for an `on_gossip_select` dispatch — or `None` when no plugin
/// menu is open (a native menu, handled the normal way).
#[cfg(feature = "plugins")]
pub(crate) fn take_plugin_gossip(
    world: &mut MapState,
    player: ObjectGuid,
    index: u32,
) -> Option<(i32, u32, u32)> {
    let menu = world.sim.gossip.plugin.get(&player)?;
    let plugin_id = menu.plugin_id;
    let (sender, action) = menu.routing.get(usize::try_from(index).ok()?).copied()?;
    world.sim.gossip.plugin.remove(&player);
    Some((plugin_id, sender, action))
}

pub(crate) fn gossip_hello(world: &mut MapState, player_guid: ObjectGuid, giver: ObjectGuid) {
    // The interaction gate, run before any of the hello work: an NPC that is unselectable, carries
    // no service flags, is unfriendly to the player (either way round), is fighting or dead, or
    // stands out of reach opens no window at all — nor does a player on a taxi, stunned, charmed
    // or in a form that cannot talk. `HandleGossipHelloOpcode` gets this from
    // `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_NONE)` — a zero mask, so the *service* flag check
    // is skipped. A gameobject giver takes the gameobject-use path, so it is left alone here.
    // upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleGossipHelloOpcode`
    // (:330) → classic/src/game/Entities/Player.cpp `Player::GetNPCIfCanInteractWith`
    if giver.is_unit() && !world.npc_if_can_interact(player_guid, giver, 0) {
        return;
    }
    // Opening a native NPC menu replaces any plugin menu the player still had registered (the
    // boost menu auto-opens on a level-1 login and stays in `plugin_gossips` until consumed). If
    // it lingered, a click in this native menu would resolve through `take_plugin_gossip` to the
    // stale plugin routing and re-open the boost menu instead of training/buying. Drop it so the
    // click dispatches natively.
    #[cfg(feature = "plugins")]
    world.sim.gossip.plugin.remove(&player_guid);
    // A wandering NPC stands still while its window is open, instead of walking off mid-sentence.
    // The window is the creature's own `creature_template.interactionpausetimer` when it sets one,
    // otherwise `InteractionPauseTimer`; `0` never pauses.
    // upstream: classic/src/game/Entities/NPCHandler.cpp `HandleGossipHelloOpcode` (:337-339) —
    // `if (uint32 pauseTimer = pCreature->GetInteractionPauseTimer())
    //  pCreature->GetMotionMaster()->PauseWaypoints(pauseTimer)`
    if giver.is_unit() {
        world.pause_for_interaction(giver);
    }
    // Talking to a flight master teaches its node, menu or not.
    // upstream: HandleGossipHelloOpcode's `IsTaxi()` arm → SendLearnNewTaxiNode.
    let just_discovered = taxi_state::taxi_learn_node(world, player_guid, giver);
    // A native script may intercept the gossip (the kodo grants its talk credit and
    // despawns here). It returns whether to skip the default menu. upstream: pGossipHello.
    let mut handled = false;
    world.dispatch_script(giver, |script, ctx| {
        handled = script.on_gossip_hello(ctx, player_guid);
    });
    if handled {
        return;
    }
    // When the flight master's node was *just* discovered and there are no quests to handle,
    // upstream learns the node silently with no gossip window. upstream: SendPreparedGossip's
    // early return on `IsJustDiscoveredNode() && questMenu.Empty()`.
    if just_discovered {
        let no_quests = match world.sim.map.get(player_guid) {
            Some(Entity::Player(player)) => world.quest_menu_items(player, giver).is_empty(),
            _ => true,
        };
        if no_quests {
            return;
        }
    }
    world.npc_hello(player_guid, giver);
}

/// Builds menu `menu_id` for the player — npcflag and condition filtering, option-specific
/// gates — sends it, and remembers the surviving options for click dispatch. The giver's DEFAULT
/// menu (or any menu when `force_quests`) appends the giver's quest list and falls back to menu
/// `0` when it has no rows — the reference's `canSeeQuests`, keyed on the menu id, so an option
/// leading back to the default menu shows the quests again.
///
/// upstream: `Player::PrepareGossipMenu(pSource, menuId, forceQuests)` +
/// `Player::SendPreparedGossip`.
pub(crate) fn prepare_gossip(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    menu_id: u32,
    force_quests: bool,
) {
    // A GAME OBJECT questgiver builds its (simpler) menu through the GO path; a creature uses
    // the full unit-service pipeline. upstream: PrepareGossipMenu dispatches on the source type.
    // upstream: `bool canSeeQuests = menuId == GetDefaultGossipMenuForSource(pSource) ||
    // forceQuests;`
    let can_see_quests = menu_id == world.default_gossip_menu_of(giver) || force_quests;
    let window = if giver.is_game_object() {
        build_go_gossip(world, player_guid, giver, menu_id, can_see_quests)
    } else {
        build_gossip(world, player_guid, giver, menu_id, can_see_quests)
    };
    match window {
        Some(GossipWindow::Menu(contents, state)) => {
            // Picking the window text also starts that `gossip_menu` row's script, with the player
            // as source and the giver as target, once per target.
            // upstream: classic/src/game/Entities/Player.cpp `Player::GetGossipTextId(menuId,
            // pSource)` — `ScriptsStart(SCRIPT_TYPE_GOSSIP, scriptId, this, pSource,
            // SCRIPT_EXEC_PARAM_UNIQUE_BY_TARGET)`
            if contents.script_id != 0 {
                world.start_dbscript_with(
                    ScriptKind::Gossip,
                    contents.script_id,
                    player_guid,
                    giver,
                    Instant::now(),
                    super::ScriptExec::Target,
                );
            }
            world.sim.gossip.menus.insert(player_guid, state);
            let (opcode, body) = contents.into_wire();
            world.send_raw(player_guid, opcode, body);
        }
        // Questgiver without the gossip flag: the client expects the quest frame instead.
        Some(GossipWindow::QuestFrame) => world.send_prepared_quest(player_guid, giver),
        None => {}
    }
}

/// The filtered gossip window for `menu_id`, or `None` when player/giver are gone. A `None`
/// state means the quest frame should replace the gossip window. `can_see_quests` is the
/// reference's flag of that name as `prepare_gossip` computed it.
#[expect(
    clippy::too_many_lines,
    reason = "sequential gossip menu filter and greeting fallback resolution"
)]
pub(crate) fn build_gossip(
    world: &MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    menu_id: u32,
    mut can_see_quests: bool,
) -> Option<GossipWindow> {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return None;
    };
    let Some(Entity::Creature(creature)) = world.sim.map.get(giver) else {
        return None;
    };
    let mut rows = world.sim.npc_store.menu_options(menu_id);
    // The quest-seeing menu without rows borrows menu 0 (the generic vendor/trainer lines).
    if rows.is_empty() && can_see_quests {
        rows = world.sim.npc_store.menu_options(0);
    }
    let mut options = Vec::new();
    let mut items = Vec::new();
    for row in rows {
        if row.npc_flag & creature.npc_flags == 0 {
            continue;
        }
        // A failing condition hides the option — unless the player is a GM, who sees it tagged
        // "(GM ON)". The gossip giver is the condition source (CONDITION_LAST_WAYPOINT reads
        // its waypoint progress — the Pusillin/Mizzle chase). upstream: PrepareGossipMenu's
        // `isGMSkipConditionCheck`, source = the questgiver.
        let condition_failed = row.condition_id != 0
            && !world.condition_satisfied_from(row.condition_id, player, Some(giver));
        if condition_failed && !world.sim.gm.mode.contains(&player_guid) {
            // A QUESTGIVER row whose condition fails takes the quest list with it.
            // upstream: `if (gossipMenu.option_id == GOSSIP_OPTION_QUESTGIVER) canSeeQuests = false;`
            if row.option_id == npc::option::QUESTGIVER {
                can_see_quests = false;
            }
            continue;
        }
        let show = match row.option_id {
            npc::option::GOSSIP => true,
            // "Unlearn my talents" only shows at a class trainer of the player's class once
            // they have talents to spend (level 10+). upstream: PrepareGossipMenu's
            // GOSSIP_OPTION_UNLEARNTALENTS / Creature::CanTrainAndResetTalentsOf.
            npc::option::UNLEARNTALENTS => can_reset_talents_of(player, creature),
            // "Unlearn pet skills" shows at a hunter beast-trainer for a hunter pet that has
            // skills to wipe. upstream: PrepareGossipMenu's GOSSIP_OPTION_UNLEARNPETSKILLS.
            npc::option::UNLEARNPETSKILLS => world.can_unlearn_pet_skills(player_guid, creature),
            // Hidden rows: quests ride the quest list, armorer rows only appear in repair
            // mode, and the menu-0 playerbot row (99) is a non-stock extension the reference
            // hides too.
            npc::option::QUESTGIVER | npc::option::ARMORER | 99 => false,
            npc::option::SPIRITHEALER => player.is_dead(),
            npc::option::VENDOR => world
                .sim
                .npc_store
                .has_vendor_items(creature.entry, creature.vendor_template),
            npc::option::TRAINER => trainer_ops::trainer_fits(world, player, creature),
            // The join row needs the player inside the battleground's level range.
            // upstream: `CanInteractWithBattleMaster(this, false)`.
            npc::option::BATTLEFIELD => world.can_interact_with_battlemaster(player, creature),
            // The stable is a hunter's service. upstream: `getClass() != CLASS_HUNTER`.
            npc::option::STABLEPET => player.class == CLASS_HUNTER,
            // "no checks": the taxi row (its node learn ran at hello), the spirit guide, inn,
            // bank, charter, tabard and auction rows, and the five script option ids.
            npc::option::TAXIVENDOR
            | npc::option::SPIRITGUIDE
            | npc::option::INNKEEPER
            | npc::option::BANKER
            | npc::option::PETITIONER
            | npc::option::TABARDDESIGNER
            | npc::option::AUCTIONEER
            | SD2_OPTION_FIRST..=SD2_OPTION_LAST => true,
            // An option id the reference does not know is never shown ("have unknown gossip
            // option").
            _ => false,
        };
        if !show {
            continue;
        }
        // The row's text is resolved against THIS player's session locale, not a server-wide one:
        // two players reading the same menu on the same tick each see their own language. A row
        // naming a broadcast text reads that instead, in the form matching the giver's gender.
        // upstream: PrepareGossipMenu — `strOptionText = gossipMenu.option_text`, then either
        // `bct->GetText(loc_idx, gender)` (`gender = pCreature->getGender()`) or the
        // `GetGossipMenuItemsLocale(MAKE_PAIR32(menuId, id))` override at
        // `GetSession()->GetSessionDbLocaleIndex()`.
        let text = friendly_option_text(row.text_for(player.locale, creature.gender));
        let message = if condition_failed {
            format!("{text} (GM ON)")
        } else {
            text.to_owned()
        };
        items.push(wire::server::gossip::GossipOption {
            index: u32::try_from(options.len()).unwrap_or(0),
            icon: row.icon,
            coded: row.box_coded,
            message,
        });
        options.push(PreparedOption {
            option_id: row.option_id,
            action_menu_id: row.action_menu_id,
            action_script_id: row.action_script_id,
            action_poi_id: row.action_poi_id,
        });
    }
    // The quest list reads the giver's LIVE questgiver flag: a creature without it lists nothing,
    // whatever its quest relations. upstream: `if (pSource->IsCreature() && canSeeQuests &&
    // !((Unit*)pSource)->isQuestGiver()) canSeeQuests = false;`
    let quests = if can_see_quests && creature.npc_flags & npcflag::QUESTGIVER != 0 {
        world.quest_menu_items(player, giver)
    } else {
        Vec::new()
    };
    // upstream: SendPreparedGossip routes pure questgivers to the quest frame.
    if creature.npc_flags & npcflag::GOSSIP == 0 && !quests.is_empty() {
        return Some(GossipWindow::QuestFrame);
    }
    let (mut title_text_id, script_id) = if menu_id == 0 {
        (world.sim.npc_store.spawn_text(giver.counter()), 0)
    } else {
        // The window text is chosen with the GIVER as the condition source, exactly as the option
        // rows are: `CONDITION_AREAID` searches from it and a `CONDITION_FLAG_SWAP_TARGETS` row
        // (the Love is in the Air guards' "NPC Gender" texts) reads it.
        // upstream: `GetGossipTextId(menuId, pSource)` → `IsConditionSatisfied(.., this, GetMap(),
        // pSource, CONDITION_FROM_GOSSIP_MENU)`.
        world
            .sim
            .npc_store
            .menu_text_and_script(menu_id, &|condition| {
                world.condition_satisfied_from(condition, player, Some(giver))
            })
    };
    // When an NPC has no dedicated `gossip_menu` / `npc_gossip` text (so it would otherwise fall
    // back to the bare `"Greetings $N"` placeholder), prefer its real Blizzard `questgiver_greeting`
    // or `trainer_greeting` row if one exists, else a role-appropriate Vanilla RP greeting.
    if title_text_id == npc::DEFAULT_GOSSIP_MESSAGE {
        if (world
            .sim
            .npc_store
            .questgiver_greeting(creature.entry)
            .is_some()
            || world
                .sim
                .npc_store
                .trainer_greeting(creature.entry, player.locale)
                .is_some())
            && creature.entry <= npc::SYNTH_CREATURE_ENTRY_MASK
        {
            title_text_id = npc::SYNTH_CREATURE_GREETING_PREFIX | creature.entry;
        } else if let Some(role_id) = role_greeting_text_id(creature.npc_flags) {
            title_text_id = role_id;
        }
    }
    Some(GossipWindow::Menu(
        GossipMenuContents {
            giver,
            title_text_id,
            script_id,
            items,
            quests,
        },
        GossipState { giver, options },
    ))
}

/// Replaces raw CMaNGOS menu-0 symbolic option tokens (`GOSSIP_OPTION_AUCTIONEER`, etc.) with
/// proper Vanilla interaction text.
fn friendly_option_text(raw: &str) -> &str {
    match raw {
        "GOSSIP_OPTION_AUCTIONEER" => "I want to browse the auction house.",
        "GOSSIP_OPTION_BANKER" => "I would like to check my deposit box.",
        "GOSSIP_OPTION_SPIRITHEALER" | "GOSSIP_OPTION_SPIRITGUIDE" => "Return me to life.",
        "GOSSIP_OPTION_ARMORER" => "I want to browse your goods.",
        "GOSSIP_OPTION_QUESTGIVER" => "I have a quest.",
        other => other,
    }
}

/// Synthetic RP greeting `text_id` for an NPC whose `npc_flags` identify its role when no DB
/// `gossip_menu` or `npc_gossip` row exists.
const fn role_greeting_text_id(flags: u32) -> Option<u32> {
    if flags & npcflag::AUCTIONEER != 0 {
        Some(npc::SYNTH_GREETING_AUCTIONEER)
    } else if flags & npcflag::BANKER != 0 {
        Some(npc::SYNTH_GREETING_BANKER)
    } else if flags & npcflag::INNKEEPER != 0 {
        Some(npc::SYNTH_GREETING_INNKEEPER)
    } else if flags & npcflag::FLIGHTMASTER != 0 {
        Some(npc::SYNTH_GREETING_FLIGHTMASTER)
    } else if flags & (npcflag::SPIRITHEALER | npcflag::SPIRITGUIDE) != 0 {
        Some(npc::SYNTH_GREETING_SPIRITHEALER)
    } else if flags & npcflag::TRAINER != 0 {
        Some(npc::SYNTH_GREETING_TRAINER)
    } else if flags & npcflag::STABLEMASTER != 0 {
        Some(npc::SYNTH_GREETING_STABLEMASTER)
    } else if flags & npcflag::BATTLEMASTER != 0 {
        Some(npc::SYNTH_GREETING_BATTLEMASTER)
    } else if flags & (npcflag::TABARDDESIGNER | npcflag::PETITIONER) != 0 {
        Some(npc::SYNTH_GREETING_GUILD)
    } else if flags & npcflag::REPAIR != 0 {
        Some(npc::SYNTH_GREETING_REPAIR)
    } else if flags & npcflag::VENDOR != 0 {
        Some(npc::SYNTH_GREETING_VENDOR)
    } else if flags & npcflag::QUESTGIVER != 0 {
        Some(npc::SYNTH_GREETING_QUESTGIVER)
    } else {
        None
    }
}

/// The filtered gossip window for a GAME OBJECT questgiver's menu `menu_id` — the GO analog of
/// [`build_gossip`]. A GO has no npcflags and none of the unit services
/// (vendor/trainer/talents/…), so only GOSSIP options survive — condition-filtered, opening a
/// submenu or firing `dbscripts_on_gossip` on click (the Gnomeregan punch cards, Un'Goro pylon
/// transcripts, BWL Orb of Command) — plus the GO's own quest list. When no gossip option
/// survives but quests remain, the client gets the quest frame (a pure questgiver GO, e.g. a
/// wanted poster). upstream: `Player::PrepareGossipMenu(GameObject*, gossipId)` +
/// `SendPreparedGossip` (the `TYPEID_GAMEOBJECT` branches, which skip the npcflag gate).
pub(crate) fn build_go_gossip(
    world: &MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    menu_id: u32,
    mut can_see_quests: bool,
) -> Option<GossipWindow> {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return None;
    };
    if !matches!(world.sim.map.get(giver), Some(Entity::GameObject(_))) {
        return None;
    }
    let mut options = Vec::new();
    let mut items = Vec::new();
    let mut rows = world.sim.npc_store.menu_options(menu_id);
    // The quest-seeing menu without rows borrows menu 0, whose service rows a GO then drops.
    // upstream: PrepareGossipMenu's `pMenuItemBounds = GetGossipMenuItemsMapBounds(0)`.
    if rows.is_empty() && can_see_quests {
        rows = world.sim.npc_store.menu_options(0);
    }
    for row in rows {
        // No npcflag gate (that check is unit-only upstream). A failing condition hides the
        // option unless the player is a GM (tagged "(GM ON)"); the GO is the condition source.
        let condition_failed = row.condition_id != 0
            && !world.condition_satisfied_from(row.condition_id, player, Some(giver));
        if condition_failed && !world.sim.gm.mode.contains(&player_guid) {
            if row.option_id == npc::option::QUESTGIVER {
                can_see_quests = false;
            }
            continue;
        }
        // Only GOSSIP options belong on a GO menu — quest rows ride the quest list and the unit
        // services never appear on one.
        if row.option_id != npc::option::GOSSIP {
            continue;
        }
        // Same text resolution as the creature path: PrepareGossipMenu localises the option text
        // before AddMenuItem regardless of whether the source is a unit or a gameobject. A game
        // object has no gender, so a broadcast text is read in its male form (`GENDER_MALE`, the
        // reference's initial value).
        let text = row.text_for(player.locale, crate::entities::identity::gender::MALE);
        let message = if condition_failed {
            format!("{text} (GM ON)")
        } else {
            text.to_owned()
        };
        items.push(wire::server::gossip::GossipOption {
            index: u32::try_from(options.len()).unwrap_or(0),
            icon: row.icon,
            coded: row.box_coded,
            message,
        });
        options.push(PreparedOption {
            option_id: row.option_id,
            action_menu_id: row.action_menu_id,
            action_script_id: row.action_script_id,
            action_poi_id: row.action_poi_id,
        });
    }
    let quests = if can_see_quests {
        world.quest_menu_items(player, giver)
    } else {
        Vec::new()
    };
    // No gossip options but quests to give → the quest frame, matching SendPreparedGossip's GO
    // route for a pure questgiver object.
    if options.is_empty() && !quests.is_empty() {
        return Some(GossipWindow::QuestFrame);
    }
    // The GO is the condition source of its own menu text. upstream: `GetGossipTextId(menuId,
    // pSource)`.
    let (title_text_id, script_id) = world
        .sim
        .npc_store
        .menu_text_and_script(menu_id, &|condition| {
            world.condition_satisfied_from(condition, player, Some(giver))
        });
    Some(GossipWindow::Menu(
        GossipMenuContents {
            giver,
            title_text_id,
            script_id,
            items,
            quests,
        },
        GossipState { giver, options },
    ))
}

/// Dispatches a clicked gossip option against the menu prepared for this player.
///
/// upstream: `WorldSession::HandleGossipSelectOptionOpcode` + `Player::OnGossipSelect`.
// One arm per gossip service option, mirroring upstream's `OnGossipSelect` switch — a flat
// dispatch whose length is the option count, not branching complexity.
#[expect(clippy::too_many_lines)]
pub(crate) fn gossip_select(
    world: &mut MapState,
    player_guid: ObjectGuid,
    giver: ObjectGuid,
    index: u32,
) {
    // Every pick re-runs the interaction gate before anything is dispatched — script rows and
    // database rows alike — so a menu opened up close cannot be worked from across the map, nor
    // once the NPC has gone into combat: a creature through `GetNPCIfCanInteractWith(guid,
    // UNIT_NPC_FLAG_NONE)`, a gameobject through `GetGameObjectIfCanInteractWith(guid)`.
    // upstream: classic/src/game/Entities/NPCHandler.cpp
    // `WorldSession::HandleGossipSelectOptionOpcode` (:370-392)
    if giver.is_any_creature() && !world.npc_if_can_interact(player_guid, giver, 0) {
        return;
    }
    if giver.is_game_object() && !world.go_if_can_interact(player_guid, giver) {
        return;
    }
    // A script-built menu routes its pick to the script, carrying the `(sender, action)` the row was
    // added with rather than its wire index. upstream: GossipSelect_* via
    // `HandleGossipSelectOptionOpcode`'s `GetItemSender(index)` / `GetItemAction(index)`.
    // A composed menu (`prepare_gossip_menu` then script rows) carries both halves in one index
    // space: rows below `db_options` are the creature's database options and dispatch through the
    // normal service path below, rows at or above it are the script's own.
    // upstream: one `mGossipMenu` holds both, so `GossipOptionSender`/`GossipOptionAction` read the
    // same list whichever half the client clicked.
    let script_row = world
        .sim
        .gossip
        .script
        .get(&player_guid)
        .filter(|menu| menu.giver == giver)
        .is_some_and(|menu| menu.owns(index));
    if script_row {
        let picked = world
            .sim
            .gossip
            .script
            .remove(&player_guid)
            .and_then(|menu| menu.route(index));
        // The engine does NOT close here. Upstream's `HandleGossipSelectOptionOpcode` dispatches
        // straight to `OnGossipSelect` and never touches the window — closing it is the script's
        // own `CLOSE_GOSSIP_MENU()`, which most of them call and some deliberately do not. Closing
        // centrally broke every multi-page conversation: the script answered a page turn with a new
        // `SMSG_GOSSIP_MESSAGE`, so the client received COMPLETE *then* MESSAGE where upstream
        // sends only MESSAGE. Vaelastrasz, Victor Nefarius, Majordomo, Lady Prestor and Krug all
        // page that way.
        // upstream: classic/src/game/Entities/NPCHandler.cpp
        // `WorldSession::HandleGossipSelectOptionOpcode` (:380) — `OnGossipSelect` and nothing else.
        //
        // An index past the menu's rows is a client that clicked something we never sent; upstream's
        // `GetItemSender` returns nothing for it and the handler falls through without dispatching.
        let Some((sender, action)) = picked else {
            return;
        };
        world.dispatch_script(giver, |script, ctx| {
            script.on_gossip_select(ctx, player_guid, sender, action);
        });
        return;
    }
    let Some(state) = world.sim.gossip.menus.get(&player_guid) else {
        return;
    };
    if state.giver != giver {
        return;
    }
    let Some(option) = state.options.get(index as usize).copied() else {
        return;
    };
    // A direction option drops its map marker ("show me the bank").
    // upstream: Player::OnGossipSelect → PlayerTalkClass->SendPointOfInterest.
    if option.action_poi_id != 0
        && let Some(poi) = world.sim.npc_store.point_of_interest(option.action_poi_id)
    {
        // The marker's tooltip is the asking player's, in their locale. upstream:
        // `PlayerMenu::SendPointOfInterest(poi_id)` overrides `icon_name` from
        // `GetPointOfInterestLocale(poi_id)` at `GetMenuSession()->GetSessionDbLocaleIndex()`.
        let locale = world.map_player_locale(player_guid);
        let (opcode, body) = wire::server::gossip::gossip_poi(
            poi.flags,
            poi.x,
            poi.y,
            poi.icon,
            poi.data,
            poi.name.get(locale),
        );
        world.send_raw(player_guid, opcode, body);
    }
    // A scripted option fires its dbscript alongside the service. The endpoints differ by
    // giver kind: a creature giver is the source and the player the target, but a GAME OBJECT
    // giver flips them — the player is the source and the GO the target (the Gnomeregan
    // punch cards, the Un'Goro pylons, and the BWL Orb of Command all world-cast on the
    // player through `SOURCE_TARGETS_SELF`). Either way the run is unique by the GIVER, so
    // spamming the option does not stack copies of its RP. upstream: Player::OnGossipSelect
    // (:11957-11959) — `ScriptsStart(.., pSource, this, UNIQUE_BY_SOURCE)` for a creature vs
    // `(.., this, pSource, UNIQUE_BY_TARGET)` for a GO.
    if option.action_script_id != 0 {
        let (script_source, script_target, exec) = if giver.is_game_object() {
            (player_guid, giver, super::ScriptExec::Target)
        } else {
            (giver, player_guid, super::ScriptExec::Source)
        };
        world.start_dbscript_with(
            ScriptKind::Gossip,
            option.action_script_id,
            script_source,
            script_target,
            Instant::now(),
            exec,
        );
    }
    match option.option_id {
        npc::option::GOSSIP => {
            // Positive action menus open a submenu, negative ones close, zero stays.
            if option.action_menu_id > 0 {
                prepare_gossip(
                    world,
                    player_guid,
                    giver,
                    option.action_menu_id.unsigned_abs(),
                    false,
                );
            } else if option.action_menu_id < 0 {
                close_gossip(world, player_guid);
                // A dead-end dialog line is the "speak to" half of a kill-or-speak objective: the
                // row that ends the conversation credits the creature it was read from. Skipped for
                // a game-object giver, which has no creature entry to credit — upstream reads
                // `pSource->GetEntry()` off a `Creature*` here.
                //
                // Latent on today's content: 201 `gossip_menu_option` rows across 153 menus carry
                // this shape and 146 creature templates can reach one, but ZERO quest objectives
                // name any of those 146 — so the arm is ported and correct rather than currently
                // observable. It is the engine half; the live users of `TalkedToCreature` in 1.12
                // are the native scripts (the Desolace kodo, the Garments quests).
                //
                // upstream: classic/src/game/Entities/Player.cpp `Player::OnGossipSelect`'s
                // `GOSSIP_OPTION_GOSSIP` arm — `m_playerMenu->CloseGossip(); TalkedToCreature(...)`
                // (:11832)
                if let Some(Entity::Creature(creature)) = world.sim.map.get(giver) {
                    let entry = creature.entry;
                    questgiver_ops::talked_to_creature(world, player_guid, entry, giver);
                }
            }
        }
        npc::option::QUESTGIVER => world.send_prepared_quest(player_guid, giver),
        npc::option::TRAINER => trainer_ops::send_trainer_list(world, player_guid, giver),
        npc::option::VENDOR | npc::option::ARMORER => {
            world.send_vendor_list(player_guid, giver);
        }
        // The innkeeper's "Make this inn your home": the client pops a confirm box and
        // answers with CMSG_BINDER_ACTIVATE. upstream: OnGossipSelect GOSSIP_OPTION_INNKEEPER.
        npc::option::INNKEEPER => {
            close_gossip(world, player_guid);
            let (opcode, body) = wire::server::binder::binder_confirm(giver.raw());
            world.send_raw(player_guid, opcode, body);
        }
        // The flight map. upstream: OnGossipSelect GOSSIP_OPTION_TAXIVENDOR →
        // SendTaxiMenu (the node was learned at gossip hello).
        npc::option::TAXIVENDOR => {
            close_gossip(world, player_guid);
            taxi_state::taxi_query_nodes(world, player_guid, giver);
        }
        // "Return me to life": the healer casts Spirit Healer Res (17251) on itself on the ghost's
        // behalf; its dummy effect asks the ghost to confirm (`SMSG_SPIRIT_HEALER_CONFIRM`), and
        // only the client's accept — `CMSG_SPIRIT_HEALER_ACTIVATE` — resurrects.
        // upstream: classic/src/game/Entities/Player.cpp `Player::OnGossipSelect`
        // (`GOSSIP_OPTION_SPIRITHEALER`: `if (IsDead()) pSource->CastSpell(pSource, 17251,
        // TRIGGERED_OLD_TRIGGERED, nullptr, nullptr, GetObjectGuid())`)
        npc::option::SPIRITHEALER => {
            close_gossip(world, player_guid);
            if matches!(world.sim.map.get(player_guid), Some(Entity::Player(p)) if p.is_dead()) {
                // `unit->CastSpell(unit, 17251, TRIGGERED_OLD_TRIGGERED, …, _player)`.
                super::cast_state::mark_next_cast_at_unit(world);
                world.cast_triggered_for(giver, SPIRIT_HEALER_RES, giver, player_guid);
            }
        }
        // The two "unlearn" services close the menu and pop a cost-confirm box; the client
        // answers a confirm with MSG_TALENT_WIPE_CONFIRM / CMSG_PET_UNLEARN, serviced by
        // `talent_wipe_confirm` / `pet_unlearn`. upstream: SendTalentWipeConfirm /
        // SendPetSkillWipeConfirm.
        npc::option::UNLEARNTALENTS => world.send_talent_wipe_confirm(player_guid, giver),
        npc::option::UNLEARNPETSKILLS => world.send_pet_skill_wipe_confirm(player_guid),
        // The remaining service options open their window server-side — the client never sends
        // the bare activate opcode (CMSG_BANKER_ACTIVATE, MSG_AUCTION_HELLO, …) once the
        // service is reached through a gossip menu. upstream: Player::OnGossipSelect's
        // GOSSIP_OPTION_BANKER/AUCTIONEER/PETITIONER/BATTLEFIELD/TABARDDESIGNER/STABLEPET arms.
        npc::option::BANKER => world.banker_activate(player_guid, giver),
        npc::option::AUCTIONEER => super::auction_state::auction_hello(world, player_guid, giver),
        npc::option::PETITIONER => {
            super::petition_ops::petition_showlist(world, player_guid, giver);
        }
        npc::option::BATTLEFIELD => world.send_battlemaster_hello(player_guid, giver),
        // The stable list loads from the pet DB (async), so it re-queues like SPIRITHEALER
        // rather than running inline in this sync handler.
        npc::option::STABLEPET => {
            let _ = world.sim.self_tx.send(MapCommand::ListStabledPets {
                player: player_guid,
                npc: giver,
            });
        }
        // The tabard UI; the client answers a design with MSG_SAVE_GUILD_EMBLEM (already serviced).
        npc::option::TABARDDESIGNER => {
            let (opcode, body) = wire::server::gossip::tabard_vendor_activate(giver.raw());
            world.send_raw(player_guid, opcode, body);
        }
        other => {
            // The remaining services close the window instead of leaving a dead dialog.
            close_gossip(world, player_guid);
            tracing::warn!(
                ?player_guid,
                option = other,
                "gossip option not serviced yet"
            );
        }
    }
}

/// Closes the gossip/quest dialog (`SMSG_GOSSIP_COMPLETE`).
pub(crate) fn close_gossip(world: &mut MapState, player_guid: ObjectGuid) {
    world.sim.gossip.close(player_guid);
    let (opcode, body) = wire::server::gossip::gossip_complete();
    world.send_raw(player_guid, opcode, body);
}
#[cfg(test)]
mod tests {
    use super::prepare_gossip;
    use crate::entities::Entity;
    use crate::locales::{Locale, LocaleText};
    use crate::npc::GossipOption;
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;
    use shared::ObjectGuid;

    /// The option texts of the last `SMSG_GOSSIP_MESSAGE` sent to `who`.
    fn gossip_options_sent(fixture: &mut TestMap, who: ObjectGuid) -> Vec<String> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } if opcode == wire::SMSG_GOSSIP_MESSAGE => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::GossipMessage { options, .. }) => {
                            Some(options)
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .next_back()
            .map(|options| {
                options
                    .into_iter()
                    .map(|item| item.message)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    /// The quest ids of the last `SMSG_GOSSIP_MESSAGE` sent to `who`.
    fn gossip_quests_sent(fixture: &mut TestMap, who: ObjectGuid) -> Vec<u32> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } if opcode == wire::SMSG_GOSSIP_MESSAGE => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::GossipMessage { quests, .. }) => {
                            Some(quests.into_iter().map(|quest| quest.quest_id).collect())
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .next_back()
            .unwrap_or_default()
    }

    /// One plain option row of `option_id` gated on `npc_flag`.
    fn option_row(id: u32, option_id: u32, npc_flag: u32, text: &str) -> GossipOption {
        GossipOption {
            id,
            text: LocaleText::new(text.to_owned()),
            option_id,
            npc_flag,
            ..GossipOption::default()
        }
    }

    /// "I'd like to stable my pet here" is a hunter's row: every other class sees the stable master
    /// without it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` —
    /// `case GOSSIP_OPTION_STABLEPET: if (getClass() != CLASS_HUNTER) hasMenuItem = false;`
    #[tokio::test]
    async fn the_stable_row_is_shown_to_hunters_only() {
        const MENU_ID: u32 = 4100;
        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![option_row(
                0,
                crate::npc::option::STABLEPET,
                super::npcflag::STABLEMASTER,
                "I'd like to stable my pet here.",
            )],
        )]);
        let hunter = fixture.spawn_player(|player| player.class = 3);
        let warrior = fixture.spawn_player(|player| player.class = 1);
        let master = fixture.spawn_creature(|creature| {
            creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::STABLEMASTER;
            creature.gossip_menu_id = MENU_ID;
        });

        prepare_gossip(fixture.map(), hunter, master, MENU_ID, false);
        prepare_gossip(fixture.map(), warrior, master, MENU_ID, false);

        assert_eq!(gossip_options_sent(&mut fixture, hunter).len(), 1);
        assert!(gossip_options_sent(&mut fixture, warrior).is_empty());
    }

    /// The battlemaster's join row needs the player inside the battleground's level range: a level-9
    /// player at a Warsong Gulch battlemaster (10-60) does not see it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` —
    /// `case GOSSIP_OPTION_BATTLEFIELD: if (!pCreature->CanInteractWithBattleMaster(this, false))`
    /// → Creature.cpp `CanInteractWithBattleMaster` → `Player::GetBGAccessByLevel`
    #[tokio::test]
    async fn the_battlefield_row_needs_the_battlegrounds_level_range() {
        const MENU_ID: u32 = 4101;
        const BATTLEMASTER_ENTRY: u32 = 14_981;
        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![option_row(
                0,
                crate::npc::option::BATTLEFIELD,
                super::npcflag::BATTLEMASTER,
                "I would like to go to the battleground.",
            )],
        )]);
        fixture.map().sim.battlemaster_bgs.insert(
            BATTLEMASTER_ENTRY,
            crate::bg::BattlegroundType::WarsongGulch,
        );
        fixture
            .map()
            .sim
            .bg_level_ranges
            .insert(crate::bg::BattlegroundType::WarsongGulch, (10, 60));
        let too_young = fixture.spawn_player(|player| player.level = 9);
        let old_enough = fixture.spawn_player(|player| player.level = 10);
        let master = fixture.spawn_creature(|creature| {
            creature.entry = BATTLEMASTER_ENTRY;
            creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::BATTLEMASTER;
            creature.gossip_menu_id = MENU_ID;
        });

        prepare_gossip(fixture.map(), too_young, master, MENU_ID, false);
        prepare_gossip(fixture.map(), old_enough, master, MENU_ID, false);

        assert!(gossip_options_sent(&mut fixture, too_young).is_empty());
        assert_eq!(gossip_options_sent(&mut fixture, old_enough).len(), 1);
    }

    /// `CMSG_BATTLEMASTER_HELLO` stops a battlemaster walking its waypoints for the interaction
    /// pause; a creature without the battlemaster flag is ignored outright.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
    /// `HandleBattlemasterHelloOpcode` (:49-53)
    #[tokio::test]
    async fn the_battlemaster_hello_pauses_the_battlemaster() {
        const BATTLEMASTER_ENTRY: u32 = 14_981;
        let mut fixture = TestMap::new();
        fixture.map().sim.battlemaster_bgs.insert(
            BATTLEMASTER_ENTRY,
            crate::bg::BattlegroundType::WarsongGulch,
        );
        let player = fixture.spawn_player(|player| player.level = 20);
        let master = fixture.spawn_creature(|creature| {
            creature.entry = BATTLEMASTER_ENTRY;
            creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::BATTLEMASTER;
        });
        let plain = fixture.spawn_creature(|creature| {
            creature.entry = BATTLEMASTER_ENTRY;
            creature.npc_flags = super::npcflag::GOSSIP;
        });

        fixture.map().battlemaster_hello(player, master);
        fixture.map().battlemaster_hello(player, plain);

        assert!(fixture.map().sim.escort.paused_until.contains_key(&master));
        assert!(!fixture.map().sim.escort.paused_until.contains_key(&plain));
    }

    /// The quest half of a gossip window needs the giver's LIVE questgiver flag: a creature that
    /// starts a quest but carries no `UNIT_NPC_FLAG_QUESTGIVER` (Guard Didier, 16226, npcflags 1)
    /// lists nothing.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` —
    /// `if (pSource->IsCreature() && canSeeQuests && !((Unit*)pSource)->isQuestGiver())
    /// canSeeQuests = false;`
    #[tokio::test]
    async fn a_giver_without_the_questgiver_flag_lists_no_quests() {
        const MENU_ID: u32 = 4102;
        const ENTRY: u32 = 16_226;
        const QUEST: u32 = 9165;
        let mut fixture = TestMap::new()
            .with_gossip_menu_options([(
                MENU_ID,
                vec![option_row(
                    0,
                    crate::npc::option::GOSSIP,
                    super::npcflag::GOSSIP,
                    "Hello.",
                )],
            )])
            .with_creature_quests(
                [crate::quests::QuestTemplate {
                    entry: QUEST,
                    method: 2,
                    max_level: 255,
                    ..crate::quests::QuestTemplate::default()
                }],
                [(ENTRY, vec![QUEST])],
            );
        let player = fixture.spawn_player(|_| {});
        let didier = fixture.spawn_creature(|creature| {
            creature.entry = ENTRY;
            creature.npc_flags = super::npcflag::GOSSIP;
            creature.gossip_menu_id = MENU_ID;
        });

        prepare_gossip(fixture.map(), player, didier, MENU_ID, false);
        assert!(gossip_quests_sent(&mut fixture, player).is_empty());

        // With the flag the same quest is listed.
        if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(didier) {
            creature.npc_flags |= super::npcflag::QUESTGIVER;
        }
        prepare_gossip(fixture.map(), player, didier, MENU_ID, false);
        assert_eq!(gossip_quests_sent(&mut fixture, player), vec![QUEST]);
    }

    /// Whether a menu lists the giver's quests is decided by its id: an option leading BACK to the
    /// giver's default menu shows the quests again (the AQ war-effort officers' "back" rows).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` —
    /// `bool canSeeQuests = menuId == GetDefaultGossipMenuForSource(pSource) || forceQuests;`
    #[tokio::test]
    async fn navigating_back_to_the_default_menu_shows_the_quests_again() {
        const DEFAULT_MENU: u32 = 6599;
        const SUBMENU: u32 = 6700;
        const ENTRY: u32 = 15_383;
        const QUEST: u32 = 8792;
        let mut fixture = TestMap::new()
            .with_gossip_menu_options([
                (
                    DEFAULT_MENU,
                    vec![GossipOption {
                        action_menu_id: 6700,
                        ..option_row(0, crate::npc::option::GOSSIP, 1, "What is a Signet?")
                    }],
                ),
                (
                    SUBMENU,
                    vec![GossipOption {
                        action_menu_id: 6599,
                        ..option_row(0, crate::npc::option::GOSSIP, 1, "Back.")
                    }],
                ),
            ])
            .with_creature_quests(
                [crate::quests::QuestTemplate {
                    entry: QUEST,
                    method: 2,
                    max_level: 255,
                    ..crate::quests::QuestTemplate::default()
                }],
                [(ENTRY, vec![QUEST])],
            );
        let player = fixture.spawn_player(|_| {});
        let officer = fixture.spawn_creature(|creature| {
            creature.entry = ENTRY;
            creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::QUESTGIVER;
            creature.gossip_menu_id = DEFAULT_MENU;
        });
        prepare_gossip(fixture.map(), player, officer, DEFAULT_MENU, false);
        assert_eq!(gossip_quests_sent(&mut fixture, player), vec![QUEST]);

        // Into the submenu: no quests there.
        super::gossip_select(fixture.map(), player, officer, 0);
        assert!(gossip_quests_sent(&mut fixture, player).is_empty());

        // And back out to the default menu: the quests are back.
        super::gossip_select(fixture.map(), player, officer, 0);
        assert_eq!(gossip_quests_sent(&mut fixture, player), vec![QUEST]);
    }

    /// A row naming an `option_broadcast_text` reads its text from that broadcast text — the form
    /// matching the GIVER's gender, in the session's locale — and not from `option_text` or
    /// `locales_gossip_menu_option`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` (:11677-11689) —
    /// `strOptionText = bct->GetText(loc_idx, gender)` with `gender = pCreature->getGender()`
    #[tokio::test]
    async fn a_broadcast_text_row_reads_the_givers_gendered_broadcast_form() {
        use crate::entities::identity::gender;
        const MENU_ID: u32 = 6917;
        let mut option_text = LocaleText::new("option_text".to_owned());
        option_text.set(Locale::DeDe, "locales_gossip_menu_option".to_owned());
        let mut female = LocaleText::new("Farewell.".to_owned());
        female.set(Locale::DeDe, "Lebt wohl.".to_owned());
        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![GossipOption {
                text: option_text,
                broadcast: Some(crate::npc::GossipBroadcast {
                    option: Some(crate::npc::BroadcastForms {
                        male: LocaleText::new(String::new()),
                        female,
                    }),
                    box_text: None,
                }),
                ..option_row(3, crate::npc::option::GOSSIP, 1, "")
            }],
        )]);
        let english = fixture.spawn_player(|player| player.locale = Locale::EnUs);
        let german = fixture.spawn_player(|player| player.locale = Locale::DeDe);
        let her = fixture.spawn_creature(|creature| {
            creature.npc_flags = 1;
            creature.gender = gender::FEMALE;
        });
        let him = fixture.spawn_creature(|creature| {
            creature.npc_flags = 1;
            creature.gender = gender::MALE;
        });

        for (player, giver, expected) in [
            (english, her, "Farewell."),
            (german, her, "Lebt wohl."),
            (english, him, ""),
        ] {
            prepare_gossip(fixture.map(), player, giver, MENU_ID, false);
            assert_eq!(gossip_options_sent(&mut fixture, player), vec![expected]);
        }
    }

    /// Two players opening the same `gossip_menu_option` row on the same tick each read it in their
    /// own session locale — which is the whole point of loading `locales_gossip_menu_option`.
    ///
    /// Mutation: making either `build_gossip` (creature) or `build_go_gossip` (gameobject) resolve
    /// the row with `crate::locales::DEFAULT_LOCALE` instead of `player.locale` fails this and only
    /// this test. Both are checked because they are two independent copies of the resolution. That is the exact shape of a
    /// locale layer that compiles, loads its rows, and is dead — a store full of translations the
    /// packet builder never consults.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp [`Player::PrepareGossipMenu`] — the
    /// `GetGossipMenuItemsLocale(MAKE_PAIR32(menuId, id))` override taken at
    /// `GetSession()->GetSessionDbLocaleIndex()`
    #[tokio::test]
    async fn a_gossip_menu_option_resolves_in_each_players_own_locale() {
        /// Any menu id; the row below is its only option.
        const MENU_ID: u32 = 4995;
        /// `UNIT_NPC_FLAG_GOSSIP` — the row and the creature must share a flag to be listed.
        const GOSSIP_FLAG: u32 = 0x0001;

        // Arrange: one option row with a German override, as a populated `option_text_loc3` gives.
        let mut text = LocaleText::new("Tell me more.".to_owned());
        text.set(Locale::DeDe, "Erzähl mir mehr.".to_owned());
        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![GossipOption {
                id: 0,
                text,
                option_id: crate::npc::option::GOSSIP,
                npc_flag: GOSSIP_FLAG,
                ..GossipOption::default()
            }],
        )]);
        let english = fixture.spawn_player(|player| player.locale = Locale::EnUs);
        let german = fixture.spawn_player(|player| player.locale = Locale::DeDe);
        let npc = fixture.spawn_creature(|creature| creature.npc_flags = GOSSIP_FLAG);

        // Act: the same menu, both players, the same tick.
        prepare_gossip(fixture.map(), english, npc, MENU_ID, false);
        prepare_gossip(fixture.map(), german, npc, MENU_ID, false);

        // Assert
        assert_eq!(
            gossip_options_sent(&mut fixture, english),
            vec!["Tell me more."],
            "the enUS session reads the option_text column"
        );
        assert_eq!(
            gossip_options_sent(&mut fixture, german),
            vec!["Erzähl mir mehr."],
            "the deDE session reads its own override, not the default column"
        );

        // The gameobject path is a second, independent copy of the same resolution — the option
        // rows are shared but the builder is not, so a fix applied to one and not the other is
        // exactly the kind of half-port a creature-only test blesses. Same menu, same rows, a
        // gameobject giver.
        let go = fixture.spawn_gameobject(|_| {});
        prepare_gossip(fixture.map(), english, go, MENU_ID, false);
        prepare_gossip(fixture.map(), german, go, MENU_ID, false);
        assert_eq!(
            gossip_options_sent(&mut fixture, english),
            vec!["Tell me more."],
            "the gameobject path reads the option_text column for enUS"
        );
        assert_eq!(
            gossip_options_sent(&mut fixture, german),
            vec!["Erzähl mir mehr."],
            "the gameobject path reads the deDE override too"
        );
    }

    /// A ghost picking a spirit healer's "Return me to life" is asked to CONFIRM: the healer casts
    /// Spirit Healer Res (17251) on itself on the ghost's behalf, and its dummy effect sends the
    /// ghost `SMSG_SPIRIT_HEALER_CONFIRM` naming the healer. Nothing resurrects until the client
    /// accepts with `CMSG_SPIRIT_HEALER_ACTIVATE`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::OnGossipSelect`
    /// (`GOSSIP_OPTION_SPIRITHEALER` → `CastSpell(pSource, 17251, …, GetObjectGuid())`) and
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 17251`)
    #[tokio::test]
    async fn the_spirit_healer_option_asks_the_ghost_to_confirm() {
        const MENU_ID: u32 = 83;
        /// `UNIT_NPC_FLAG_SPIRITHEALER`.
        const SPIRITHEALER_FLAG: u32 = 0x0000_0020;
        let mut res = crate::spells::SpellTemplate::test_zeroed();
        res.id = 17_251;
        // SPELL_EFFECT_DUMMY at TARGET_UNIT_CASTER, as Spell.dbc has it.
        res.effect = [3, 0, 0];
        res.implicit_target_a = [1, 0, 0];
        let mut fixture = TestMap::new()
            .with_gossip_menu_options([(
                MENU_ID,
                vec![GossipOption {
                    id: 0,
                    text: LocaleText::new("Return me to life.".to_owned()),
                    option_id: crate::npc::option::SPIRITHEALER,
                    npc_flag: SPIRITHEALER_FLAG,
                    ..GossipOption::default()
                }],
            )])
            .with_spells([res]);
        // A released ghost: health 1 under `PLAYER_FLAGS_GHOST` (0x10).
        let ghost = fixture.spawn_player(|player| {
            player.health = 1;
            player.player_flags |= 0x0000_0010;
        });
        let healer = fixture.spawn_creature(|creature| {
            creature.npc_flags = SPIRITHEALER_FLAG;
            // As the Spirit Healer row (6491) has it: `CREATURE_TYPE_FLAG_VISIBLE_TO_GHOSTS`,
            // faction 35.
            creature.type_flags = 0x0000_0002;
            creature.faction = 35;
        });
        prepare_gossip(fixture.map(), ghost, healer, MENU_ID, false);
        let _ = fixture.drain_packets(ghost);

        // Act
        super::gossip_select(fixture.map(), ghost, healer, 0);

        // Assert
        let confirms: Vec<Vec<u8>> = fixture
            .drain_packets(ghost)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_SPIRIT_HEALER_CONFIRM =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect();
        assert_eq!(confirms, vec![healer.raw().to_le_bytes().to_vec()]);
        assert!(
            matches!(fixture.map().sim.map.get(ghost), Some(Entity::Player(p)) if p.is_ghost()),
            "nothing resurrects before the accept"
        );
    }

    /// A script's gossip pick must not close the window on its way to the script.
    ///
    /// The engine used to send `SMSG_GOSSIP_COMPLETE` before dispatching, on the theory that it was
    /// standing in for the scripts' `CLOSE_GOSSIP_MENU()`. It was standing in for nothing: upstream's
    /// `HandleGossipSelectOptionOpcode` dispatches to `OnGossipSelect` and never touches the window,
    /// and the scripts that want it closed close it themselves. Doing it centrally broke every
    /// multi-page conversation — Vaelastrasz, Victor Nefarius, Majordomo, Lady Prestor and Krug all
    /// answer a page turn with a fresh `SMSG_GOSSIP_MESSAGE`, so the client received COMPLETE then
    /// MESSAGE on every page where upstream sends only MESSAGE.
    ///
    /// Mutation: restoring `close_gossip(world, player_guid)` to `gossip_select`'s script branch
    /// fails this test and only this test.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp
    /// `WorldSession::HandleGossipSelectOptionOpcode` (:380)
    #[tokio::test]
    async fn a_script_gossip_pick_does_not_close_the_window_on_its_way_to_the_script() {
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let giver = fixture.spawn_creature(|_| {});

        // A script menu is open for this player, with one row routed to (MAIN, INFO_DEF + 1).
        fixture.map().sim.gossip.script.insert(
            player,
            super::ScriptGossipMenu {
                giver,
                routing: vec![(2, 1)],
                db_options: 0,
            },
        );
        let _ = fixture.drain_packets(player);

        // Act: the player picks the row. No script is registered for this creature, so nothing
        // downstream can send anything — whatever the player receives came from the engine.
        super::gossip_select(fixture.map(), player, giver, 0);

        // Assert: the engine sent nothing at all, and above all not a close.
        let sent: Vec<wire::ServerOpcode> = fixture
            .drain_packets(player)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, .. } => Some(opcode),
                _ => None,
            })
            .collect();
        assert!(
            !sent.contains(&wire::opcodes::SMSG_GOSSIP_COMPLETE),
            "the engine must leave the window alone; closing it is the script's own call: {sent:?}"
        );
    }

    /// A composing script sends the creature's database options AND its own rows, in one menu, with
    /// clicks routed to whichever half the index falls in.
    ///
    /// This is upstream's `PrepareGossipMenu` → `ADD_GOSSIP_ITEM` → `SendPreparedGossip`, which
    /// three upstream handlers use (`npc_simone_the_inconspicuous`, `npc_innkeeper`, and the
    /// unregistered `example_escort`). The port had no way to express it: a scripted
    /// `on_gossip_hello` replaced the default menu outright, so the creature's own options vanished
    /// for as long as the script was talking.
    ///
    /// It is asserted with a seeded option rather than against live data on purpose. Simone's menu
    /// 5868 is empty on the shipped database and `npc_innkeeper` is unported, so on today's content
    /// the composition is unobservable — which is exactly why a test that only exercised real data
    /// would pass without the feature existing at all.
    ///
    /// Mutation: dropping the prepared rows from `open_script_gossip`, or removing the
    /// `db_options` offset from either the wire ids or the select dispatch, fails this test.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` /
    /// `Player::SendPreparedGossip`; classic/src/game/Entities/NPCHandler.cpp
    /// `WorldSession::HandleGossipSelectOptionOpcode` reading one index space across both halves
    #[tokio::test]
    async fn a_composing_script_menu_carries_the_database_options_ahead_of_its_own_rows() {
        /// The creature's template menu.
        const MENU_ID: u32 = 5868;
        /// `UNIT_NPC_FLAG_GOSSIP`.
        const GOSSIP_FLAG: u32 = 0x0001;

        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![crate::npc::GossipOption {
                id: 0,
                text: crate::locales::LocaleText::new("I need a ride.".to_owned()),
                option_id: crate::npc::option::GOSSIP,
                npc_flag: GOSSIP_FLAG,
                ..crate::npc::GossipOption::default()
            }],
        )]);
        let player = fixture.spawn_player(|_| {});
        let giver = fixture.spawn_creature(|creature| {
            creature.npc_flags = GOSSIP_FLAG;
            creature.gossip_menu_id = MENU_ID;
        });

        // Act: prepare the DB half, then append a script row — upstream's order.
        {
            let mut ctx = crate::world::ScriptCtx::new(fixture.map(), giver);
            ctx.prepare_gossip_menu(player);
            ctx.send_gossip_menu(
                player,
                0,
                &[crate::scripts::GossipRow::new(0, "Reveal yourself!", 2, 1)],
            );
        }

        // Assert: both halves shipped, database row first, and the wire ids span both. Drained
        // once — `gossip_options_sent` consumes the queue, so the ids come from the same packet.
        let options = fixture
            .drain_packets(player)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } if opcode == wire::SMSG_GOSSIP_MESSAGE => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::GossipMessage { options, .. }) => {
                            Some(options)
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .next_back()
            .expect("a gossip menu was sent");
        assert_eq!(
            options
                .iter()
                .map(|item| item.message.clone())
                .collect::<Vec<_>>(),
            vec!["I need a ride.", "Reveal yourself!"],
            "the database option leads and the script's row follows it"
        );
        // The wire ids span both halves as one index space — the script's row is id 1, not id 0.
        // Renumbering it from zero would make the client's click land on the database row.
        assert_eq!(
            options.iter().map(|item| item.index).collect::<Vec<_>>(),
            vec![0, 1],
            "one index space across both halves"
        );

        // The boundary is recorded, so a click can be routed to the right half.
        let menu = fixture
            .map()
            .sim
            .gossip
            .script
            .get(&player)
            .expect("the script menu is open");
        assert_eq!(
            menu.db_options, 1,
            "one database row sits ahead of the script's"
        );
        assert_eq!(
            menu.routing.len(),
            1,
            "only the script's own row is routed to it"
        );

        // …and the DB half is registered for the normal service dispatch.
        assert!(
            fixture.map().sim.gossip.menus.contains_key(&player),
            "the prepared options are click-dispatchable too"
        );
    }

    /// The boundary decides which half a click reaches: below it the database service path, at or
    /// above it the script. Getting this wrong sends every click to the script, so the creature's
    /// own options stop working the moment a script appends anything to them.
    ///
    /// Mutation: dropping the `db_options` comparison from `gossip_select`'s script test fails this.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp
    /// `WorldSession::HandleGossipSelectOptionOpcode` — one index, one `mGossipMenu`
    #[tokio::test]
    async fn a_click_below_the_boundary_is_a_database_option_not_the_scripts() {
        const MENU_ID: u32 = 5868;
        const GOSSIP_FLAG: u32 = 0x0001;

        let mut fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![crate::npc::GossipOption {
                id: 0,
                text: crate::locales::LocaleText::new("I need a ride.".to_owned()),
                option_id: crate::npc::option::GOSSIP,
                npc_flag: GOSSIP_FLAG,
                ..crate::npc::GossipOption::default()
            }],
        )]);
        let player = fixture.spawn_player(|_| {});
        let giver = fixture.spawn_creature(|creature| {
            creature.npc_flags = GOSSIP_FLAG;
            creature.gossip_menu_id = MENU_ID;
        });
        {
            let mut ctx = crate::world::ScriptCtx::new(fixture.map(), giver);
            ctx.prepare_gossip_menu(player);
            ctx.send_gossip_menu(
                player,
                0,
                &[crate::scripts::GossipRow::new(0, "Reveal yourself!", 2, 1)],
            );
        }

        // Index 0 is the database row: the script menu must survive, because the script was not the
        // one asked. (Its `action_menu_id` is 0, so the DB path itself does nothing visible.)
        super::gossip_select(fixture.map(), player, giver, 0);
        assert!(
            fixture.map().sim.gossip.script.contains_key(&player),
            "a database row must not be routed to the script"
        );

        // Index 1 is the script's own row: that consumes the script menu.
        super::gossip_select(fixture.map(), player, giver, 1);
        assert!(
            !fixture.map().sim.gossip.script.contains_key(&player),
            "the script's own row routes to the script"
        );
    }

    /// The composed menu's index space resolves to the right half at both ends.
    ///
    /// Mutation: dropping the `db_options` subtraction from [`ScriptGossipMenu::route`], or the
    /// boundary comparison from [`ScriptGossipMenu::owns`], fails this test.
    ///
    /// upstream: `PlayerMenu::GossipOptionSender` / `GossipOptionAction`
    #[test]
    fn a_composed_menus_index_space_resolves_to_the_right_half() {
        let menu = super::ScriptGossipMenu {
            giver: ObjectGuid::from_raw(1),
            routing: vec![(2, 7), (2, 8)],
            db_options: 3,
        };

        // The three database rows are not the script's, and route nowhere through it.
        for index in 0..3 {
            assert!(!menu.owns(index), "row {index} is a database option");
            assert_eq!(
                menu.route(index),
                None,
                "row {index} must not reach the script"
            );
        }
        // The script's own rows start after them, and read its routing from slot zero.
        assert!(menu.owns(3));
        assert_eq!(
            menu.route(3),
            Some((2, 7)),
            "the first script row is routing slot 0"
        );
        assert!(menu.owns(4));
        assert_eq!(menu.route(4), Some((2, 8)));
        // Past the end is a client clicking something never sent.
        assert_eq!(menu.route(5), None);

        // With no prepared half the index space is the routing directly.
        let plain = super::ScriptGossipMenu {
            giver: ObjectGuid::from_raw(1),
            routing: vec![(2, 7)],
            db_options: 0,
        };
        assert!(plain.owns(0));
        assert_eq!(plain.route(0), Some((2, 7)));
    }

    /// A dead-end gossip line ("`action_menu_id` < 0") is the "speak to" half of a kill-or-speak
    /// quest objective: reading it credits the creature it was read from. The port closed the
    /// window and stopped there, so a gossip row that should tick a quest objective did nothing.
    ///
    /// A row that OPENS a submenu credits nothing — the conversation is not over — which is what
    /// makes the sign of `action_menu_id` load-bearing rather than decorative.
    ///
    /// Latent on today's content, and measured as such: 201 `gossip_menu_option` rows across 153
    /// menus carry the negative-action shape and 146 creature templates can reach one through the
    /// submenu chain, but ZERO `quest_template` objectives name any of those 146. The live users of
    /// `TalkedToCreature` in 1.12 are the native scripts (Desolace's kodo, the Garments quests),
    /// which now go through the same faithful entry point.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::OnGossipSelect` (:11832) →
    /// `Player::TalkedToCreature` (:13670)
    #[tokio::test]
    async fn a_conversation_ending_gossip_row_credits_the_creature_it_was_read_from() {
        const MENU_ID: u32 = 5868;
        const SUBMENU_ID: i32 = 5869;
        const GOSSIP_FLAG: u32 = 0x0001;
        const CREATURE_ENTRY: u32 = 11_627;
        const QUEST: u32 = 5561;

        let row = |id: u32, action_menu_id: i32| crate::npc::GossipOption {
            id,
            text: crate::locales::LocaleText::new("Tell me your tale.".to_owned()),
            option_id: crate::npc::option::GOSSIP,
            npc_flag: GOSSIP_FLAG,
            action_menu_id,
            ..crate::npc::GossipOption::default()
        };
        // Row 0 ends the conversation, row 1 opens a submenu.
        let mut fixture = TestMap::new().with_gossip_menu_options([
            (MENU_ID, vec![row(0, -1), row(1, SUBMENU_ID)]),
            (SUBMENU_ID.unsigned_abs(), Vec::new()),
        ]);
        let mut quest = crate::quests::QuestTemplate {
            entry: QUEST,
            ..crate::quests::QuestTemplate::default()
        };
        quest.req_creature_or_go[0] = i32::try_from(CREATURE_ENTRY).unwrap_or(0);
        quest.req_creature_count[0] = 1;
        fixture.map().sim.quest_store =
            std::sync::Arc::new(crate::quests::QuestStore::from_templates([quest]));
        let player = fixture.spawn_player(|player| {
            player.quest_log.push(crate::entities::QuestSlot {
                quest: QUEST,
                status: crate::quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let giver = fixture.spawn_creature(|creature| {
            creature.entry = CREATURE_ENTRY;
            creature.npc_flags = GOSSIP_FLAG;
            creature.gossip_menu_id = MENU_ID;
        });
        let credit = |fixture: &mut TestMap| match fixture.map().sim.map.get(player) {
            Some(crate::entities::Entity::Player(player)) => {
                player.quest_log.first().map_or(0, |slot| slot.counts[0])
            }
            _ => 0,
        };

        // Act — the submenu row first: a conversation that continues credits nothing.
        super::prepare_gossip(fixture.map(), player, giver, MENU_ID, true);
        super::gossip_select(fixture.map(), player, giver, 1);
        assert_eq!(
            credit(&mut fixture),
            0,
            "a row that opens a submenu is not a completed conversation"
        );

        // Act — the dead-end row credits the objective.
        super::prepare_gossip(fixture.map(), player, giver, MENU_ID, true);
        super::gossip_select(fixture.map(), player, giver, 0);

        // Assert
        assert_eq!(
            credit(&mut fixture),
            1,
            "the conversation-ending row credits the speak-to objective"
        );
    }

    /// A friendly-faction fixture: the player's race template and the NPC template coincide, so
    /// `can_interact`'s reaction test passes.
    fn friendly_fixture(fixture: TestMap) -> TestMap {
        fixture.with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, 1);
            dbc.push_faction_template(1, 10, 0b01, 0b01, 0);
        })
    }

    /// A gossip pick re-runs the NPC interaction gate, distance included — a cached BANKER row
    /// cannot open the bank from 200 yards.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleGossipSelectOptionOpcode` (:372)
    /// `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_NONE)` → Player.cpp:2414-2453
    /// (`IsWithinDistInMap(unit, INTERACTION_DISTANCE)`)
    #[tokio::test]
    async fn a_gossip_pick_from_far_away_opens_no_service() {
        const MENU_ID: u32 = 4000;
        const BANKER_FLAG: u32 = 0x0001 | 0x0100;
        let fixture = TestMap::new().with_gossip_menu_options([(
            MENU_ID,
            vec![GossipOption {
                id: 0,
                text: LocaleText::new("I would like to check my deposit box.".to_owned()),
                option_id: crate::npc::option::BANKER,
                npc_flag: 0x0100,
                ..GossipOption::default()
            }],
        )]);
        let mut fixture = friendly_fixture(fixture);
        let player = fixture.spawn_player(|player| {
            player.race = 1;
            player.position.x = 4.0;
        });
        let banker = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = BANKER_FLAG;
            creature.gossip_menu_id = MENU_ID;
        });

        super::gossip_hello(fixture.map(), player, banker);
        assert_eq!(
            gossip_options_sent(&mut fixture, player).len(),
            1,
            "precondition: the banker row is offered"
        );
        super::gossip_select(fixture.map(), player, banker, 0);
        assert!(
            fixture
                .sent_opcodes(player)
                .contains(&wire::opcodes::SMSG_SHOW_BANK),
            "precondition: the row opens the bank in range"
        );

        super::gossip_hello(fixture.map(), player, banker);
        let _ = fixture.drain_packets(player);
        if let Some(crate::entities::Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
            p.position.x = 200.0;
        }
        super::gossip_select(fixture.map(), player, banker, 0);
        assert!(
            !fixture
                .sent_opcodes(player)
                .contains(&wire::opcodes::SMSG_SHOW_BANK),
            "a pick from 200 yards must not open the bank"
        );
    }

    /// The gossip hello runs the full `GetNPCIfCanInteractWith` gate: an NPC out of reach, or one
    /// that is fighting, opens no window.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleGossipHelloOpcode` (:330) →
    /// Player.cpp `GetNPCIfCanInteractWith` → Relations.cpp `Unit::CanInteractNow` ("We can't
    /// interact with units who are currently fighting")
    #[tokio::test]
    async fn gossip_hello_refuses_a_far_or_fighting_npc() {
        let mut fixture = friendly_fixture(TestMap::new());
        let player = fixture.spawn_player(|player| player.race = 1);
        let near = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = 0x0001;
            creature.position.x = 2.0;
        });
        let far = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = 0x0001;
            creature.position.x = 30.0;
        });
        let mob = fixture.spawn_creature(|creature| creature.position.x = 3.0);

        super::gossip_hello(fixture.map(), player, near);
        assert!(
            fixture
                .sent_opcodes(player)
                .contains(&wire::SMSG_GOSSIP_MESSAGE),
            "precondition: a near, idle NPC answers"
        );
        super::gossip_hello(fixture.map(), player, far);
        assert!(
            fixture.sent_opcodes(player).is_empty(),
            "an NPC 30 yards away opens no window"
        );
        fixture
            .map()
            .begin_attack(near, mob, tokio::time::Instant::now());
        assert!(
            fixture.map().sim.melee.state.contains_key(&near),
            "precondition: the NPC is fighting"
        );
        let _ = fixture.drain_packets(player);
        super::gossip_hello(fixture.map(), player, near);
        assert!(
            fixture.sent_opcodes(player).is_empty(),
            "an NPC that is fighting opens no window"
        );
    }

    /// `CMSG_QUESTGIVER_HELLO` runs the same gate and hello work as the gossip hello: an NPC out
    /// of reach opens nothing, one in reach stops walking its waypoints for the interaction pause,
    /// and a native script's gossip hello that handles the talk replaces the default menu.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `HandleQuestgiverHelloOpcode` (:90-113)
    #[tokio::test]
    async fn questgiver_hello_gates_pauses_and_asks_the_script() {
        struct Handles;
        impl crate::scripts::CreatureScript for Handles {
            fn on_gossip_hello(
                &mut self,
                _ctx: &mut crate::world::ScriptCtx<'_>,
                _player: ObjectGuid,
            ) -> bool {
                true
            }
        }
        let mut fixture = friendly_fixture(TestMap::new());
        let player = fixture.spawn_player(|player| player.race = 1);
        let near = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = 0x0002;
            creature.position.x = 2.0;
        });
        let far = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = 0x0002;
            creature.position.x = 30.0;
        });
        let scripted = fixture.spawn_creature(|creature| {
            creature.faction = 1;
            creature.npc_flags = 0x0002;
            creature.position.x = 3.0;
        });
        fixture
            .map()
            .sim
            .scripts
            .creatures
            .insert(scripted, Box::new(Handles));

        crate::world::questgiver_ops::questgiver_hello(fixture.map(), player, far);
        assert!(
            fixture.sent_opcodes(player).is_empty(),
            "a questgiver 30 yards away opens no window"
        );
        assert!(!fixture.map().sim.escort.paused_until.contains_key(&far));

        crate::world::questgiver_ops::questgiver_hello(fixture.map(), player, near);
        assert!(
            fixture
                .sent_opcodes(player)
                .contains(&wire::SMSG_GOSSIP_MESSAGE),
            "precondition: a near questgiver answers"
        );
        assert!(
            fixture.map().sim.escort.paused_until.contains_key(&near),
            "the questgiver pauses its waypoints"
        );

        crate::world::questgiver_ops::questgiver_hello(fixture.map(), player, scripted);
        assert!(
            fixture.sent_opcodes(player).is_empty(),
            "the script's gossip hello handled the talk"
        );
    }

    /// The `gossip_menu` row that supplies the window text also starts its `script_id` from
    /// `dbscripts_on_gossip` — the Darrowshire Spirit (11064, menu 3141) gives quest 5211's kill
    /// credit this way.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetGossipTextId(menuId, pSource)`
    /// (:11974-12003) — `ScriptsStart(SCRIPT_TYPE_GOSSIP, scriptId, this, pSource, ...)`
    #[tokio::test]
    async fn the_menu_text_row_starts_its_gossip_script() {
        const MENU_ID: u32 = 3141;
        const SPIRIT: u32 = 11_064;
        const QUEST: u32 = 5211;
        const KILL_CREDIT: u32 = 8;

        let mut fixture = friendly_fixture(TestMap::new());
        std::sync::Arc::get_mut(&mut fixture.map().sim.npc_store)
            .expect("unshared during setup")
            .set_menu_texts([(MENU_ID, 3873, 0, MENU_ID)]);
        // Delayed: only a run still waiting in the schedule makes a second start a duplicate
        // (upstream executes zero-delay steps inside `ScriptsStart` itself).
        let mut step = crate::dbscripts::Step {
            delay: 1_000,
            condition_id: 0,
            speed: 0.0,
            command: KILL_CREDIT,
            datalong: [0; 3],
            buddy_entry: 0,
            search_radius: 0,
            data_flags: 0,
            dataint: [0; 4],
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
        };
        step.datalong[0] = SPIRIT;
        fixture.map().sim.script_store =
            std::sync::Arc::new(crate::dbscripts::ScriptStore::from_steps(
                crate::dbscripts::ScriptKind::Gossip,
                MENU_ID,
                vec![step],
            ));
        let mut quest = crate::quests::QuestTemplate {
            entry: QUEST,
            ..crate::quests::QuestTemplate::default()
        };
        quest.req_creature_or_go[0] = i32::try_from(SPIRIT).expect("fits");
        quest.req_creature_count[0] = 1;
        fixture.map().sim.quest_store =
            std::sync::Arc::new(crate::quests::QuestStore::from_templates([quest]));
        let player = fixture.spawn_player(|player| {
            player.race = 1;
            player.quest_log.push(crate::entities::QuestSlot {
                quest: QUEST,
                status: crate::quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let spirit = fixture.spawn_creature(|creature| {
            creature.entry = SPIRIT;
            creature.faction = 1;
            creature.npc_flags = 0x0001;
            creature.gossip_menu_id = MENU_ID;
        });

        super::gossip_hello(fixture.map(), player, spirit);
        // A second open while the first run is still scheduled starts nothing new:
        // `SCRIPT_EXEC_PARAM_UNIQUE_BY_TARGET`.
        super::gossip_hello(fixture.map(), player, spirit);
        assert_eq!(
            fixture.map().sim.pending_script_steps.len(),
            1,
            "one run per target"
        );
        fixture
            .map()
            .tick_dbscripts(tokio::time::Instant::now() + std::time::Duration::from_secs(2));

        let credit = match fixture.map().sim.map.get(player) {
            Some(crate::entities::Entity::Player(player)) => {
                player.quest_log.first().map_or(0, |slot| slot.counts[0])
            }
            _ => 0,
        };
        assert_eq!(
            credit, 1,
            "the gossip_menu row's script_id ran and credited the spirit"
        );
    }
}
