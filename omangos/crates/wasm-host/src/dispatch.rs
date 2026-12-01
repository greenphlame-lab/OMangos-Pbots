//! The map-task dispatch: [`MapPlugins`] implements `world-core`'s
//! [`PluginDispatch`](world_core::plugins::PluginDispatch) by firing world events into each loaded
//! plugin over the `MapState` shuttle, plus [`register_dispatch`], which wires the host into the
//! seam so a map task can reach it without `world-core` depending on this crate.

use std::sync::Arc;

use shared::ObjectGuid;
use sqlx::PgPool;
use world_core::config::ServerConfig;
use world_core::plugins as seam;
use world_core::plugins::PluginDispatch;
use world_core::world::MapState;

use crate::bindings::mangos::scripting::game_types as wit;
use crate::bindings::mangos::scripting::game_types::GossipSource;
use crate::driver::{LoadedPlugin, PluginHost};

/// Builds the [`GossipSource`] a gossip event opened from: the player's self-menu when `source` is
/// the player itself, otherwise the npc by guid.
fn gossip_source(source: ObjectGuid, player: ObjectGuid) -> GossipSource {
    if source == player {
        GossipSource::SelfMenu
    } else {
        GossipSource::Creature(source.raw())
    }
}

// The seam-to-WIT mapping for the hook reason enums. One arm per case in both directions, written out
// rather than transmuted or cast from a discriminant: the WIT case order is an ABI detail a future
// contract edit may change, and a silent renumbering would mislabel every reward's reason.
//
// `seam::` is `world-core`'s side (declared in `world_core::hooks`), `wit::` the generated one.

/// The WIT `xp-source` for a seam [`seam::XpSource`].
fn xp_source(source: seam::XpSource) -> wit::XpSource {
    match source {
        seam::XpSource::Kill => wit::XpSource::Kill,
        seam::XpSource::Quest => wit::XpSource::Quest,
        seam::XpSource::Exploration => wit::XpSource::Exploration,
    }
}

/// The WIT `money-source` for a seam [`seam::MoneySource`].
fn money_source(source: seam::MoneySource) -> wit::MoneySource {
    match source {
        seam::MoneySource::LootCoin => wit::MoneySource::LootCoin,
        seam::MoneySource::QuestReward => wit::MoneySource::QuestReward,
    }
}

/// The WIT `skill-source` for a seam [`seam::SkillSource`].
fn skill_source(source: seam::SkillSource) -> wit::SkillSource {
    match source {
        seam::SkillSource::Crafting => wit::SkillSource::Crafting,
        seam::SkillSource::Gathering => wit::SkillSource::Gathering,
        seam::SkillSource::Weapon => wit::SkillSource::Weapon,
        seam::SkillSource::Defense => wit::SkillSource::Defense,
    }
}

/// The WIT `reputation-source` for a seam [`seam::ReputationSource`], or `None` for an absolute set —
/// which is not a gain and deliberately has no WIT case, so no plugin can scale one.
fn reputation_source(source: seam::ReputationSource) -> Option<wit::ReputationSource> {
    match source {
        seam::ReputationSource::Kill => Some(wit::ReputationSource::Kill),
        seam::ReputationSource::Quest => Some(wit::ReputationSource::Quest),
        seam::ReputationSource::Spell => Some(wit::ReputationSource::Spell),
        seam::ReputationSource::Battleground => Some(wit::ReputationSource::Battleground),
        seam::ReputationSource::Script => Some(wit::ReputationSource::Script),
        seam::ReputationSource::Absolute => None,
    }
}

/// The WIT `honor-source` for a seam [`seam::HonorSource`].
fn honor_source(source: seam::HonorSource) -> wit::HonorSource {
    match source {
        seam::HonorSource::PvpKill => wit::HonorSource::PvpKill,
        seam::HonorSource::DishonorableKill => wit::HonorSource::DishonorableKill,
        seam::HonorSource::Objective => wit::HonorSource::Objective,
    }
}

/// The WIT `death-cause` for a seam [`seam::DeathCause`].
fn death_cause(cause: seam::DeathCause) -> wit::DeathCause {
    match cause {
        seam::DeathCause::Creature => wit::DeathCause::Creature,
        seam::DeathCause::Player => wit::DeathCause::Player,
        seam::DeathCause::Environment => wit::DeathCause::Environment,
        seam::DeathCause::Unknown => wit::DeathCause::Unknown,
    }
}

/// The WIT `trade-stage` for a seam [`seam::TradeStage`].
fn trade_stage(stage: seam::TradeStage) -> wit::TradeStage {
    match stage {
        seam::TradeStage::Initiate => wit::TradeStage::Initiate,
        seam::TradeStage::Accept => wit::TradeStage::Accept,
    }
}

/// The WIT `auction-action` for a seam [`seam::AuctionAction`].
fn auction_action(action: seam::AuctionAction) -> wit::AuctionAction {
    match action {
        seam::AuctionAction::Open => wit::AuctionAction::Open,
        seam::AuctionAction::Sell => wit::AuctionAction::Sell,
        seam::AuctionAction::Bid => wit::AuctionAction::Bid,
        seam::AuctionAction::Cancel => wit::AuctionAction::Cancel,
        seam::AuctionAction::Browse => wit::AuctionAction::Browse,
        seam::AuctionAction::ListOwner => wit::AuctionAction::ListOwner,
        seam::AuctionAction::ListBidder => wit::AuctionAction::ListBidder,
    }
}

