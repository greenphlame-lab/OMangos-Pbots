//! The plugin-dispatch seam between `world-core` and the WASM host.
//!
//! `world-core` cannot depend on `wasm-host` (the dependency runs the other way — the host shuttles
//! [`MapState`] in and out), so a map task fires plugin events through the [`PluginDispatch`] trait,
//! and the server binary registers a factory that builds the host-side implementation. When no
//! factory is registered — or the plugin layer is off — dispatch is simply absent and the server
//! behaves exactly as it did before the plugin layer existed.

use std::sync::{Arc, OnceLock};

use shared::ObjectGuid;
use sqlx::PgPool;

use crate::config::ServerConfig;
use crate::world::MapState;

/// How a quest's status changed, for [`PluginDispatch::fire_quest_status_changed`]. The host maps
/// this to the WIT `quest-status-change` enum. upstream Eluna: the accept/complete/reward funnels
/// aggregated into one player-facing signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestStatusChange {
    /// The quest was taken into the log.
    Accepted,
    /// The quest's objectives are all met.
    Completed,
    /// The quest was turned in for its reward.
    Rewarded,
}

/// How a duel ended, for [`PluginDispatch::fire_duel_end`]. The host maps this to the WIT
/// `duel-end-type` enum. upstream: `DuelCompleteType` (`DUEL_WON` / `DUEL_FLED` / `DUEL_INTERRUPTED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuelEndType {
    /// A knockout or forfeit decided the winner.
    Won,
    /// A participant fled the duel bounds.
    Fled,
    /// The duel was interrupted before a winner was decided.
    Interrupted,
}

/// The kind of spoken chat line, for [`PluginDispatch::fire_chat`]. The host maps this to the WIT
/// `chat-kind` enum. Mirrors `world`'s `ChatKind` (`CHAT_MSG_SAY` / `_YELL` / `_EMOTE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatKind {
    /// A `/say` line.
    Say,
    /// A `/yell` line.
    Yell,
    /// A text `/emote` line.
    Emote,
}

/// The reason and gate enums the hooks carry, re-exported under the names the WIT contract uses.
///
/// They are **declared** in [`crate::hooks`], outside the `plugins` feature, because core call sites
/// name them unconditionally (`grant_xp` takes an `XpSource` with the plugin layer compiled out).
/// Re-exporting rather than redeclaring keeps one type per WIT enum, so the host maps instead of
/// translating between two parallel definitions that could drift apart.
pub use crate::hooks::{
    AddonChatChannel as AddonChannel, AuctionAction, DeathCause, HonorSource, MoneySource,
    ReputationSource, ResurrectMethod, SkillSource, TradeStage, XpSource,
};

/// Which amount-modifying hooks any of a map's loaded plugins subscribe to.
///
/// Cached on the map's data so a *deep* reward site — `try_skill_up` runs per melee swing — costs one
/// bool load and a branch, instead of the `iter().any()` registration scan behind `handles_*` (which
/// is fine per packet and not fine per swing). Reached from code that has no access to the dispatch
/// object at all, which is the whole point: the site can decide to stay on the plain inline path
/// without asking a plugin anything.
///
/// Empty when no plugin subscribes, which is when the reward paths must behave exactly as they did
/// before the plugin layer existed.
///
/// A bitmask rather than five `bool` fields: it is read on the hottest paths in the server (every
/// melee swing's skill-up check), so one byte and one test beats five bytes and five loads — and
/// `Default` is then literally zero, "nobody is subscribed".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RewardHooks(u8);

impl RewardHooks {
    /// `on-give-xp`.
    const XP: u8 = 1 << 0;
    /// `on-modify-money`.
    const MONEY: u8 = 1 << 1;
    /// `on-modify-skill-gain`.
    const SKILL: u8 = 1 << 2;
    /// `on-modify-reputation`.
    const REPUTATION: u8 = 1 << 3;
    /// `on-modify-honor`.
    const HONOR: u8 = 1 << 4;

    /// Sets (or clears) the bit for one hook, returning the updated mask.
    #[must_use]
    const fn with(self, bit: u8, on: bool) -> Self {
        Self(if on { self.0 | bit } else { self.0 & !bit })
    }

    /// Records whether any plugin implements `on-give-xp`.
    #[must_use]
    pub const fn with_xp(self, on: bool) -> Self {
        self.with(Self::XP, on)
    }

    /// Records whether any plugin implements `on-modify-money`.
    #[must_use]
    pub const fn with_money(self, on: bool) -> Self {
        self.with(Self::MONEY, on)
    }

    /// Records whether any plugin implements `on-modify-skill-gain`.
    #[must_use]
    pub const fn with_skill(self, on: bool) -> Self {
        self.with(Self::SKILL, on)
    }

    /// Records whether any plugin implements `on-modify-reputation`.
    #[must_use]
    pub const fn with_reputation(self, on: bool) -> Self {
        self.with(Self::REPUTATION, on)
    }