/// The WIT `resurrect-method` for a seam [`seam::ResurrectMethod`].
fn resurrect_method(method: seam::ResurrectMethod) -> wit::ResurrectMethod {
    match method {
        seam::ResurrectMethod::ReclaimCorpse => wit::ResurrectMethod::ReclaimCorpse,
        seam::ResurrectMethod::SpiritHealer => wit::ResurrectMethod::SpiritHealer,
        seam::ResurrectMethod::AcceptedOffer => wit::ResurrectMethod::AcceptedOffer,
        seam::ResurrectMethod::SelfRes => wit::ResurrectMethod::SelfRes,
        seam::ResurrectMethod::Battleground => wit::ResurrectMethod::Battleground,
        seam::ResurrectMethod::DungeonEntrance => wit::ResurrectMethod::DungeonEntrance,
        seam::ResurrectMethod::GmRevive => wit::ResurrectMethod::GmRevive,
    }
}

/// The WIT `addon-channel` for a seam [`seam::AddonChannel`].
fn addon_channel(channel: seam::AddonChannel) -> wit::AddonChannel {
    match channel {
        seam::AddonChannel::Whisper => wit::AddonChannel::Whisper,
        seam::AddonChannel::Party => wit::AddonChannel::Party,
        seam::AddonChannel::Raid => wit::AddonChannel::Raid,
        seam::AddonChannel::Guild => wit::AddonChannel::Guild,
    }
}

/// One map task's loaded plugins, behind `world-core`'s [`PluginDispatch`] seam. Owned by a single
/// map task (a wasmtime `Store` is single-owner), so it is loaded per map and never shared.
pub struct MapPlugins {
    plugins: Vec<LoadedPlugin>,
}

impl MapPlugins {
    /// Wraps the plugins loaded for one map.
    #[must_use]
    pub fn new(plugins: Vec<LoadedPlugin>) -> Self {
        Self { plugins }
    }
}