    /// Records whether any plugin implements `on-modify-honor`.
    #[must_use]
    pub const fn with_honor(self, on: bool) -> Self {
        self.with(Self::HONOR, on)
    }

    /// Whether a plugin wants to modify experience awards.
    #[must_use]
    pub const fn xp(self) -> bool {
        self.0 & Self::XP != 0
    }

    /// Whether a plugin wants to modify money rewards.
    #[must_use]
    pub const fn money(self) -> bool {
        self.0 & Self::MONEY != 0
    }

    /// Whether a plugin wants to modify skill-up gains.
    #[must_use]
    pub const fn skill(self) -> bool {
        self.0 & Self::SKILL != 0
    }

    /// Whether a plugin wants to modify reputation gains.
    #[must_use]
    pub const fn reputation(self) -> bool {
        self.0 & Self::REPUTATION != 0
    }

    /// Whether a plugin wants to modify honor awards.
    #[must_use]
    pub const fn honor(self) -> bool {
        self.0 & Self::HONOR != 0
    }

    /// Whether no amount-modifying hook is subscribed at all — the common case, and the one where
    /// every reward site stays on its inline path.
    #[must_use]
    pub const fn none(self) -> bool {
        self.0 == 0
    }
}

/// A single map task's loaded plugins. Implemented by `wasm-host` (`MapPlugins`), called by
/// [`run_map`](crate::world). The methods take [`MapState`] by value and return it: the host
/// *shuttles* the map state into a plugin's wasm store for the duration of a guest call, so the map
/// task hands ownership over and reclaims it afterwards (even if a plugin traps).
pub trait PluginDispatch: Send {
    /// Fires `on-player-login` for `player` into every plugin that registered for it.
    fn fire_login(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-logout` for `player` into every plugin that registered for it (still on the map).
    fn fire_logout(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-level-change` for `player` (with the prior `old_level`) into every plugin that
    /// registered for it. The new level is already applied and readable via the player resource.
    fn fire_level_change(&mut self, map: MapState, player: ObjectGuid, old_level: u32) -> MapState;

    /// Fires `on-text-emote` for `player` into every plugin that registered for it.
    fn fire_text_emote(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        text_emote: u32,
        emote: u32,
        target: u64,
    ) -> MapState;

    /// Fires `on-update-zone` for `player` into every plugin that registered for it.
    fn fire_update_zone(&mut self, map: MapState, player: ObjectGuid, new_zone: u32) -> MapState;

    /// Fires `on-kill-creature` for `player` into every plugin that registered for it.
    fn fire_kill_creature(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> MapState;

    /// Fires `on-kill-player` for `player` (the killer) into every plugin that registered for it.
    fn fire_kill_player(&mut self, map: MapState, player: ObjectGuid, killed_guid: u64)
    -> MapState;

    /// Fires `on-killed-by-creature` for `player` (the victim) into every plugin registered for it.
    fn fire_killed_by_creature(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> MapState;

    /// Fires `on-enter-combat` for `player` into every plugin that registered for it.
    fn fire_enter_combat(&mut self, map: MapState, player: ObjectGuid, enemy_guid: u64)
    -> MapState;

    /// Fires `on-leave-combat` for `player` into every plugin that registered for it.
    fn fire_leave_combat(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-resurrect` for `player` into every plugin that registered for it.
    fn fire_resurrect(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-repop` for `player` into every plugin that registered for it.
    fn fire_repop(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-map-player-enter` for `player` into every plugin that registered for it.
    fn fire_map_player_enter(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-map-player-leave` for `player` into every plugin that registered for it. Fired
    /// after the player has left the map, so live accessors return `stale` (the guid is valid).
    fn fire_map_player_leave(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-save` for `player` into every plugin that registered for it.
    fn fire_save(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Fires `on-loot-item` for `player` into every plugin that registered for it.
    fn fire_loot_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
        count: u32,
    ) -> MapState;

    /// Fires `on-loot-money` for `player` into every plugin that registered for it.
    fn fire_loot_money(&mut self, map: MapState, player: ObjectGuid, amount: u32) -> MapState;

    /// Fires `on-equip` for `player` into every plugin that registered for it.
    fn fire_equip(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
        bag: u32,
        slot: u32,
    ) -> MapState;

    /// Fires `on-quest-abandon` for `player` into every plugin that registered for it.
    fn fire_quest_abandon(&mut self, map: MapState, player: ObjectGuid, quest: u32) -> MapState;

    /// Fires `on-quest-status-changed` for `player` into every plugin that registered for it.
    fn fire_quest_status_changed(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        quest: u32,
        change: QuestStatusChange,
    ) -> MapState;

    /// Fires `on-duel-request` for `player` (the target) into every plugin that registered for it.
    fn fire_duel_request(&mut self, map: MapState, player: ObjectGuid, challenger: u64)
    -> MapState;

    /// Fires `on-duel-start` for `player` (the initiator) into every plugin that registered for it.
    fn fire_duel_start(&mut self, map: MapState, player: ObjectGuid, opponent: u64) -> MapState;

    /// Fires `on-duel-end` for `player` (the winner) into every plugin that registered for it.
    fn fire_duel_end(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        opponent: u64,
        kind: DuelEndType,
    ) -> MapState;

    /// Fires `on-discover-area` for `player` into every plugin that registered for it.
    fn fire_discover_area(&mut self, map: MapState, player: ObjectGuid, area: u32) -> MapState;

    /// Whether any loaded plugin owns the whisper event (a cheap registration scan, no shuttle).
    fn handles_whisper(&self) -> bool;

    /// Fires `on-whisper` for `player` (the sender) into every plugin that registered for it.
    /// Returns `(map, deliver)`; `deliver` is `false` when a plugin suppressed the whisper.
    fn fire_whisper(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        message: &str,
    ) -> (MapState, bool);

    /// Whether any loaded plugin owns the group-chat event (a cheap registration scan, no shuttle).
    fn handles_group_chat(&self) -> bool;

    /// Fires `on-group-chat` for `player` (the sender). Returns `(map, deliver)`; `deliver` is
    /// `false` when a plugin suppressed the message.
    fn fire_group_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        raid: bool,
        message: &str,
    ) -> (MapState, bool);

    /// Whether any loaded plugin owns the guild-chat event (a cheap registration scan, no shuttle).
    fn handles_guild_chat(&self) -> bool;

    /// Fires `on-guild-chat` for `player` (the sender). Returns `(map, deliver)`; `deliver` is
    /// `false` when a plugin suppressed the message.
    fn fire_guild_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        officer: bool,
        message: &str,
    ) -> (MapState, bool);

    /// Whether any loaded plugin owns the channel-chat event (a cheap registration scan, no shuttle).
    fn handles_channel_chat(&self) -> bool;

    /// Fires `on-channel-chat` for `player` (the sender). Returns `(map, deliver)`; `deliver` is
    /// `false` when a plugin suppressed the message.
    fn fire_channel_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        channel: &str,
        message: &str,
    ) -> (MapState, bool);

    /// Fires `on-first-login` for `player` into every plugin that registered for it.
    fn fire_first_login(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Whether any loaded plugin owns the can-use-item gate (a cheap registration scan, no shuttle).
    fn handles_can_use_item(&self) -> bool;

    /// Fires `on-can-use-item` for `player`. Returns `(map, allow)`; `allow` is `false` when a
    /// plugin blocked the use.
    fn fire_can_use_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
    ) -> (MapState, bool);

    /// Fires `on-reputation-change` for `player` into every plugin that registered for it.
    fn fire_reputation_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        faction: u32,
        standing: i32,
    ) -> MapState;

    /// Fires `on-skill-change` for `player` into every plugin that registered for it.
    fn fire_skill_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        skill: u32,
        value: u32,
    ) -> MapState;

    /// Fires `on-talents-change` for `player` into every plugin that registered for it.
    fn fire_talents_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        spell: u32,
        rank: u32,
    ) -> MapState;

    /// Fires `on-talents-reset` for `player` into every plugin that registered for it.
    fn fire_talents_reset(&mut self, map: MapState, player: ObjectGuid, cost: u32) -> MapState;

    /// Fires `on-money-change` for `player` into every plugin that registered for it.
    fn fire_money_change(&mut self, map: MapState, player: ObjectGuid, amount: u32) -> MapState;

    /// Whether any loaded plugin owns the chat event (a cheap registration scan, no shuttle).
    fn handles_chat(&self) -> bool;

    /// Fires `on-chat` for `player`. Returns `(map, deliver)`; `deliver` is `false` when a plugin
    /// suppressed the chat fan-out.
    fn fire_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        kind: ChatKind,
        message: &str,
    ) -> (MapState, bool);

    /// Fires `on-send-mail` for `player` into every plugin that registered for it.
    fn fire_send_mail(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        money: u32,
    ) -> MapState;

    /// Fires `on-trade-init` for `player` into every plugin that registered for it.
    fn fire_trade_init(&mut self, map: MapState, player: ObjectGuid, partner: u64) -> MapState;

    /// Fires `on-trade-accept` for `player` into every plugin that registered for it.
    fn fire_trade_accept(&mut self, map: MapState, player: ObjectGuid, partner: u64) -> MapState;

    /// Fires `on-creature-death` into every plugin that registered for creature `entry`'s death.
    /// `guid` is the dead creature, `killer` the unit that landed the blow (0 if none).
    fn fire_creature_death(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        killer: u64,
    ) -> MapState;

    /// Fires `on-creature-enter-combat` into every plugin registered for creature `entry`. `guid`
    /// is the creature, `target` the unit it engaged (0 if undetermined).
    fn fire_creature_enter_combat(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        target: u64,
    ) -> MapState;

    /// Fires `on-creature-leave-combat` into every plugin registered for creature `entry`. `guid`
    /// is the creature.
    fn fire_creature_leave_combat(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-spawn` into every plugin registered for creature `entry`. `guid` is the
    /// creature.
    fn fire_creature_spawn(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-reset` into every plugin registered for creature `entry` (the creature
    /// reset its AI, on spawn or on evade). `guid` is the creature.
    fn fire_creature_reset(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-reach-home` into every plugin registered for creature `entry` (the
    /// creature reached home after evading). `guid` is the creature.
    fn fire_creature_reach_home(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-just-summoned` into every plugin registered for the summoner creature
    /// `summoner_entry`. `summon`/`summon_entry` identify the summoned creature.
    fn fire_creature_just_summoned(
        &mut self,
        map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState;

    /// Fires `on-creature-summoned-despawn` into every plugin registered for the summoner creature
    /// `summoner_entry`. `summon`/`summon_entry` identify the despawned summon.
    fn fire_creature_summoned_despawn(
        &mut self,
        map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState;

    /// Fires `on-creature-summoned-died` into every plugin registered for the summoner creature
    /// `summoner_entry`. `summon`/`summon_entry` identify the dead summon.
    fn fire_creature_summoned_died(
        &mut self,
        map: MapState,
        summoner_entry: u32,
        summon: u64,
        summon_entry: u32,
    ) -> MapState;

    /// Fires `on-creature-reach-wp` into every plugin registered for creature `entry` (it reached
    /// waypoint `point`). `guid` is the creature.
    fn fire_creature_reach_wp(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        point: u32,
    ) -> MapState;

    /// Fires `on-creature-receive-emote` into every plugin registered for creature `entry` (it
    /// received text-emote `text_emote` from `player`). `guid` is the creature.
    fn fire_creature_receive_emote(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        text_emote: u32,
    ) -> MapState;

    /// Fires `on-creature-quest-accept` into every plugin registered for questgiver creature
    /// `entry`. `guid` is the questgiver, `player` the accepting player, `quest` the quest id.
    fn fire_creature_quest_accept(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState;

    /// Fires `on-creature-quest-reward` into every plugin registered for questgiver creature
    /// `entry`. `guid` is the questgiver, `player` the player, `quest` the turned-in quest id.
    fn fire_creature_quest_reward(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState;

    /// Fires `on-creature-damage-taken` into every plugin registered for creature `entry`. `guid`
    /// is the creature, `attacker` the dealing unit, `damage` the post-absorb amount.
    fn fire_creature_damage_taken(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        attacker: u64,
        damage: u32,
    ) -> MapState;

    /// Fires `on-creature-corpse-removed` into every plugin registered for creature `entry` (its
    /// corpse left the map). `guid` is the creature.
    fn fire_creature_corpse_removed(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-spell-hit-target` into every plugin registered for the casting creature
    /// `entry`. `guid` is the caster, `target` the struck unit, `spell` the spell id.
    fn fire_creature_spell_hit_target(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        target: u64,
        spell: u32,
    ) -> MapState;

    /// Fires `on-creature-hit-by-spell` into every plugin registered for the victim creature
    /// `entry`. `guid` is the struck creature, `caster` the casting unit, `spell` the spell id.
    fn fire_creature_hit_by_spell(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        caster: u64,
        spell: u32,
    ) -> MapState;

    /// Fires `on-creature-dummy-effect` into every plugin registered for the target creature
    /// `entry`. `guid` is the target, `caster` the casting unit, `spell` the spell id,
    /// `effect_index` the effect slot.
    fn fire_creature_dummy_effect(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        caster: u64,
        spell: u32,
        effect_index: u32,
    ) -> MapState;

    /// Fires `on-creature-summoned` into every plugin registered for creature `entry` (the summon).
    /// `guid` is the summon, `summoner` the unit that summoned it.
    fn fire_creature_summoned(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        summoner: u64,
    ) -> MapState;

    /// Fires `on-creature-dialog-status` into every plugin registered for creature `entry`. `guid`
    /// is the creature, `player` the querying player, `status` the computed status byte.
    fn fire_creature_dialog_status(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        status: u8,
    ) -> MapState;

    /// Fires `on-creature-remove` into every plugin registered for creature `entry` (removed from
    /// the world while alive). `guid` is the creature.
    fn fire_creature_remove(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-creature-ai-update` into every plugin registered for creature `entry` (a per-tick
    /// update). `guid` is the creature, `diff` the elapsed milliseconds.
    fn fire_creature_ai_update(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        diff: u32,
    ) -> MapState;

    /// The set of creature entries any loaded plugin registered a keyed creature event for. The map
    /// task caches this once at load to gate the hot per-tick `on-creature-ai-update` push so an
    /// unregistered creature costs nothing. Empty when no creature-event plugin is loaded.
    fn creature_event_entries(&self) -> std::collections::HashSet<u32>;

    /// Fires `on-creature-target-died` into every plugin registered for creature `entry`. `guid`
    /// is the creature, `victim` the unit that died.
    fn fire_creature_target_died(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        victim: u64,
    ) -> MapState;

    /// Fires `on-gameobject-use` into every plugin registered for gameobject `entry`. `guid` is the
    /// gameobject, `user` the player using it.
    fn fire_gameobject_use(&mut self, map: MapState, entry: u32, guid: u64, user: u64) -> MapState;

    /// Fires `on-gameobject-spawn` into every plugin registered for gameobject `entry`. `guid` is
    /// the gameobject.
    fn fire_gameobject_spawn(&mut self, map: MapState, entry: u32, guid: u64) -> MapState;

    /// Fires `on-gameobject-quest-accept` into every plugin registered for questgiver gameobject
    /// `entry`. `guid` is the gameobject, `player` the accepting player, `quest` the quest id.
    fn fire_gameobject_quest_accept(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> MapState;

    /// Fires `on-gameobject-dialog-status` into every plugin registered for gameobject `entry`.
    /// `guid` is the gameobject, `player` the querying player, `status` the computed status byte.
    fn fire_gameobject_dialog_status(
        &mut self,
        map: MapState,
        entry: u32,
        guid: u64,
        player: u64,
        status: u8,
    ) -> MapState;

    /// Fires `on-item-use` into every plugin registered for item `entry`. `item` is the item guid,
    /// `user` the player using it.
    fn fire_item_use(&mut self, map: MapState, entry: u32, item: u64, user: u64) -> MapState;

    /// Fires `on-cast-spell` into every plugin registered for `spell`. `caster` is the casting unit.
    fn fire_cast_spell(&mut self, map: MapState, spell: u32, caster: u64) -> MapState;

    /// Fires `on-hit-spell` into every plugin registered for `spell`. `caster` is the casting unit,
    /// `target` the struck unit.
    fn fire_hit_spell(&mut self, map: MapState, spell: u32, caster: u64, target: u64) -> MapState;

    /// Fires `on-aura-application-spell` into every plugin registered for `spell`. `caster` is the
    /// applying unit, `target` the unit gaining the aura.
    fn fire_aura_application_spell(
        &mut self,
        map: MapState,
        spell: u32,
        caster: u64,
        target: u64,
    ) -> MapState;

    /// Fires `on-periodic-tick-spell` into every plugin registered for `spell`. `holder` carries
    /// the aura, `caster` is its caster.
    fn fire_periodic_tick_spell(
        &mut self,
        map: MapState,
        spell: u32,
        holder: u64,
        caster: u64,
    ) -> MapState;

    /// Fires `on-proc-spell` into every plugin registered for `spell`. `proccer` carries the proc
    /// aura, `target` is the counterparty.
    fn fire_proc_spell(&mut self, map: MapState, spell: u32, proccer: u64, target: u64)
    -> MapState;

    /// Fires `on-effect-hit-target-spell` into every plugin registered for `spell`. `caster` is the
    /// caster, `target` the struck unit, `effect_index` the 0-based effect slot applied.
    fn fire_effect_hit_target_spell(
        &mut self,
        map: MapState,
        spell: u32,
        caster: u64,
        target: u64,
        effect_index: u32,
    ) -> MapState;

    /// Fires `on-item-equip` into every plugin registered for item `entry` (equipped). `item` is the
    /// item guid, `player` the wearer, `slot` the equipment slot.
    fn fire_item_equip(
        &mut self,
        map: MapState,
        entry: u32,
        item: u64,
        player: u64,
        slot: u32,
    ) -> MapState;

    /// Fires `on-item-unequip` into every plugin registered for item `entry` (unequipped). `item` is
    /// the item guid, `player` the wearer, `slot` the equipment slot it left.
    fn fire_item_unequip(
        &mut self,
        map: MapState,
        entry: u32,
        item: u64,
        player: u64,
        slot: u32,
    ) -> MapState;

    /// Fires `on-item-expire` into every plugin registered for item `entry` (its duration ran out).
    /// `item` is the item guid, `owner` the holding player.
    fn fire_item_expire(&mut self, map: MapState, entry: u32, item: u64, owner: u64) -> MapState;

    /// Fires `on-item-remove` into every plugin registered for item `entry` (removed from bags).
    /// `item` is the item guid, `owner` the player.
    fn fire_item_remove(&mut self, map: MapState, entry: u32, item: u64, owner: u64) -> MapState;

    /// Fires `on-spell-cast` for `player` into every plugin that registered for it.
    fn fire_spell_cast(&mut self, map: MapState, player: ObjectGuid, spell: u32) -> MapState;

    /// Fires `on-give-xp` for `player`, returning `(map, amount)` — the experience to grant after
    /// every subscribed plugin has chained its change, in load order. A plugin that traps leaves the
    /// running amount untouched.
    fn fire_give_xp(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: XpSource,
    ) -> (MapState, u32);

    /// Fires `on-modify-money` for `player`, returning `(map, amount)` — the copper to pay after the
    /// chain. Only reward sources reach here; see [`MoneySource`].
    fn fire_modify_money(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: MoneySource,
    ) -> (MapState, u32);

    /// Fires `on-modify-skill-gain` for `player`, returning `(map, gain)` — the skill points to apply
    /// after the chain. `0` swallows the skill-up; the caller still clamps to the skill's maximum.
    fn fire_modify_skill_gain(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        skill: u32,
        gain: u32,
        source: SkillSource,
    ) -> (MapState, u32);

    /// Fires `on-modify-reputation` for `player`, returning `(map, delta)` — the standing to apply
    /// after the chain, before spillover. Never fired for [`ReputationSource::Absolute`].
    fn fire_modify_reputation(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        faction: u32,
        delta: i32,
        source: ReputationSource,
    ) -> (MapState, i32);

    /// Fires `on-modify-honor` for `player`, returning `(map, honor)` — the contribution points to
    /// award after the chain.
    fn fire_modify_honor(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        honor: f32,
        source: HonorSource,
    ) -> (MapState, f32);

    /// Which amount-modifying hooks the loaded plugins subscribe to. Read once at load (and on
    /// reload) and cached, so the deep reward sites need not consult the dispatch object per event.
    fn reward_hooks(&self) -> RewardHooks;

    // OMaNGOS plugin ABI (first-party; no CMaNGOS/Eluna counterpart): Eluna has
    // `on_killed_by_creature` and `on_environmental_death` but no single victim-side death edge,
    // and a permadeath ruleset needs exactly one.
    /// Fires `on-death` for `player` into every plugin that registered for it. `killer` is the unit
    /// that landed the blow (`0` when there is none) and `killer_name` its name (empty if unknown).
    fn fire_death(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        killer: u64,
        killer_name: &str,
        cause: DeathCause,
    ) -> MapState;

    // OMaNGOS plugin ABI (first-party; no CMaNGOS/Eluna counterpart): a ruleset plugin has to be
    // able to refuse an action, not only observe it. Eluna's trade/mail/auction events are
    // fire-and-forget and fire after the point of no return.
    /// Whether any loaded plugin gates trades (a cheap registration scan, no shuttle).
    fn handles_can_trade(&self) -> bool;

    /// Fires `on-can-trade` for `player`. Returns `(map, allow)`; `allow` is `false` when a plugin
    /// refused. Callers must fire it for **both** participants — a plugin may refuse on either.
    fn fire_can_trade(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        partner: u64,
        stage: TradeStage,
    ) -> (MapState, bool);

    /// Whether any loaded plugin gates outgoing mail (a cheap registration scan, no shuttle).
    fn handles_can_send_mail(&self) -> bool;

    /// Fires `on-can-send-mail` for `player`, before the send is validated or posted. Returns
    /// `(map, allow)`. `receiver_guid` is `0` when the name resolves to no character.
    fn fire_can_send_mail(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        receiver_guid: u64,
        money: u32,
        item: u32,
    ) -> (MapState, bool);

    /// Whether any loaded plugin gates taking mail attachments (a cheap registration scan).
    fn handles_can_take_mail_item(&self) -> bool;

    /// Fires `on-can-take-mail-item` for `player`. Returns `(map, allow)`; on `false` the attachment
    /// stays in the mailbox.
    fn fire_can_take_mail_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        sender_guid: u64,
        item: u32,
    ) -> (MapState, bool);

    /// Whether any loaded plugin gates the auction house (a cheap registration scan, no shuttle).
    fn handles_can_auction(&self) -> bool;

    /// Fires `on-can-auction` for `player`. Returns `(map, allow)`; `allow` is `false` when a plugin
    /// refused the action.
    fn fire_can_auction(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        action: AuctionAction,
    ) -> (MapState, bool);

    /// Whether any loaded plugin gates resurrection (a cheap registration scan, no shuttle).
    fn handles_can_resurrect(&self) -> bool;

    /// Fires `on-can-resurrect` for `player`. Returns `(map, allow)`; `allow` is `false` when a
    /// plugin refused, leaving the player dead.
    fn fire_can_resurrect(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        method: ResurrectMethod,
    ) -> (MapState, bool);

    /// Whether any loaded plugin consumes inbound addon frames (a cheap registration scan).
    fn handles_addon_message(&self) -> bool;

    /// Fires `on-addon-message` for `player`. Returns `(map, route)`; `route` is `false` when a
    /// plugin consumed the frame and the core should not also route it as chat.
    fn fire_addon_message(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        prefix: &str,
        body: &str,
        channel: AddonChannel,
    ) -> (MapState, bool);

    /// Fires `on-environmental-death` for `player` into every plugin that registered for it.
    fn fire_environmental_death(&mut self, map: MapState, player: ObjectGuid) -> MapState;

    /// Whether any loaded plugin owns the per-tick world-update event (a cheap registration scan).
    fn handles_world_update(&self) -> bool;

    /// Fires `on-world-update` (the map ticked, `diff` ms elapsed) into every plugin registered.
    fn fire_world_update(&mut self, map: MapState, diff: u32) -> MapState;

    /// Fires `on-bg-start` (a battleground match went live) into every plugin registered for it.
    /// `bg_map` is the battleground map id, `instance` the match instance.
    fn fire_bg_start(&mut self, map: MapState, bg_map: u32, instance: u32) -> MapState;

    /// Fires `on-bg-end` (a battleground match ended) into every plugin registered for it. `winner`
    /// is the winning team (0 = Alliance, 1 = Horde).
    fn fire_bg_end(&mut self, map: MapState, bg_map: u32, instance: u32, winner: u8) -> MapState;

    /// Fires `on-weather-change` into every plugin registered for it. `zone`/`weather_type`/`grade`
    /// describe the new weather.
    fn fire_weather_change(
        &mut self,
        map: MapState,
        zone: u32,
        weather_type: u32,
        grade: f32,
    ) -> MapState;

    /// Fires `on-game-event-start` (game `event` activated) into every plugin registered for it.
    fn fire_game_event_start(&mut self, map: MapState, event: u32) -> MapState;

    /// Fires `on-game-event-stop` (game `event` deactivated) into every plugin registered for it.
    fn fire_game_event_stop(&mut self, map: MapState, event: u32) -> MapState;

    /// Fires `on-area-trigger` (`player` entered area-trigger `trigger`) into every plugin.
    fn fire_area_trigger(&mut self, map: MapState, player: u64, trigger: u32) -> MapState;

    /// Whether any loaded plugin owns the map-create server event (a cheap registration scan).
    fn handles_map_create(&self) -> bool;

    /// Fires `on-map-create` (the map task started) into every plugin registered for it.
    fn fire_map_create(&mut self, map: MapState, map_id: u32, instance: u32) -> MapState;

    /// Whether any loaded plugin owns the map-destroy server event (a cheap registration scan).
    fn handles_map_destroy(&self) -> bool;

    /// Fires `on-map-destroy` (the map task is shutting down) into every plugin registered for it.
    fn fire_map_destroy(&mut self, map: MapState, map_id: u32, instance: u32) -> MapState;

    /// Fires `on-gossip-hello` for the creature `entry` (the `source` npc) into the plugin that owns
    /// that creature's gossip. Returns `(map, handled)`; `handled` is `true` when a plugin owned the
    /// gossip (the map then skips the native menu). A no-op returning `false` when no plugin owns
    /// `entry` — the map state is not shuttled in that case.
    fn fire_gossip_hello(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        source: ObjectGuid,
        entry: u32,
    ) -> (MapState, bool);

    /// Fires `on-gossip-select` into the plugin (by `plugin_id`) that opened the menu `player` is
    /// clicking. `source` is the menu owner (the npc, or the player for a self-menu); `sender`/
    /// `action` are the row's routing pair, `code` the typed input for a code box.
    #[expect(
        clippy::too_many_arguments,
        reason = "a faithful gossip-select dispatch signature"
    )]
    fn fire_gossip_select(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        source: ObjectGuid,
        plugin_id: i32,
        sender: u32,
        action: u32,
        code: Option<String>,
    ) -> MapState;

    /// Whether a plugin owns the slash-command `verb` (a cheap registration scan, no shuttle).
    fn handles_command(&self, verb: &str) -> bool;

    /// Fires `on-command` for `verb`/`args` into the plugin that owns the verb. Returns
    /// `(map, suppress)`; `suppress` is `true` when the plugin handled it and the core default
    /// should not run.
    fn fire_command(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        verb: &str,
        args: &str,
    ) -> (MapState, bool);

    /// Fires `on-learn-spell` for `spell` into every plugin that registered for it.
    fn fire_learn_spell(&mut self, map: MapState, player: ObjectGuid, spell: u32) -> MapState;
}

/// Builds the per-map [`PluginDispatch`] for `(map_id, instance_id)`, or `None` when the plugin
/// layer is disabled or has no plugins to load for that map. Registered once by the server binary,
/// which owns the wasm host.
type Factory =
    dyn Fn(u32, u32, &PgPool, &Arc<ServerConfig>) -> Option<Box<dyn PluginDispatch>> + Send + Sync;

static FACTORY: OnceLock<Box<Factory>> = OnceLock::new();

/// Registers the plugin-dispatch factory. Called once at server start (by `wasm-host`, wired from
/// the binary). A later call is ignored with a warning — the host is a process singleton.
pub fn register_dispatch_factory(factory: Box<Factory>) {
    if FACTORY.set(factory).is_err() {
        tracing::warn!("plugin dispatch factory already registered; ignoring the duplicate");
    }
}

/// The dispatch for a map, or `None` if no factory is registered (plugin layer not wired) or the
/// factory declines (layer disabled / no plugins). Called once per map task at startup.
pub(crate) fn dispatch_for(
    map_id: u32,
    instance_id: u32,
    pool: &PgPool,
    config: &Arc<ServerConfig>,
) -> Option<Box<dyn PluginDispatch>> {
    FACTORY
        .get()
        .and_then(|factory| factory(map_id, instance_id, pool, config))
}

/// The sink for **world-scoped** plugin events that originate inside `world-core` but have no map
/// task to shuttle a [`MapState`] through — the auction house resolution runs in the world-registry
/// loop and the auction sell/cancel handlers in a map task, yet all four auction events belong to
/// the one global house. The binary backs this with the WASM world plugin host (the same
/// `WorldPluginHandle` that serves character create/delete); `world-core` only sees the trait, so it
/// stays independent of the host bindings. All methods are fire-and-forget.
pub trait WorldEvents: Send + Sync {
    /// A new auction was listed. `owner` is the seller's guid, `item` the listed item's entry.
    fn auction_added(&self, auction: u32, owner: u64, item: u32, start_bid: u32, buyout: u32);

    /// An auction was cancelled by its owner. `item` is the listed item's entry.
    fn auction_removed(&self, auction: u32, owner: u64, item: u32);

    /// An auction sold (buyout or a winning bid at expiry). `bidder` is the winner, `price` the
    /// winning amount.
    fn auction_successful(&self, auction: u32, owner: u64, bidder: u64, item: u32, price: u32);

    /// An auction expired with no buyer (the item returns to the owner).
    fn auction_expired(&self, auction: u32, owner: u64, item: u32);

    /// A guild was created. `guild` is its id, `leader` the founder, `name` the guild name.
    fn guild_create(&self, guild: u32, leader: u64, name: String);

    /// A player joined a guild. `guild` is the guild id, `player` the new member.
    fn guild_add_member(&self, guild: u32, player: u64);

    /// A player left or was removed from a guild. `guild` is the guild id, `player` the member.
    fn guild_remove_member(&self, guild: u32, player: u64);

    /// A guild was disbanded. `guild` is the (now gone) guild id.
    fn guild_disband(&self, guild: u32);

    /// A group (party/raid) was formed. `group` is its id, `leader` the leader.
    fn group_create(&self, group: u32, leader: u64);

    /// A player joined a group. `group` is the group id, `player` the new member.
    fn group_member_add(&self, group: u32, player: u64);

    /// A player left or was removed from a group. `group` is the group id, `player` the member.
    fn group_member_remove(&self, group: u32, player: u64);

    /// A group was disbanded (it dropped below two members). `group` is the (now gone) group id.
    fn group_disband(&self, group: u32);
}

static WORLD_EVENTS: OnceLock<Box<dyn WorldEvents>> = OnceLock::new();

/// Registers the world-event sink. Called once at server start (by `wasm-host`, wired from the
/// binary, backed by the world plugin host). A later call is ignored.
pub fn register_world_events(sink: Box<dyn WorldEvents>) {
    if WORLD_EVENTS.set(sink).is_err() {
        tracing::warn!("world-event sink already registered; ignoring the duplicate");
    }
}

/// The world-event sink, or `None` if none is registered (plugin layer not wired / no world host).
/// `world-core` code fires world-scoped events through this without naming the host.
#[must_use]
pub fn world_events() -> Option<&'static dyn WorldEvents> {
    WORLD_EVENTS.get().map(AsRef::as_ref)
}

#[cfg(test)]
mod reward_hook_tests {
    use super::RewardHooks;

    /// Each accessor reads its own bit and no other — the property a hand-rolled bitmask has to earn,
    /// since a copy-pasted shift would silently make two hooks alias and fire the wrong site.
    #[test]
    fn each_hook_bit_is_independent() {
        // Arrange / Act: the five single-hook masks.
        let masks = [
            ("xp", RewardHooks::default().with_xp(true)),
            ("money", RewardHooks::default().with_money(true)),
            ("skill", RewardHooks::default().with_skill(true)),
            ("reputation", RewardHooks::default().with_reputation(true)),
            ("honor", RewardHooks::default().with_honor(true)),
        ];

        // Assert: exactly one accessor answers for each.
        for (name, mask) in masks {
            let set = [
                mask.xp(),
                mask.money(),
                mask.skill(),
                mask.reputation(),
                mask.honor(),
            ];
            assert_eq!(
                set.iter().filter(|on| **on).count(),
                1,
                "{name} must set exactly one bit, got {set:?}",
            );
            assert!(
                !mask.none(),
                "{name} is subscribed, so `none` must be false"
            );
        }
    }

    /// A default mask is "nobody subscribed", which is what keeps every reward site on its inline
    /// path when no modifier plugin is loaded.
    #[test]
    fn a_default_mask_is_unsubscribed() {
        let mask = RewardHooks::default();
        assert!(mask.none());
        assert!(
            !mask.xp() && !mask.money() && !mask.skill() && !mask.reputation() && !mask.honor()
        );
    }

    /// Setting then clearing a hook returns to unsubscribed — a plugin uninstalled at runtime must
    /// stop deferring rewards, not keep queueing them for nobody.
    #[test]
    fn clearing_a_hook_removes_only_that_bit() {
        // Arrange
        let both = RewardHooks::default().with_xp(true).with_honor(true);

        // Act
        let only_honor = both.with_xp(false);

        // Assert
        assert!(!only_honor.xp(), "the cleared hook is gone");
        assert!(only_honor.honor(), "its neighbour survived");
        assert!(only_honor.with_honor(false).none());
    }
}