impl PluginDispatch for MapPlugins {
    fn fire_login(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_login() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_player_login",
            );
            // The shuttle moves `map` into the plugin's store for the call and returns it; a guest
            // trap surfaces as `Err` and still hands the map state back intact.
            let (returned, result) = plugin.fire_player_login(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_player_login trapped");
            }
        }
        map
    }

    fn fire_logout(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_logout() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_logout"
            );
            let (returned, result) = plugin.fire_logout(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_logout trapped");
            }
        }
        map
    }

    fn fire_level_change(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        old_level: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_level_change() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                old_level,
                "dispatching on_level_change"
            );
            let (returned, result) = plugin.fire_level_change(map, player, old_level);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_level_change trapped");
            }
        }
        map
    }

    fn fire_text_emote(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        text_emote: u32,
        emote: u32,
        target: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_text_emote() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                text_emote,
                "dispatching on_text_emote"
            );
            let (returned, result) = plugin.fire_text_emote(map, player, text_emote, emote, target);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_text_emote trapped");
            }
        }
        map
    }

    fn fire_update_zone(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        new_zone: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_update_zone() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                new_zone,
                "dispatching on_update_zone"
            );
            let (returned, result) = plugin.fire_update_zone(map, player, new_zone);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_update_zone trapped");
            }
        }
        map
    }

    fn fire_kill_creature(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_kill_creature() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                creature_entry,
                "dispatching on_kill_creature"
            );
            let (returned, result) =
                plugin.fire_kill_creature(map, player, creature_entry, creature_guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_kill_creature trapped");
            }
        }
        map
    }

    fn fire_kill_player(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        killed_guid: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_kill_player() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                killed_guid,
                "dispatching on_kill_player"
            );
            let (returned, result) = plugin.fire_kill_player(map, player, killed_guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_kill_player trapped");
            }
        }
        map
    }

    fn fire_killed_by_creature(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_killed_by_creature() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                creature_entry,
                "dispatching on_killed_by_creature"
            );
            let (returned, result) =
                plugin.fire_killed_by_creature(map, player, creature_entry, creature_guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_killed_by_creature trapped");
            }
        }
        map
    }

    fn fire_enter_combat(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        enemy_guid: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_enter_combat() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_enter_combat"
            );
            let (returned, result) = plugin.fire_enter_combat(map, player, enemy_guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_enter_combat trapped");
            }
        }
        map
    }

    fn fire_leave_combat(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_leave_combat() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_leave_combat"
            );
            let (returned, result) = plugin.fire_leave_combat(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_leave_combat trapped");
            }
        }
        map
    }

    fn fire_resurrect(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_resurrect() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_resurrect"
            );
            let (returned, result) = plugin.fire_resurrect(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_resurrect trapped");
            }
        }
        map
    }

    fn fire_repop(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_repop() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_repop"
            );
            let (returned, result) = plugin.fire_repop(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_repop trapped");
            }
        }
        map
    }

    fn fire_map_player_enter(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_map_player_enter() {
                continue;
            }
            let (returned, result) = plugin.fire_map_player_enter(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_map_player_enter trapped");
            }
        }
        map
    }

    fn fire_map_player_leave(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_map_player_leave() {
                continue;
            }
            let (returned, result) = plugin.fire_map_player_leave(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_map_player_leave trapped");
            }
        }
        map
    }

    fn fire_save(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_save() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_save"
            );
            let (returned, result) = plugin.fire_save(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_save trapped");
            }
        }
        map
    }

    fn fire_loot_item(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        item: u32,
        count: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_loot_item() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                item,
                count,
                "dispatching on_loot_item"
            );
            let (returned, result) = plugin.fire_loot_item(map, player, item, count);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_loot_item trapped");
            }
        }
        map
    }

    fn fire_loot_money(&mut self, mut map: MapState, player: ObjectGuid, amount: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_loot_money() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), amount, "dispatching on_loot_money");
            let (returned, result) = plugin.fire_loot_money(map, player, amount);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_loot_money trapped");
            }
        }
        map
    }

    fn fire_equip(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        item: u32,
        bag: u32,
        slot: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_equip() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), item, slot, "dispatching on_equip");
            let (returned, result) = plugin.fire_equip(map, player, item, bag, slot);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_equip trapped");
            }
        }
        map
    }

    fn fire_quest_abandon(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        quest: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_quest_abandon() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                quest,
                "dispatching on_quest_abandon"
            );
            let (returned, result) = plugin.fire_quest_abandon(map, player, quest);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_quest_abandon trapped");
            }
        }
        map
    }

    fn fire_quest_status_changed(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        quest: u32,
        change: world_core::plugins::QuestStatusChange,
    ) -> MapState {
        use crate::bindings::mangos::scripting::game_types::QuestStatusChange;
        use world_core::plugins::QuestStatusChange as Core;
        let change = match change {
            Core::Accepted => QuestStatusChange::Accepted,
            Core::Completed => QuestStatusChange::Completed,
            Core::Rewarded => QuestStatusChange::Rewarded,
        };
        for plugin in &mut self.plugins {
            if !plugin.handles_quest_status_changed() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                quest,
                "dispatching on_quest_status_changed"
            );
            let (returned, result) = plugin.fire_quest_status_changed(map, player, quest, change);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_quest_status_changed trapped"
                );
            }
        }
        map
    }

    fn fire_duel_request(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        challenger: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_duel_request() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                challenger,
                "dispatching on_duel_request"
            );
            let (returned, result) = plugin.fire_duel_request(map, player, challenger);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_duel_request trapped");
            }
        }
        map
    }

    fn fire_duel_start(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        opponent: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_duel_start() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                opponent,
                "dispatching on_duel_start"
            );
            let (returned, result) = plugin.fire_duel_start(map, player, opponent);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_duel_start trapped");
            }
        }
        map
    }

    fn fire_duel_end(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        opponent: u64,
        kind: world_core::plugins::DuelEndType,
    ) -> MapState {
        use crate::bindings::mangos::scripting::game_types::DuelEndType;
        use world_core::plugins::DuelEndType as Core;
        let kind = match kind {
            Core::Won => DuelEndType::Won,
            Core::Fled => DuelEndType::Fled,
            Core::Interrupted => DuelEndType::Interrupted,
        };
        for plugin in &mut self.plugins {
            if !plugin.handles_duel_end() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), opponent, "dispatching on_duel_end");
            let (returned, result) = plugin.fire_duel_end(map, player, opponent, kind);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_duel_end trapped");
            }
        }
        map
    }

    fn fire_discover_area(&mut self, mut map: MapState, player: ObjectGuid, area: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_discover_area() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), area, "dispatching on_discover_area");
            let (returned, result) = plugin.fire_discover_area(map, player, area);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_discover_area trapped");
            }
        }
        map
    }

    fn handles_whisper(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_whisper)
    }

    fn fire_whisper(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        receiver: &str,
        message: &str,
    ) -> (MapState, bool) {
        // Broadcast with the AND-combinator: any plugin returning `false` suppresses delivery; a
        // trap counts as a suppress (the whisper is not silently delivered past a broken plugin).
        let mut deliver = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_whisper() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), "dispatching on_whisper");
            let (returned, result) = plugin.fire_whisper(map, player, receiver, message);
            map = returned;
            match result {
                Ok(pass_through) => deliver &= pass_through,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_whisper trapped");
                    deliver = false;
                }
            }
        }
        (map, deliver)
    }

    fn handles_group_chat(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_group_chat)
    }

    fn fire_group_chat(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        raid: bool,
        message: &str,
    ) -> (MapState, bool) {
        let mut deliver = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_group_chat() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), raid, "dispatching on_group_chat");
            let (returned, result) = plugin.fire_group_chat(map, player, raid, message);
            map = returned;
            match result {
                Ok(pass_through) => deliver &= pass_through,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_group_chat trapped");
                    deliver = false;
                }
            }
        }
        (map, deliver)
    }

    fn handles_guild_chat(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_guild_chat)
    }

    fn fire_guild_chat(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        officer: bool,
        message: &str,
    ) -> (MapState, bool) {
        let mut deliver = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_guild_chat() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), officer, "dispatching on_guild_chat");
            let (returned, result) = plugin.fire_guild_chat(map, player, officer, message);
            map = returned;
            match result {
                Ok(pass_through) => deliver &= pass_through,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_guild_chat trapped");
                    deliver = false;
                }
            }
        }
        (map, deliver)
    }

    fn handles_channel_chat(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_channel_chat)
    }

    fn fire_channel_chat(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        channel: &str,
        message: &str,
    ) -> (MapState, bool) {
        let mut deliver = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_channel_chat() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                channel,
                "dispatching on_channel_chat"
            );
            let (returned, result) = plugin.fire_channel_chat(map, player, channel, message);
            map = returned;
            match result {
                Ok(pass_through) => deliver &= pass_through,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_channel_chat trapped");
                    deliver = false;
                }
            }
        }
        (map, deliver)
    }

    fn fire_first_login(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_first_login() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_first_login"
            );
            let (returned, result) = plugin.fire_first_login(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_first_login trapped");
            }
        }
        map
    }

    fn handles_can_use_item(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_can_use_item)
    }

    fn fire_can_use_item(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        item: u32,
    ) -> (MapState, bool) {
        // Broadcast gate with the AND-combinator: any plugin returning `false` blocks the use; a
        // trap counts as a block (a broken plugin doesn't silently allow a gated use).
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_use_item() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), item, "dispatching on_can_use_item");
            let (returned, result) = plugin.fire_can_use_item(map, player, item);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_can_use_item trapped");
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn fire_reputation_change(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        faction: u32,
        standing: i32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_reputation_change() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                faction,
                standing,
                "dispatching on_reputation_change"
            );
            let (returned, result) = plugin.fire_reputation_change(map, player, faction, standing);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_reputation_change trapped"
                );
            }
        }
        map
    }

    fn fire_skill_change(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        skill: u32,
        value: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_skill_change() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                skill,
                value,
                "dispatching on_skill_change"
            );
            let (returned, result) = plugin.fire_skill_change(map, player, skill, value);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_skill_change trapped");
            }
        }
        map
    }

    fn fire_talents_change(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        spell: u32,
        rank: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_talents_change() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                spell,
                rank,
                "dispatching on_talents_change"
            );
            let (returned, result) = plugin.fire_talents_change(map, player, spell, rank);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_talents_change trapped");
            }
        }
        map
    }

    fn fire_talents_reset(&mut self, mut map: MapState, player: ObjectGuid, cost: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_talents_reset() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), cost, "dispatching on_talents_reset");
            let (returned, result) = plugin.fire_talents_reset(map, player, cost);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_talents_reset trapped");
            }
        }
        map
    }

    fn fire_money_change(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        amount: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_money_change() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                amount,
                "dispatching on_money_change"
            );
            let (returned, result) = plugin.fire_money_change(map, player, amount);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_money_change trapped");
            }
        }
        map
    }

    fn handles_chat(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_chat)
    }

    fn fire_chat(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        kind: world_core::plugins::ChatKind,
        message: &str,
    ) -> (MapState, bool) {
        use crate::bindings::mangos::scripting::game_types::ChatKind;
        use world_core::plugins::ChatKind as Core;
        let kind = match kind {
            Core::Say => ChatKind::Say,
            Core::Yell => ChatKind::Yell,
            Core::Emote => ChatKind::Emote,
        };
        // Broadcast with the AND-combinator: any plugin returning `false` suppresses the fan-out; a
        // trap counts as a suppress.
        let mut deliver = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_chat() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), "dispatching on_chat");
            let (returned, result) = plugin.fire_chat(map, player, kind, message);
            map = returned;
            match result {
                Ok(pass_through) => deliver &= pass_through,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_chat trapped");
                    deliver = false;
                }
            }
        }
        (map, deliver)
    }

    fn fire_send_mail(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        receiver: &str,
        money: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_send_mail() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), money, "dispatching on_send_mail");
            let (returned, result) = plugin.fire_send_mail(map, player, receiver, money);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_send_mail trapped");
            }
        }
        map
    }

    fn fire_trade_init(&mut self, mut map: MapState, player: ObjectGuid, partner: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_trade_init() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), partner, "dispatching on_trade_init");
            let (returned, result) = plugin.fire_trade_init(map, player, partner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_trade_init trapped");
            }
        }
        map
    }

    fn fire_trade_accept(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        partner: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_trade_accept() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                partner,
                "dispatching on_trade_accept"
            );
            let (returned, result) = plugin.fire_trade_accept(map, player, partner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_trade_accept trapped");
            }
        }
        map
    }

    fn fire_creature_death(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        killer: u64,
    ) -> MapState {
        // Keyed broadcast: only plugins registered for this creature entry's death are called.
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_death(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_creature_death"
            );
            let (returned, result) = plugin.fire_creature_death(map, guid, killer);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_death trapped");
            }
        }
        map
    }

    fn fire_creature_enter_combat(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        target: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_enter_combat(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_creature_enter_combat"
            );
            let (returned, result) = plugin.fire_creature_enter_combat(map, guid, target);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_enter_combat trapped"
                );
            }
        }
        map
    }

    fn fire_creature_leave_combat(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_leave_combat(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_creature_leave_combat"
            );
            let (returned, result) = plugin.fire_creature_leave_combat(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_leave_combat trapped"
                );
            }
        }
        map
    }

    fn fire_creature_spawn(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_spawn(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_creature_spawn"
            );
            let (returned, result) = plugin.fire_creature_spawn(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_spawn trapped");
            }
        }
        map
    }

    fn fire_creature_reset(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_reset(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_reset(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_reset trapped");
            }
        }
        map
    }

    fn fire_creature_reach_home(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_reach_home(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_reach_home(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_reach_home trapped"
                );
            }
        }
        map
    }

    fn fire_creature_just_summoned(
        &mut self,
        mut map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_just_summoned(summoner_entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_just_summoned(map, summon, summon_entry);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_just_summoned trapped"
                );
            }
        }
        map
    }

    fn fire_creature_summoned_despawn(
        &mut self,
        mut map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_summoned_despawn(summoner_entry) {
                continue;
            }
            let (returned, result) =
                plugin.fire_creature_summoned_despawn(map, summon, summon_entry);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_summoned_despawn trapped"
                );
            }
        }
        map
    }

    fn fire_creature_summoned_died(
        &mut self,
        mut map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_summoned_died(summoner_entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_summoned_died(map, summon, summon_entry);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_summoned_died trapped"
                );
            }
        }
        map
    }

    fn fire_creature_reach_wp(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        point: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_reach_wp(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_reach_wp(map, guid, point);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_reach_wp trapped"
                );
            }
        }
        map
    }

    fn fire_creature_receive_emote(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        text_emote: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_receive_emote(entry) {
                continue;
            }
            let (returned, result) =
                plugin.fire_creature_receive_emote(map, guid, player, text_emote);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_receive_emote trapped"
                );
            }
        }
        map
    }

    fn fire_creature_quest_accept(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_quest_accept(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_quest_accept(map, guid, player, quest);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_quest_accept trapped"
                );
            }
        }
        map
    }

    fn fire_creature_quest_reward(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_quest_reward(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_quest_reward(map, guid, player, quest);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_quest_reward trapped"
                );
            }
        }
        map
    }

    fn fire_creature_damage_taken(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        attacker: u64,
        damage: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_damage_taken(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_damage_taken(map, guid, attacker, damage);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_damage_taken trapped"
                );
            }
        }
        map
    }

    fn fire_creature_corpse_removed(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_corpse_removed(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_corpse_removed(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_corpse_removed trapped"
                );
            }
        }
        map
    }

    fn fire_creature_spell_hit_target(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        target: u64,
        spell: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_spell_hit_target(entry) {
                continue;
            }
            let (returned, result) =
                plugin.fire_creature_spell_hit_target(map, guid, target, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_spell_hit_target trapped"
                );
            }
        }
        map
    }

    fn fire_creature_hit_by_spell(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        caster: u64,
        spell: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_hit_by_spell(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_hit_by_spell(map, guid, caster, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_hit_by_spell trapped"
                );
            }
        }
        map
    }

    fn fire_creature_dummy_effect(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        caster: u64,
        spell: u32,
        effect_index: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_dummy_effect(entry) {
                continue;
            }
            let (returned, result) =
                plugin.fire_creature_dummy_effect(map, guid, caster, spell, effect_index);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_dummy_effect trapped"
                );
            }
        }
        map
    }

    fn fire_creature_summoned(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        summoner: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_summoned(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_summoned(map, guid, summoner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_summoned trapped");
            }
        }
        map
    }

    fn fire_creature_dialog_status(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        status: u8,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_dialog_status(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_dialog_status(map, guid, player, status);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_dialog_status trapped"
                );
            }
        }
        map
    }

    fn fire_creature_remove(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_remove(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_remove(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_remove trapped");
            }
        }
        map
    }

    fn fire_creature_ai_update(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        diff: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_ai_update(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_creature_ai_update(map, guid, diff);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_creature_ai_update trapped");
            }
        }
        map
    }

    fn creature_event_entries(&self) -> std::collections::HashSet<u32> {
        self.plugins
            .iter()
            .flat_map(LoadedPlugin::creature_event_entries)
            .collect()
    }

    fn fire_creature_target_died(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        victim: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_target_died(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_creature_target_died"
            );
            let (returned, result) = plugin.fire_creature_target_died(map, guid, victim);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_creature_target_died trapped"
                );
            }
        }
        map
    }

    fn fire_gameobject_use(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        user: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_gameobject_use(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_gameobject_use"
            );
            let (returned, result) = plugin.fire_gameobject_use(map, guid, user);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_gameobject_use trapped");
            }
        }
        map
    }

    fn fire_gameobject_spawn(&mut self, mut map: MapState, entry: u32, guid: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_gameobject_spawn(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                guid,
                "dispatching on_gameobject_spawn"
            );
            let (returned, result) = plugin.fire_gameobject_spawn(map, guid);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_gameobject_spawn trapped");
            }
        }
        map
    }

    fn fire_gameobject_quest_accept(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_gameobject_quest_accept(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_gameobject_quest_accept(map, guid, player, quest);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_gameobject_quest_accept trapped"
                );
            }
        }
        map
    }

    fn fire_gameobject_dialog_status(
        &mut self,
        mut map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        status: u8,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_gameobject_dialog_status(entry) {
                continue;
            }
            let (returned, result) =
                plugin.fire_gameobject_dialog_status(map, guid, player, status);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_gameobject_dialog_status trapped"
                );
            }
        }
        map
    }

    fn fire_item_use(&mut self, mut map: MapState, entry: u32, item: u64, user: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_item_use(entry) {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                entry,
                item,
                "dispatching on_item_use"
            );
            let (returned, result) = plugin.fire_item_use(map, item, user);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_item_use trapped");
            }
        }
        map
    }

    fn fire_cast_spell(&mut self, mut map: MapState, spell: u32, caster: u64) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_cast_spell(spell) {
                continue;
            }
            let (returned, result) = plugin.fire_cast_spell(map, caster, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_cast_spell trapped");
            }
        }
        map
    }

    fn fire_hit_spell(
        &mut self,
        mut map: MapState,
        spell: u32,
        caster: u64,
        target: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_hit_spell(spell) {
                continue;
            }
            let (returned, result) = plugin.fire_hit_spell(map, caster, target, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_hit_spell trapped");
            }
        }
        map
    }

    fn fire_aura_application_spell(
        &mut self,
        mut map: MapState,
        spell: u32,
        caster: u64,
        target: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_aura_application_spell(spell) {
                continue;
            }
            let (returned, result) = plugin.fire_aura_application_spell(map, caster, target, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_aura_application_spell trapped");
            }
        }
        map
    }

    fn fire_periodic_tick_spell(
        &mut self,
        mut map: MapState,
        spell: u32,
        holder: u64,
        caster: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_periodic_tick_spell(spell) {
                continue;
            }
            let (returned, result) = plugin.fire_periodic_tick_spell(map, holder, caster, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_periodic_tick_spell trapped");
            }
        }
        map
    }

    fn fire_proc_spell(
        &mut self,
        mut map: MapState,
        spell: u32,
        proccer: u64,
        target: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_proc_spell(spell) {
                continue;
            }
            let (returned, result) = plugin.fire_proc_spell(map, proccer, target, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_proc_spell trapped");
            }
        }
        map
    }

    fn fire_effect_hit_target_spell(
        &mut self,
        mut map: MapState,
        spell: u32,
        caster: u64,
        target: u64,
        effect_index: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_effect_hit_target_spell(spell) {
                continue;
            }
            let (returned, result) =
                plugin.fire_effect_hit_target_spell(map, caster, target, spell, effect_index);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_effect_hit_target_spell trapped");
            }
        }
        map
    }

    fn fire_item_equip(
        &mut self,
        mut map: MapState,
        entry: u32,
        item: u64,
        player: u64,
        slot: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_item_equip(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_item_equip(map, item, player, slot);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_item_equip trapped");
            }
        }
        map
    }

    fn fire_item_unequip(
        &mut self,
        mut map: MapState,
        entry: u32,
        item: u64,
        player: u64,
        slot: u32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_item_unequip(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_item_unequip(map, item, player, slot);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_item_unequip trapped");
            }
        }
        map
    }

    fn fire_item_expire(
        &mut self,
        mut map: MapState,
        entry: u32,
        item: u64,
        owner: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_item_expire(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_item_expire(map, item, owner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_item_expire trapped");
            }
        }
        map
    }

    fn fire_item_remove(
        &mut self,
        mut map: MapState,
        entry: u32,
        item: u64,
        owner: u64,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_item_remove(entry) {
                continue;
            }
            let (returned, result) = plugin.fire_item_remove(map, item, owner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_item_remove trapped");
            }
        }
        map
    }

    fn fire_spell_cast(&mut self, mut map: MapState, player: ObjectGuid, spell: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_spell_cast() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), spell, "dispatching on_spell_cast");
            let (returned, result) = plugin.fire_spell_cast(map, player, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_spell_cast trapped");
            }
        }
        map
    }

    fn fire_give_xp(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: seam::XpSource,
    ) -> (MapState, u32) {
        // The CHAIN combinator (contrast `fire_can_use_item`'s AND): each subscribed plugin sees the
        // previous plugin's result, in load order, so two plugins that each double an award produce
        // 4x rather than one silently winning. A trap leaves the running amount untouched — an
        // amount has no "deny", and zeroing a player's reward because a plugin is broken would be a
        // worse failure than ignoring the plugin.
        let mut amount = amount;
        let source = xp_source(source);
        for plugin in &mut self.plugins {
            if !plugin.handles_give_xp() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), amount, "dispatching on_give_xp");
            let (returned, result) = plugin.fire_give_xp(map, player, amount, source);
            map = returned;
            match result {
                Ok(next) => amount = next,
                Err(error) => tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_give_xp trapped; the amount is unchanged"
                ),
            }
        }
        (map, amount)
    }

    fn fire_modify_money(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: seam::MoneySource,
    ) -> (MapState, u32) {
        let mut amount = amount;
        let source = money_source(source);
        for plugin in &mut self.plugins {
            if !plugin.handles_modify_money() {
                continue;
            }
            let (returned, result) = plugin.fire_modify_money(map, player, amount, source);
            map = returned;
            match result {
                Ok(next) => amount = next,
                Err(error) => tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_modify_money trapped; the amount is unchanged"
                ),
            }
        }
        (map, amount)
    }

    fn fire_modify_skill_gain(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        skill: u32,
        gain: u32,
        source: seam::SkillSource,
    ) -> (MapState, u32) {
        let mut gain = gain;
        let source = skill_source(source);
        for plugin in &mut self.plugins {
            if !plugin.handles_modify_skill_gain() {
                continue;
            }
            let (returned, result) =
                plugin.fire_modify_skill_gain(map, player, skill, gain, source);
            map = returned;
            match result {
                Ok(next) => gain = next,
                Err(error) => tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_modify_skill_gain trapped; the gain is unchanged"
                ),
            }
        }
        (map, gain)
    }

    fn fire_modify_reputation(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        faction: u32,
        delta: i32,
        source: seam::ReputationSource,
    ) -> (MapState, i32) {
        // An absolute set is not a gain and has no WIT case: skip the chain entirely rather than
        // letting a plugin scale a total the operator asked for exactly.
        let Some(source) = reputation_source(source) else {
            return (map, delta);
        };
        let mut delta = delta;
        for plugin in &mut self.plugins {
            if !plugin.handles_modify_reputation() {
                continue;
            }
            let (returned, result) =
                plugin.fire_modify_reputation(map, player, faction, delta, source);
            map = returned;
            match result {
                Ok(next) => delta = next,
                Err(error) => tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_modify_reputation trapped; the delta is unchanged"
                ),
            }
        }
        (map, delta)
    }

    fn fire_modify_honor(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        honor: f32,
        source: seam::HonorSource,
    ) -> (MapState, f32) {
        let mut honor = honor;
        let source = honor_source(source);
        for plugin in &mut self.plugins {
            if !plugin.handles_modify_honor() {
                continue;
            }
            let (returned, result) = plugin.fire_modify_honor(map, player, honor, source);
            map = returned;
            match result {
                Ok(next) => honor = next,
                Err(error) => tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_modify_honor trapped; the amount is unchanged"
                ),
            }
        }
        (map, honor)
    }

    fn reward_hooks(&self) -> seam::RewardHooks {
        seam::RewardHooks::default()
            .with_xp(self.plugins.iter().any(LoadedPlugin::handles_give_xp))
            .with_money(self.plugins.iter().any(LoadedPlugin::handles_modify_money))
            .with_skill(
                self.plugins
                    .iter()
                    .any(LoadedPlugin::handles_modify_skill_gain),
            )
            .with_reputation(
                self.plugins
                    .iter()
                    .any(LoadedPlugin::handles_modify_reputation),
            )
            .with_honor(self.plugins.iter().any(LoadedPlugin::handles_modify_honor))
    }

    fn fire_death(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        killer: u64,
        killer_name: &str,
        cause: seam::DeathCause,
    ) -> MapState {
        let cause = death_cause(cause);
        for plugin in &mut self.plugins {
            if !plugin.handles_death() {
                continue;
            }
            let (returned, result) = plugin.fire_death(map, player, killer, killer_name, cause);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_death trapped");
            }
        }
        map
    }

    fn handles_can_trade(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_can_trade)
    }

    fn fire_can_trade(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        partner: u64,
        stage: seam::TradeStage,
    ) -> (MapState, bool) {
        let stage = trade_stage(stage);
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_trade() {
                continue;
            }
            let (returned, result) = plugin.fire_can_trade(map, player, partner, stage);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_can_trade trapped");
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn handles_can_send_mail(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_can_send_mail)
    }

    fn fire_can_send_mail(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        receiver: &str,
        receiver_guid: u64,
        money: u32,
        item: u32,
    ) -> (MapState, bool) {
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_send_mail() {
                continue;
            }
            let (returned, result) =
                plugin.fire_can_send_mail(map, player, receiver, receiver_guid, money, item);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_can_send_mail trapped");
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn handles_can_take_mail_item(&self) -> bool {
        self.plugins
            .iter()
            .any(LoadedPlugin::handles_can_take_mail_item)
    }

    fn fire_can_take_mail_item(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        sender_guid: u64,
        item: u32,
    ) -> (MapState, bool) {
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_take_mail_item() {
                continue;
            }
            let (returned, result) = plugin.fire_can_take_mail_item(map, player, sender_guid, item);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(
                        plugin = plugin.name(),
                        %error,
                        "plugin on_can_take_mail_item trapped"
                    );
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn handles_can_auction(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_can_auction)
    }

    fn fire_can_auction(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        action: seam::AuctionAction,
    ) -> (MapState, bool) {
        let action = auction_action(action);
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_auction() {
                continue;
            }
            let (returned, result) = plugin.fire_can_auction(map, player, action);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_can_auction trapped");
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn handles_can_resurrect(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_can_resurrect)
    }

    fn fire_can_resurrect(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        method: seam::ResurrectMethod,
    ) -> (MapState, bool) {
        let method = resurrect_method(method);
        let mut allow = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_can_resurrect() {
                continue;
            }
            let (returned, result) = plugin.fire_can_resurrect(map, player, method);
            map = returned;
            match result {
                Ok(can) => allow &= can,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_can_resurrect trapped");
                    allow = false;
                }
            }
        }
        (map, allow)
    }

    fn handles_addon_message(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_addon_message)
    }

    fn fire_addon_message(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        prefix: &str,
        body: &str,
        channel: seam::AddonChannel,
    ) -> (MapState, bool) {
        let channel = addon_channel(channel);
        // `route` starts true (nobody has consumed it) and any plugin returning `false` consumes the
        // frame — the AND combinator again, but here `false` means "handled", so a trap must NOT
        // consume: a broken plugin swallowing addon traffic would look like a dead protocol.
        let mut route = true;
        for plugin in &mut self.plugins {
            if !plugin.handles_addon_message() {
                continue;
            }
            let (returned, result) = plugin.fire_addon_message(map, player, prefix, body, channel);
            map = returned;
            match result {
                Ok(keep) => route &= keep,
                Err(error) => {
                    tracing::warn!(plugin = plugin.name(), %error, "plugin on_addon_message trapped");
                }
            }
        }
        (map, route)
    }

    fn fire_environmental_death(&mut self, mut map: MapState, player: ObjectGuid) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_environmental_death() {
                continue;
            }
            tracing::debug!(
                plugin = plugin.name(),
                guid = player.raw(),
                "dispatching on_environmental_death"
            );
            let (returned, result) = plugin.fire_environmental_death(map, player);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(
                    plugin = plugin.name(),
                    %error,
                    "plugin on_environmental_death trapped"
                );
            }
        }
        map
    }

    fn handles_world_update(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_world_update)
    }

    fn fire_world_update(&mut self, mut map: MapState, diff: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_world_update() {
                continue;
            }
            // No per-tick log line — this fires every tick; the dispatch itself is the signal.
            let (returned, result) = plugin.fire_world_update(map, diff);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_world_update trapped");
            }
        }
        map
    }

    fn fire_bg_start(&mut self, mut map: MapState, bg_map: u32, instance: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_bg_start() {
                continue;
            }
            let (returned, result) = plugin.fire_bg_start(map, bg_map, instance);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_bg_start trapped");
            }
        }
        map
    }

    fn fire_bg_end(
        &mut self,
        mut map: MapState,
        bg_map: u32,
        instance: u32,
        winner: u8,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_bg_end() {
                continue;
            }
            let (returned, result) = plugin.fire_bg_end(map, bg_map, instance, winner);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_bg_end trapped");
            }
        }
        map
    }

    fn fire_weather_change(
        &mut self,
        mut map: MapState,
        zone: u32,
        weather_type: u32,
        grade: f32,
    ) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_weather_change() {
                continue;
            }
            let (returned, result) = plugin.fire_weather_change(map, zone, weather_type, grade);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_weather_change trapped");
            }
        }
        map
    }

    fn fire_game_event_start(&mut self, mut map: MapState, event: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_game_event_start() {
                continue;
            }
            let (returned, result) = plugin.fire_game_event_start(map, event);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_game_event_start trapped");
            }
        }
        map
    }

    fn fire_game_event_stop(&mut self, mut map: MapState, event: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_game_event_stop() {
                continue;
            }
            let (returned, result) = plugin.fire_game_event_stop(map, event);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_game_event_stop trapped");
            }
        }
        map
    }

    fn fire_area_trigger(&mut self, mut map: MapState, player: u64, trigger: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_area_trigger() {
                continue;
            }
            let (returned, result) = plugin.fire_area_trigger(map, player, trigger);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_area_trigger trapped");
            }
        }
        map
    }

    fn handles_map_create(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_map_create)
    }

    fn fire_map_create(&mut self, mut map: MapState, map_id: u32, instance: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_map_create() {
                continue;
            }
            let (returned, result) = plugin.fire_map_create(map, map_id, instance);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_map_create trapped");
            }
        }
        map
    }

    fn handles_map_destroy(&self) -> bool {
        self.plugins.iter().any(LoadedPlugin::handles_map_destroy)
    }

    fn fire_map_destroy(&mut self, mut map: MapState, map_id: u32, instance: u32) -> MapState {
        for plugin in &mut self.plugins {
            if !plugin.handles_map_destroy() {
                continue;
            }
            let (returned, result) = plugin.fire_map_destroy(map, map_id, instance);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_map_destroy trapped");
            }
        }
        map
    }

    fn fire_gossip_hello(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        source: ObjectGuid,
        entry: u32,
    ) -> (MapState, bool) {
        // Exclusive route: the one plugin that owns this creature's gossip.
        for plugin in &mut self.plugins {
            if !plugin.handles_creature_gossip(entry) {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), entry, "dispatching on_gossip_hello");
            let (returned, result) =
                plugin.fire_gossip_hello(map, player, gossip_source(source, player));
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_gossip_hello trapped");
            }
            return (map, true);
        }
        (map, false)
    }

    fn fire_gossip_select(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        source: ObjectGuid,
        plugin_id: i32,
        sender: u32,
        action: u32,
        code: Option<String>,
    ) -> MapState {
        // Route back to the exact plugin that opened the menu.
        if let Some(plugin) = self
            .plugins
            .iter_mut()
            .find(|plugin| plugin.plugin_id() == plugin_id)
        {
            tracing::debug!(
                plugin = plugin.name(),
                sender,
                action,
                "dispatching on_gossip_select"
            );
            let (returned, result) = plugin.fire_gossip_select(
                map,
                player,
                gossip_source(source, player),
                sender,
                action,
                code.as_deref(),
            );
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_gossip_select trapped");
            }
        }
        map
    }

    fn handles_command(&self, verb: &str) -> bool {
        self.plugins
            .iter()
            .any(|plugin| plugin.handles_command(verb))
    }

    fn fire_command(
        &mut self,
        mut map: MapState,
        player: ObjectGuid,
        verb: &str,
        args: &str,
    ) -> (MapState, bool) {
        for plugin in &mut self.plugins {
            if !plugin.handles_command(verb) {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), verb, "dispatching on_command");
            let (returned, result) = plugin.fire_command(map, player, verb, args);
            map = returned;
            // The guest returns `false` to suppress the core default; a trap counts as handled.
            let suppress = result.map_or(true, |pass_through| !pass_through);
            return (map, suppress);
        }
        (map, false)
    }

    fn fire_learn_spell(&mut self, mut map: MapState, player: ObjectGuid, spell: u32) -> MapState {
        // Broadcast: every subscribed plugin decides what to do with the learned spell.
        for plugin in &mut self.plugins {
            if !plugin.handles_learn_spell() {
                continue;
            }
            tracing::debug!(plugin = plugin.name(), spell, "dispatching on_learn_spell");
            let (returned, result) = plugin.fire_learn_spell(map, player, spell);
            map = returned;
            if let Err(error) = result {
                tracing::warn!(plugin = plugin.name(), %error, "plugin on_learn_spell trapped");
            }
        }
        map
    }
}

/// Wires the WASM plugin layer into `world-core`'s dispatch seam: registers a factory that, per map,
/// loads the enabled plugins from the configured directory and hands back a [`MapPlugins`]. Call
/// once at server start. The factory returns `None` when the layer is disabled or has no plugins, so
/// a map then dispatches nothing.
pub fn register_dispatch(host: Arc<PluginHost>) {
    world_core::plugins::register_dispatch_factory(Box::new(
        move |map_id, _instance_id, pool: &PgPool, config: &Arc<ServerConfig>| match host
            .load_enabled(pool, &config.plugins)
        {
            Ok(plugins) if !plugins.is_empty() => {
                let names: Vec<&str> = plugins.iter().map(LoadedPlugin::name).collect();
                tracing::info!(map_id, ?names, "loaded WASM plugins for map");
                Some(Box::new(MapPlugins::new(plugins)) as Box<dyn PluginDispatch>)
            }
            Ok(_) => {
                tracing::debug!(map_id, "no enabled WASM plugins to load for this map");
                None
            }
            Err(error) => {
                tracing::warn!(%error, "loading plugins for a map failed; no dispatch for it");
                None
            }
        },
    ));
}
