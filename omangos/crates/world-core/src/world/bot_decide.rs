//! Generated (scratchpad/gen_decide.py): the decide-phase `MapAccess` shim.
//!
//! `DecideAccess` reads from a `Sync` [`MapData`] snapshot and **records** every `&mut`
//! command as a [`BotIntent`] instead of applying it, so a bot's behaviour tree can run
//! read-only, in parallel, while the map holds still. [`apply_bot_intent`] replays a recorded
//! intent on the live map afterwards, through the same command methods the inline path uses.
//! A few reads that need `MapState`-only machinery (nav / `los_cache`) are degraded here and
//! re-validated on apply (see `DEGRADED` in the generator; P5 restores real resident LoS).
#![expect(missing_docs, clippy::doc_markdown, clippy::too_many_lines)]

use super::{CityElevatorStep, CrossFinal, CrossStep, Entity, MapData, ObjectGuid};
#[cfg_attr(not(test), expect(clippy::wildcard_imports))]
use crate::bot_host::*;

/// A bot command recorded during the read-only decide phase, replayed on the live map by
/// [`apply_bot_intent`]. One variant per `MapAccess` `&mut` command; reference params are
/// owned (chat strings etc.) so the intent outlives the borrow.
#[derive(Debug, Clone)]
pub enum BotIntent {
    BotDestroyAllEquippedItems {
        guid: u64,
    },
    BotEquipNewItemInSlot {
        guid: u64,
        slot: u8,
        item_id: u32,
        random_property: u32,
    },
    BotInitStatsForLevel {
        guid: u64,
    },
    BotEnchantAllEquipment {
        guid: u64,
    },
    BotSellItem {
        guid: u64,
        item_id: u32,
    },
    BotAuctionPost {
        guid: u64,
        item_id: u32,
        start_bid: u32,
        buyout: u32,
    },
    BotAuctionBuy {
        guid: u64,
        auction_id: u32,
        buyout: u32,
    },
    BotSellGreyItems {
        guid: u64,
    },
    BotVendorSellJunk {
        guid: u64,
    },
    BotBuyFromVendor {
        guid: u64,
        item_id: u32,
        qty: u32,
    },
    BotRepairAll {
        guid: u64,
    },
    BotRepairAllFree {
        guid: u64,
    },
    BotTrainAt {
        guid: u64,
        trainer: u64,
        reserve: u32,
    },
    BotSellMultiplier {
        guid: u64,
    },
    BotOpenLoot {
        guid: u64,
        target: u64,
    },
    BotTakeAllLoot {
        guid: u64,
    },
    BotTakeLootSlot {
        guid: u64,
        slot: u8,
    },
    BotFinishLooting {
        guid: u64,
    },
    BotEmote {
        guid: u64,
        emote: u32,
    },
    BotTextEmote {
        guid: u64,
        text_emote: u32,
    },
    BotWhisper {
        guid: u64,
        target: u64,
        msg: String,
    },
    BotWhisperAddon {
        guid: u64,
        target: u64,
        msg: String,
    },
    BotGroupAddon {
        guid: u64,
        prefix: String,
        msg: String,
    },
    BotSayGeneral {
        guid: u64,
        msg: String,
    },
    BotSayChannel {
        guid: u64,
        channel: String,
        msg: String,
    },
    BotYell {
        guid: u64,
        msg: String,
    },
    BotGuildSay {
        guid: u64,
        msg: String,
    },
    BotSayTrade {
        guid: u64,
        msg: String,
    },
    BotGreetNearbyPlayer {
        guid: u64,
        line: String,
    },
    BotSetStandState {
        guid: u64,
        state: u8,
    },
    BotGroupAcceptInvite {
        guid: u64,
    },
    BotClearRaidBindsOnGroupJoin {
        guid: u64,
    },
    BotGroupInvite {
        guid: u64,
        target: u64,
    },
    BotGroupLeave {
        guid: u64,
    },
    BotGroupSetLeader {
        guid: u64,
        target: u64,
    },
    BotGroupAcceptReadyCheck {
        guid: u64,
    },
    BotGroupStartReadyCheck {
        guid: u64,
    },
    BotGroupSay {
        guid: u64,
        msg: String,
        warning: bool,
    },
    BotGroupSetRaidTarget {
        guid: u64,
        target: u64,
        icon: u8,
    },
    BotPetAttack {
        guid: u64,
        target: u64,
    },
    BotPetCastSpell {
        guid: u64,
        spell_id: u32,
        target: u64,
    },
    BotRevivePet {
        guid: u64,
    },
    BotSummonToPlayer {
        guid: u64,
        requester: u64,
    },
    BotFeedPet {
        guid: u64,
    },
    BotShareQuest {
        guid: u64,
        quest_id: u32,
    },
    BotReleaseSpirit {
        guid: u64,
    },
    BotReclaimCorpse {
        guid: u64,
    },
    BotGhostHearth {
        guid: u64,
    },
    BotAcceptResurrect {
        guid: u64,
    },
    BotResurrectFull {
        guid: u64,
    },
    BotCombatStop {
        guid: u64,
    },
    BotSetPlayerFlag {
        guid: u64,
        flag: u32,
        set: bool,
    },
    BotEquipItem {
        guid: u64,
        item_id: u32,
    },
    BotUnequipItem {
        guid: u64,
        item_id: u32,
    },
    BotDestroyItem {
        guid: u64,
        item_id: u32,
    },
    BotBankDepositItem {
        guid: u64,
        item_id: u32,
    },
    BotBankWithdrawItem {
        guid: u64,
        item_id: u32,
    },
    BotMailTakeAll {
        guid: u64,
    },
    BotMailReturnToSender {
        guid: u64,
    },
    BotMailTakeIndex {
        guid: u64,
        mail_index: u32,
    },
    BotSendMailItem {
        guid: u64,
        receiver: u64,
        item_id: u32,
        money: u32,
    },
    BotAcceptDuel {
        guid: u64,
    },
    BotDeclineDuel {
        guid: u64,
    },
    BotAcceptTrade {
        guid: u64,
    },
    BotTradeAddItem {
        guid: u64,
        item_id: u32,
        count: u32,
    },
    BotInteractNpc {
        guid: u64,
        npc: u64,
    },
    BotGossipHelloEntry {
        guid: u64,
        entry: u32,
    },
    BotUseGameobject {
        guid: u64,
        go: u64,
    },
    BotGatherNode {
        guid: u64,
        go: u64,
    },
    BotUseNearbyQuestObject {
        guid: u64,
        range: f32,
    },
    BotInterruptOwnCast {
        guid: u64,
    },
    BotRebindHomeAtInn {
        guid: u64,
    },
    BotActivateAreaTriggerHere {
        guid: u64,
    },
    BotRevealGatheringNode {
        guid: u64,
    },
    BotClearUnneededAtWar {
        guid: u64,
    },
    BotAutoShoot {
        guid: u64,
        target: u64,
    },
    BotUseEmergencyPotion {
        guid: u64,
        want_mana: bool,
    },
    BotAddAura {
        guid: u64,
        spell: u32,
    },
    BotRemoveAura {
        guid: u64,
        spell: u32,
    },
    BotSetFacing {
        guid: u64,
        angle: f32,
    },
    BotUnlearnSpell {
        guid: u64,
        spell: u32,
    },
    BotSkinCorpse {
        guid: u64,
        corpse: u64,
    },
    BotMountUp {
        guid: u64,
    },
    BotDismount {
        guid: u64,
    },
    BotIsIndoor {
        guid: u64,
    },
    BotUseSpiritHealer {
        guid: u64,
    },
    BotUseMeetingStone {
        guid: u64,
    },
    BotLfgJoin {
        guid: u64,
        area_id: u32,
    },
    BotLfgLeave {
        guid: u64,
    },
    BotJoinGroupOf {
        guid: u64,
        leader: u64,
        convert_to_raid: bool,
    },
    BotRequestGroupNeed {
        need: crate::bot_host::GroupNeed,
    },
    BotMeetingStoneSummon {
        guid: u64,
        summonee: u64,
    },
    BotStartFishing {
        guid: u64,
    },
    BotUpdateFishing {
        guid: u64,
    },
    BotTakeTaxiToward {
        guid: u64,
        dest_map: u32,
        x: f32,
        y: f32,
        z: f32,
    },
    /// Set the core travel executor's destination for `guid`; the map thread plans the route.
    BotSetTravelTarget {
        guid: u64,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
    },
    /// Drop the bot's active core travel job.
    BotClearTravelTarget {
        guid: u64,
    },
    BotAcceptBgInvite {
        guid: u64,
    },
    BotBuyQuestItems {
        guid: u64,
    },
    BotAcceptSummon {
        guid: u64,
    },
    BotJump {
        guid: u64,
    },
    BotMountSpecialAnim {
        guid: u64,
    },
    BotSummonMarkerCreature {
        guid: u64,
        entry: u32,
        x: f32,
        y: f32,
        z: f32,
        o: f32,
        despawn_ms: u32,
        scale: f32,
    },
    BotAutoEquipUpgrades {
        guid: u64,
        /// Host-computed spec-aware stat weight per carried/equipped item entry
        /// (BiS-first; see `playerbot::itempool::bis`). Primary equip-order key.
        scores: Vec<(u32, u64)>,
    },
    BotEquipBetterBags {
        guid: u64,
    },
    BotVoteLootRoll {
        guid: u64,
        corpse: u64,
        slot: u8,
        vote: u8,
    },
    BotCastLootRoll {
        guid: u64,
        vote: u8,
    },
    BotAutoLootRoll {
        guid: u64,
    },
    BotTurnInQuest {
        guid: u64,
        npc: u64,
        quest_id: u32,
    },
    BotQuestAcceptFrom {
        guid: u64,
        npc: u64,
    },
    BotAcceptAllQuests {
        guid: u64,
        npc: u64,
    },
    BotTalkToNearbyQuestNpc {
        guid: u64,
        range: f32,
    },
    BotQuestAbandon {
        guid: u64,
        quest_id: u32,
    },
    BotGuildLeave {
        guid: u64,
    },
    BotAcceptGuildInvite {
        guid: u64,
    },
    BotGuildInvite {
        guid: u64,
        name: String,
    },
    BotGuildPromote {
        guid: u64,
        name: String,
    },
    BotGuildDemote {
        guid: u64,
        name: String,
    },
    BotGuildRemove {
        guid: u64,
        name: String,
    },
    BotGuildSetLeader {
        guid: u64,
        name: String,
    },
    BotAddItemToBags {
        guid: u64,
        item_id: u32,
        count: u32,
    },
    BotSetAmmo {
        guid: u64,
        item_id: u32,
    },
    BotSetSkill {
        guid: u64,
        skill_id: u32,
        value: u32,
        max: u32,
    },
    BotClearSkill {
        guid: u64,
        skill_id: u32,
    },
    BotUpdateSkillsForLevel {
        guid: u64,
    },
    BotLearnSpell {
        guid: u64,
        spell_id: u32,
    },
    BotLearnDefaultSpells {
        guid: u64,
    },
    BotLearnClassLevelSpells {
        guid: u64,
        include_quest_rewards: bool,
    },
    BotLearnClassQuestSpells {
        guid: u64,
    },
    BotResetSpells {
        guid: u64,
    },
    BotResetAllQuests {
        guid: u64,
    },
    BotLearnTradeskillRecipes {
        guid: u64,
    },
    BotLearnAllTrainerRecipes {
        guid: u64,
    },
    BotPetLearnSpell {
        guid: u64,
        spell_id: u32,
    },
    BotPetToggleAutocast {
        guid: u64,
        spell_id: u32,
        enable: bool,
    },
    BotCreateHunterPet {
        guid: u64,
        entry: u32,
    },
    BotPetRefreshStats {
        guid: u64,
    },
    BotPetForceDismiss {
        guid: u64,
    },
    BotSetMoney {
        guid: u64,
        amount: u32,
    },
    BotSetLevelResetXp {
        guid: u64,
        level: u32,
    },
    BotSetReputation {
        guid: u64,
        faction: u32,
        value: i32,
    },
    BotRemoveAllAuras {
        guid: u64,
    },
    BotResetTalents {
        guid: u64,
    },
    BotDestroyInventory {
        guid: u64,
        include_bank: bool,
    },
    BotStoreNewInBestSlots {
        guid: u64,
        item_id: u32,
        count: u32,
    },
    BotSaveToDb {
        guid: u64,
    },
    BotSetTaxiNode {
        guid: u64,
        node: u32,
    },
    BotLearnQuestRewardedSpells {
        guid: u64,
    },
    BotRewardQuestComplete {
        guid: u64,
        quest_id: u32,
    },
    BotUpdateFreeTalentPoints {
        guid: u64,
    },
    BotResetTalentsIfOverBudget {
        guid: u64,
    },
    BotKvSet {
        guid_low: u32,
        event: String,
        value: u32,
        valid_in_s: i32,
    },
    BotPickSpecNo {
        guid: u64,
        incremental: bool,
    },
    FactoryGuildAddMember {
        guid: u64,
        guild_id: u32,
        rank: u32,
    },
    BotCrossContinentTravel {
        guid: u64,
        dest_map: u32,
    },
    BotCityElevatorTravel {
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
    },
    BotUseItem {
        caster: u64,
        item_id: u32,
        target: u64,
    },
    BotUseItemOnEquipped {
        caster: u64,
        item_id: u32,
        hand: u8,
    },
    #[cfg(feature = "playerbots")]
    RefreshCrossMapMasters,
    #[cfg(feature = "playerbots")]
    Configure {
        config: crate::bot_host::BotCoreConfig,
    },
    BotGiveSharedItem {
        giver: u64,
        receiver: u64,
        item_id: u32,
        count: u32,
    },
    #[cfg(feature = "playerbots")]
    BotAcceptTradeAddDiscount {
        guid: u64,
        trader: u64,
        delta: i32,
    },
    BotEnterAreaTrigger {
        guid: u64,
        trigger: u32,
    },
    BotCastSpell {
        caster: u64,
        spell_id: u32,
        target: u64,
    },
    BotCastSpellPos {
        caster: u64,
        spell_id: u32,
        x: f32,
        y: f32,
        z: f32,
    },
    BotAttack {
        caster: u64,
        target: u64,
    },
    BotSelectTarget {
        guid: u64,
        target: u64,
    },
    BotAutoAttack {
        caster: u64,
        enable: bool,
    },
    BotStopAutoRepeat {
        caster: u64,
    },
    BotTaunt {
        caster: u64,
        victim: u64,
    },
    UnitSay {
        guid: u64,
        msg: String,
    },
    MoveTo {
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
    },
    BotMoveAvoidingMobs {
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
        except: u64,
    },
    Follow {
        guid: u64,
        target: u64,
        dist: f32,
        angle: f32,
    },
    Chase {
        guid: u64,
        target: u64,
    },
    StopMoving {
        guid: u64,
    },
    BotTeleport {
        guid: u64,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
    },
}

/// Decide-phase `MapAccess`: reads from a borrowed `Sync` [`MapData`] view, commands push
/// [`BotIntent`]s. Holds only `&MapData`, so a worker pool can run many in parallel behind a
/// scoped barrier while the map thread lends `&self.sim`.
pub struct DecideAccess<'a> {
    md: &'a MapData,
    /// The map's resident nav geometry, lent `Sync` so the nav reads (LoS / flee / safe-point)
    /// run for real off the map thread instead of degrading to optimistic answers.
    los: nav::LosView<'a>,
    /// Commands recorded this decide pass, drained by the caller for [`apply_bot_intent`].
    pub intents: Vec<BotIntent>,
}

impl<'a> DecideAccess<'a> {
    /// Wrap a borrowed sim view + resident-LoS view for a read-only decide pass.
    #[must_use]
    pub fn new(md: &'a MapData, los: nav::LosView<'a>) -> Self {
        Self {
            md,
            los,
            intents: Vec::new(),
        }
    }
}

impl MapAccess for DecideAccess<'_> {
    fn now_ms(&self) -> u64 {
        self.md.now_ms()
    }
    fn unit_position(&self, guid: u64) -> Option<(f32, f32, f32, f32)> {
        self.md.unit_position(guid)
    }
    fn human_player_positions(&self) -> Vec<(f32, f32, f32)> {
        self.md.human_player_positions()
    }
    fn human_player_zone_ids(&self) -> Vec<u32> {
        self.md.human_player_zone_ids()
    }
    fn unit_is_alive(&self, guid: u64) -> bool {
        self.md.unit_is_alive(guid)
    }
    fn unit_state(&self, guid: u64) -> Option<UnitState> {
        self.md.unit_state(guid)
    }
    fn unit_cast(&self, guid: u64) -> Option<(u32, f32)> {
        self.md.unit_cast(guid)
    }
    fn unit_is_channeling(&self, guid: u64) -> bool {
        self.md.unit_is_channeling(guid)
    }
    fn unit_target(&self, guid: u64) -> u64 {
        self.md.unit_target(guid)
    }
    fn unit_name(&self, guid: u64) -> String {
        self.md.unit_name(guid)
    }
    fn unit_in_combat(&self, guid: u64) -> bool {
        self.md.unit_in_combat(guid)
    }
    fn unit_combo_points(&self, guid: u64) -> u8 {
        self.md.unit_combo_points(guid)
    }
    fn unit_aura(&self, guid: u64, spell_id: u32) -> Option<AuraInfo> {
        self.md.unit_aura(guid, spell_id)
    }
    fn unit_auras(&self, guid: u64) -> Vec<AuraInfo> {
        self.md.unit_auras(guid)
    }
    fn find_dispellable_target(
        &self,
        guid: u64,
        dispel_mask: u8,
        spell_range: f32,
        min_aura_duration_ms: u32,
    ) -> Option<(u64, u32)> {
        self.md
            .find_dispellable_target(guid, dispel_mask, spell_range, min_aura_duration_ms)
    }
    fn unit_aura_state_mask(&self, guid: u64) -> u32 {
        self.md.unit_aura_state_mask(guid)
    }
    fn unit_threat_list(&self, guid: u64) -> Vec<(u64, f32)> {
        self.md.unit_threat_list(guid)
    }
    fn unit_threat_from(&self, guid: u64, from: u64) -> f32 {
        self.md.unit_threat_from(guid, from)
    }
    fn bot_attackers(&self, guid: u64) -> Vec<u64> {
        self.md.bot_attackers(guid)
    }
    fn unit_is_fleeing(&self, guid: u64) -> bool {
        self.md.unit_is_fleeing(guid)
    }
    fn unit_on_taxi(&self, guid: u64) -> bool {
        self.md.unit_on_taxi(guid)
    }
    fn unit_is_mounted(&self, guid: u64) -> bool {
        self.md.unit_is_mounted(guid)
    }
    fn map_id(&self) -> u32 {
        self.md.map_id()
    }
    fn instance_id(&self) -> u32 {
        self.md.instance_id()
    }
    fn is_overworld(&self) -> bool {
        self.md.is_overworld()
    }
    fn map_kind_tag(&self) -> crate::bot_host::MapKindTag {
        self.md.map_kind_tag()
    }
    fn map_name_lower(&self) -> String {
        self.md.map_name_lower()
    }
    fn unit_area_id(&self, guid: u64) -> u32 {
        self.md.unit_area_id(guid)
    }
    fn unit_zone_id(&self, guid: u64) -> u32 {
        self.md.unit_zone_id(guid)
    }
    fn unit_area_level(&self, guid: u64) -> i32 {
        self.md.unit_area_level(guid)
    }
    fn zone_and_area_names(&self, guid: u64) -> (String, String) {
        self.md.zone_and_area_names(guid)
    }
    fn area_name_lower(&self, guid: u64) -> String {
        self.md.area_name_lower(guid)
    }
    fn bot_durability_pct(&self, guid: u64) -> u8 {
        self.md.bot_durability_pct(guid)
    }
    fn bot_lowest_item_durability_pct(&self, guid: u64) -> u8 {
        self.md.bot_lowest_item_durability_pct(guid)
    }
    fn bot_bag_space_pct(&self, guid: u64) -> u8 {
        self.md.bot_bag_space_pct(guid)
    }
    fn bot_equip_gear_score(&self, guid: u64) -> u32 {
        self.md.bot_equip_gear_score(guid)
    }
    fn bot_equipped_item_in_slot(&self, guid: u64, slot: u8) -> u32 {
        self.md.bot_equipped_item_in_slot(guid, slot)
    }
    fn bot_equipped_item_broken(&self, guid: u64, slot: u8) -> bool {
        self.md.bot_equipped_item_broken(guid, slot)
    }
    fn bot_item_broken(&self, guid: u64, item_id: u32) -> bool {
        self.md.bot_item_broken(guid, item_id)
    }
    fn bot_item_count_in_bags(&self, guid: u64, item_id: u32) -> u32 {
        self.md.bot_item_count_in_bags(guid, item_id)
    }
    fn bot_has_grey_items(&self, guid: u64) -> bool {
        self.md.bot_has_grey_items(guid)
    }
    fn bot_loot_slots(&self, guid: u64) -> Vec<(u8, u32, u32)> {
        self.md.bot_loot_slots(guid)
    }
    fn bot_in_capital(&self, guid: u64) -> bool {
        self.md.bot_in_capital(guid)
    }
    fn bot_nearest_taxi_node_pos(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.md.bot_nearest_taxi_node_pos(guid)
    }
    fn bot_pet_is_alive(&self, guid: u64) -> bool {
        self.md.bot_pet_is_alive(guid)
    }
    fn bot_pet_handle(&self, guid: u64) -> u64 {
        self.md.bot_pet_handle(guid)
    }
    fn bot_pet_health_pct(&self, guid: u64) -> u8 {
        self.md.bot_pet_health_pct(guid)
    }
    fn bot_corpse_position(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.md.bot_corpse_position(guid)
    }
    fn bot_graveyard_position(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.md.bot_graveyard_position(guid)
    }
    fn bot_weapon_enchanted(&self, guid: u64, slot: u8) -> bool {
        self.md.bot_weapon_enchanted(guid, slot)
    }
    fn bot_nearest_mailbox_in_range(&self, guid: u64, range: f32) -> u64 {
        self.md.bot_nearest_mailbox_in_range(guid, range)
    }
    fn bot_duel_state(&self, guid: u64) -> u8 {
        self.md.bot_duel_state(guid)
    }
    fn bot_duel_opponent(&self, guid: u64) -> u64 {
        self.md.bot_duel_opponent(guid)
    }
    fn bot_nearest_go_by_entry(&self, guid: u64, entry: u32, range: f32) -> u64 {
        self.md.bot_nearest_go_by_entry(guid, entry, range)
    }
    fn bot_gameobject_hazards_by_entry(
        &self,
        guid: u64,
        entry: u32,
        range: f32,
    ) -> Vec<(u64, f32, f32, f32)> {
        self.md.bot_gameobject_hazards_by_entry(guid, entry, range)
    }
    fn bot_quest_log_entries(&self, guid: u64) -> Vec<(u32, bool)> {
        self.md.bot_quest_log_entries(guid)
    }
    fn bot_incomplete_quest_req_items(&self, guid: u64) -> Vec<(u32, u32)> {
        self.md.bot_incomplete_quest_req_items(guid)
    }
    fn is_quest_objective_creature(&self, guid: u64, entry: u32) -> bool {
        self.md.is_quest_objective_creature(guid, entry)
    }
    fn bot_max_repair_cost(&self, guid: u64) -> u32 {
        self.md.bot_max_repair_cost(guid)
    }
    fn bot_repair_bill(&self, guid: u64) -> u32 {
        self.md.bot_repair_bill(guid)
    }
    fn bot_cheapest_repair(&self, guid: u64) -> u32 {
        self.md.bot_cheapest_repair(guid)
    }
    fn bot_spell_gives_skill_up(&self, guid: u64, spell_id: u32) -> bool {
        self.md.bot_spell_gives_skill_up(guid, spell_id)
    }
    fn bot_train_cost(&self, guid: u64, trainer_type: u8) -> u32 {
        self.md.bot_train_cost(guid, trainer_type)
    }
    fn bot_smallest_bag_size(&self, guid: u64) -> u32 {
        self.md.bot_smallest_bag_size(guid)
    }
    fn bot_sell_multiplier_read(&self, guid: u64) -> u32 {
        self.md.bot_sell_multiplier_read(guid)
    }
    fn quest_link(&self, quest_id: u32) -> String {
        self.md.quest_link(quest_id)
    }
    fn bot_random_trade_good_link(&self, seed: u64) -> String {
        self.md.bot_random_trade_good_link(seed)
    }
    fn bot_sell_suggestion(&self, guid: u64, seed: u64) -> Option<(String, String)> {
        self.md.bot_sell_suggestion(guid, seed)
    }
    fn bot_random_item_link(&self, guid: u64, seed: u64) -> String {
        self.md.bot_random_item_link(guid, seed)
    }
    fn bot_is_behind_target(&self, guid: u64, target: u64) -> bool {
        self.md.bot_is_behind_target(guid, target)
    }
    fn bot_is_at_flank_of(&self, guid: u64, target: u64) -> bool {
        self.md.bot_is_at_flank_of(guid, target)
    }
    fn bot_can_attack(&self, guid: u64, target: u64) -> bool {
        self.md.bot_can_attack(guid, target)
    }
    fn bot_is_attackable(&self, guid: u64, target: u64) -> bool {
        self.md.bot_is_attackable(guid, target)
    }
    fn bot_unit_is_cc(&self, guid: u64) -> bool {
        self.md.bot_unit_is_cc(guid)
    }
    fn bot_unit_casting_interruptible(&self, guid: u64) -> bool {
        self.md.bot_unit_casting_interruptible(guid)
    }
    fn bot_unit_casting_positive(&self, guid: u64) -> bool {
        self.md.bot_unit_casting_positive(guid)
    }
    fn bot_unit_bounding_radius(&self, guid: u64) -> f32 {
        self.md.bot_unit_bounding_radius(guid)
    }
    fn bot_cannibalize_corpse_nearby(&self, guid: u64) -> bool {
        self.md.bot_cannibalize_corpse_nearby(guid)
    }
    fn bot_party_member_lacking_item(&self, guid: u64, item_ids: &[u32], range: f32) -> u64 {
        self.md.bot_party_member_lacking_item(guid, item_ids, range)
    }
    fn bot_unit_creature_rank(&self, guid: u64) -> u8 {
        self.md.bot_unit_creature_rank(guid)
    }
    fn bot_unit_pack_mates(&self, guid: u64) -> Vec<u64> {
        self.md.bot_unit_pack_mates(guid)
    }
    fn bot_unit_aggro_reach(&self, guid: u64, unit: u64) -> f32 {
        self.md.bot_unit_aggro_reach(guid, unit)
    }
    fn bot_aggro_units_near(&self, guid: u64, x: f32, y: f32, z: f32, radius: f32) -> Vec<u64> {
        self.md.bot_aggro_units_near(guid, (x, y, z), radius)
    }
    fn bot_under_water(&self, guid: u64) -> bool {
        self.md.bot_under_water(self.los, guid)
    }
    fn bot_safe_spot_near(
        &self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        margin: f32,
    ) -> Option<(f32, f32, f32)> {
        self.md
            .bot_safe_spot_with(guid, (x, y, z), radius, margin, self.los, |center, r| {
                self.los.random_point(center, r)
            })
    }
    fn bot_potion_cooldown_ready(&self, guid: u64) -> bool {
        self.md.bot_potion_cooldown_ready(guid)
    }
    fn bot_reputation_rank(&self, guid: u64, faction: u32) -> u8 {
        self.md.bot_reputation_rank(guid, faction)
    }
    fn bot_pet_happiness(&self, guid: u64) -> u8 {
        self.md.bot_pet_happiness(guid)
    }
    fn bot_npcs_near_with_flag(&self, guid: u64, range: f32, flags: u32) -> Vec<u64> {
        self.md.bot_npcs_near_with_flag(guid, range, flags)
    }
    fn bot_skills(&self, guid: u64) -> Vec<(u32, u32, u32)> {
        self.md.bot_skills(guid)
    }
    fn bot_reputations(&self, guid: u64) -> Vec<(u32, i32, u8)> {
        self.md.bot_reputations(guid)
    }
    fn bot_item_info(&self, entry: u32) -> Option<(String, u8)> {
        self.md.bot_item_info(entry)
    }
    fn bot_resolve_item_by_name(&self, name: &str) -> u32 {
        self.md.bot_resolve_item_by_name(name)
    }
    fn bot_items_in_section(&self, guid: u64, section: u8) -> Vec<BotItemRow> {
        self.md.bot_items_in_section(guid, section)
    }
    fn bot_inventory_version(&self, guid: u64) -> (u64, u32) {
        self.md.bot_inventory_version(guid)
    }
    fn bot_spell_name(&self, spell: u32) -> String {
        self.md.bot_spell_name(spell)
    }
    fn bot_resolve_spell_by_name(&self, name: &str) -> u32 {
        self.md.bot_resolve_spell_by_name(name)
    }
    fn bot_mail_items(&self, guid: u64) -> Vec<(u32, BotItemRow)> {
        self.md.bot_mail_items(guid)
    }
    fn bot_equipped_weapon_subclass(&self, guid: u64, slot: u8) -> u32 {
        self.md.bot_equipped_weapon_subclass(guid, slot)
    }
    fn bot_active_totem_mask(&self, guid: u64) -> u8 {
        self.md.bot_active_totem_mask(guid)
    }
    fn bot_mail_summary(&self, guid: u64) -> (u32, u32, u32, u32) {
        self.md.bot_mail_summary(guid)
    }
    fn bot_find_food_drink(&self, guid: u64, category: u32) -> u32 {
        self.md.bot_find_food_drink(guid, category)
    }
    fn bot_died_to_player(&self, guid: u64) -> bool {
        self.md.bot_died_to_player(guid)
    }
    fn bot_class_trainer_near(&self, guid: u64, range: f32) -> Option<u64> {
        self.md.bot_class_trainer_near(guid, range)
    }
    fn bot_food_drink_count(&self, guid: u64, category: u32) -> u32 {
        self.md.bot_food_drink_count(guid, category)
    }
    fn bot_vendor_food_drink(
        &self,
        guid: u64,
        vendor: u64,
        category: u32,
    ) -> Option<(u32, u32, u32)> {
        self.md.bot_vendor_food_drink(guid, vendor, category)
    }
    fn bot_lootable_corpses_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.md.bot_lootable_corpses_near(guid, range)
    }
    fn bot_gatherables_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.md.bot_gatherables_near(guid, range)
    }
    fn bot_skinnables_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.md.bot_skinnables_near(guid, range)
    }
    fn bot_active_escort_npc(&self, guid: u64) -> u64 {
        self.md.bot_active_escort_npc(guid)
    }
    fn bot_resolve_player_by_name(&self, name: &str) -> u64 {
        self.md.bot_resolve_player_by_name(name)
    }
    fn bot_unit_with_raid_icon(&self, guid: u64, icon: u8) -> u64 {
        self.md.bot_unit_with_raid_icon(guid, icon)
    }
    fn bot_nearest_bg_objective(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)> {
        self.md.bot_nearest_bg_objective(guid, range)
    }
    fn bot_wsg_carry_home(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.md.bot_wsg_carry_home(guid)
    }
    fn bot_bg_valid_nodes(&self, guid: u64, role: u8) -> Vec<(u32, f32, f32, f32)> {
        self.md.bot_bg_valid_nodes(guid, role)
    }
    fn bot_wsg_flag_carrier_target(&self, guid: u64, supporter: bool) -> Option<(f32, f32, f32)> {
        self.md.bot_wsg_flag_carrier_target(guid, supporter)
    }
    fn bot_find_potion_in_bags(&self, guid: u64, category: u8) -> u32 {
        self.md.bot_find_potion_in_bags(guid, category)
    }
    fn bot_buff_items(&self, guid: u64) -> Vec<(u8, u32)> {
        self.md.bot_buff_items(guid)
    }
    fn bot_collectables_near(&self, guid: u64, range: f32) -> Vec<(u64, u32, String, f32)> {
        self.md.bot_collectables_near(guid, range)
    }
    fn bot_pending_roll_count(&self, guid: u64) -> u32 {
        self.md.bot_pending_roll_count(guid)
    }
    fn bot_pending_roll_items(&self, guid: u64) -> Vec<(u64, u8, u32)> {
        self.md.bot_pending_roll_items(guid)
    }
    fn bot_npc_has_available_quest(&self, guid: u64, npc: u64) -> bool {
        self.md.bot_npc_has_available_quest(guid, npc)
    }
    fn bot_npc_can_turn_in_quest(&self, guid: u64, npc: u64, quest_id: u32) -> bool {
        self.md.bot_npc_can_turn_in_quest(guid, npc, quest_id)
    }
    fn bot_nearest_quest_container(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)> {
        self.md.bot_nearest_quest_container(guid, range)
    }
    fn bot_quest_is_grey(&self, guid: u64, quest_id: u32) -> bool {
        self.md.bot_quest_is_grey(guid, quest_id)
    }
    fn bot_is_pvp_flagged(&self, guid: u64) -> bool {
        self.md.bot_is_pvp_flagged(guid)
    }
    fn bot_xp(&self, guid: u64) -> u32 {
        self.md.bot_xp(guid)
    }
    fn bot_honorable_kills(&self, guid: u64) -> u32 {
        self.md.bot_honorable_kills(guid)
    }
    fn bot_pending_guild_invite(&self, guid: u64) -> Option<u32> {
        self.md.bot_pending_guild_invite(guid)
    }
    fn bot_in_battleground(&self) -> bool {
        self.md.bot_in_battleground()
    }
    fn bot_item_max_stack(&self, item_id: u32) -> u32 {
        self.md.bot_item_max_stack(item_id)
    }
    fn bot_equipped_ranged_subclass(&self, guid: u64) -> u32 {
        self.md.bot_equipped_ranged_subclass(guid)
    }
    fn bot_ranged_weapon_broken(&self, guid: u64) -> bool {
        self.md.bot_ranged_weapon_broken(guid)
    }
    fn bot_equipped_bag_item_ids(&self, guid: u64) -> Vec<u32> {
        self.md.bot_equipped_bag_item_ids(guid)
    }
    fn bot_current_ammo_id(&self, guid: u64) -> u32 {
        self.md.bot_current_ammo_id(guid)
    }
    fn bot_pick_potion(&self, level: u32, effect: u32) -> u32 {
        self.md.bot_pick_potion(level, effect)
    }
    fn bot_pick_food(&self, level: u32, category: u32) -> u32 {
        self.md.bot_pick_food(level, category)
    }
    fn bot_pick_ammo(&self, level: u32, ammo_subclass: u32) -> u32 {
        self.md.bot_pick_ammo(level, ammo_subclass)
    }
    fn bot_pick_trade(&self, level: u32) -> u32 {
        self.md.bot_pick_trade(level)
    }
    fn bot_item_prototype_quality(&self, item_id: u32) -> u32 {
        self.md.bot_item_prototype_quality(item_id)
    }
    fn bot_spell_info(&self, spell_id: u32) -> Option<SpellInfo> {
        self.md.bot_spell_info(spell_id)
    }
    fn bot_get_skill_value(&self, guid: u64, skill_id: u32) -> u32 {
        self.md.bot_get_skill_value(guid, skill_id)
    }
    fn bot_has_pet(&self, guid: u64) -> bool {
        self.md.bot_has_pet(guid)
    }
    fn bot_pet_entry(&self, guid: u64) -> u32 {
        self.md.bot_pet_entry(guid)
    }
    fn bot_pet_level(&self, guid: u64) -> u32 {
        self.md.bot_pet_level(guid)
    }
    fn bot_pet_has_spell(&self, guid: u64, spell_id: u32) -> bool {
        self.md.bot_pet_has_spell(guid, spell_id)
    }
    fn bot_pet_family(&self, guid: u64) -> u32 {
        self.md.bot_pet_family(guid)
    }
    fn bot_pet_autocast_candidates(&self, guid: u64) -> Vec<u32> {
        self.md.bot_pet_autocast_candidates(guid)
    }
    fn bot_tameable_creatures(&self, guid: u64) -> Vec<u32> {
        self.md.bot_tameable_creatures(guid)
    }
    fn bot_money(&self, guid: u64) -> u32 {
        self.md.bot_money(guid)
    }
    fn bot_account_id(&self, guid: u64) -> u32 {
        self.md.bot_account_id(guid)
    }
    fn bot_has_skill(&self, guid: u64, skill_id: u32) -> bool {
        self.md.bot_has_skill(guid, skill_id)
    }
    fn bot_spell_ids(&self, guid: u64) -> Vec<u32> {
        self.md.bot_spell_ids(guid)
    }
    fn bot_highest_known_rank(&self, guid: u64, spell: u32) -> u32 {
        self.md.bot_highest_known_rank(guid, spell)
    }
    fn bot_empty_bag_slots(&self, guid: u64) -> u32 {
        self.md.bot_empty_bag_slots(guid)
    }
    fn bot_quest_eligible(&self, guid: u64, quest_id: u32) -> bool {
        self.md.bot_quest_eligible(guid, quest_id)
    }
    fn bot_overworld_taxi_nodes(&self, team: u8) -> Vec<(u32, u32)> {
        self.md.bot_overworld_taxi_nodes(team)
    }
    fn bot_free_talent_points(&self, guid: u64) -> u32 {
        self.md.bot_free_talent_points(guid)
    }
    fn bot_class_talents(&self, guid: u64, spec_no: u8) -> Vec<(u32, [u32; 5])> {
        self.md.bot_class_talents(guid, spec_no)
    }
    fn bot_kv_get(&self, guid_low: u32, event: &str) -> u32 {
        self.md.bot_kv_get(guid_low, event)
    }
    fn bot_get_spec_tab(&self, guid: u64) -> Option<u32> {
        self.md.bot_get_spec_tab(guid)
    }
    fn factory_guild_summary(&self, guild_id: u32) -> Option<(u8, u32, u32, String)> {
        self.md.factory_guild_summary(guild_id)
    }
    fn factory_guild_rank_name(&self, guild_id: u32, rank: u32) -> Option<String> {
        self.md.factory_guild_rank_name(guild_id, rank)
    }
    fn behind_position(&self, target: u64, distance: f32) -> Option<(f32, f32, f32, f32)> {
        self.md.behind_position(target, distance)
    }
    fn spread_position(
        &self,
        center: u64,
        radius: f32,
        idx: u8,
        total: u8,
    ) -> Option<(f32, f32, f32, f32)> {
        self.md.spread_position(center, radius, idx, total)
    }
    fn bot_group_members(&self, guid: u64) -> Vec<u64> {
        self.md.bot_group_members(guid)
    }
    fn bot_group_context(&self, guid: u64) -> Option<crate::bot_host::BotGroupContext> {
        self.md.bot_group_context(guid)
    }
    fn bot_group_size(&self, guid: u64) -> u8 {
        self.md.bot_group_size(guid)
    }
    fn bot_is_raid(&self, guid: u64) -> bool {
        self.md.bot_is_raid(guid)
    }
    fn bot_is_leader(&self, guid: u64) -> bool {
        self.md.bot_is_leader(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_real_player_master(&self, guid: u64) -> Option<u64> {
        self.md.bot_real_player_master(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_group_has_real_player(&self, guid: u64) -> bool {
        // A resident read of group + roster + the online-humans mirror — the same answer the map
        // thread computes, so an off-thread follower is never told its human party is bot-only.
        self.md.bot_group_has_real_player(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_master_location(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        self.md.bot_master_location(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_master_follow_aim(&self, guid: u64) -> Option<(u8, u32, f32, f32, f32)> {
        self.md.bot_master_follow_aim(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_notices(&self, guid: u64, after_seq: u64) -> Vec<(u64, u8, u64, String)> {
        self.md.bot_notices(guid, after_seq)
    }
    #[cfg(feature = "playerbots")]
    fn bot_configure(&mut self, config: crate::bot_host::BotCoreConfig) {
        self.intents.push(BotIntent::Configure { config });
    }
    fn bot_raid_target(&self, guid: u64, icon: u8) -> u64 {
        self.md.bot_raid_target(guid, icon)
    }
    fn bot_subgroup(&self, guid: u64) -> u8 {
        self.md.bot_subgroup(guid)
    }
    fn bot_guild(&self, guid: u64) -> Option<(u32, u32)> {
        self.md.bot_guild(guid)
    }
    fn bot_guild_names(&self, guid: u64) -> Option<(String, String)> {
        self.md.bot_guild_names(guid)
    }
    #[cfg(feature = "playerbots")]
    fn bot_pending_trade_offer(&self, guid: u64) -> Option<(u64, u32, u32, bool)> {
        self.md.bot_pending_trade_offer(guid)
    }
    fn bot_quest_ids(&self, guid: u64) -> Vec<u32> {
        self.md.bot_quest_ids(guid)
    }
    fn injured_friendly_npc_nearby(&self, guid: u64, range: f32) -> bool {
        self.md.injured_friendly_npc_nearby(guid, range)
    }
    fn leave_far_away_facts(&self, guid: u64) -> Option<(bool, bool, u8, u32)> {
        self.md.leave_far_away_facts(guid)
    }
    fn bot_in_battleground_queue(&self, guid: u64) -> bool {
        self.md.bot_in_battleground_queue(guid)
    }
    fn spell_applies_fear(&self, spell_id: u32) -> bool {
        self.md.spell_applies_fear(spell_id)
    }
    fn bot_rooted_party_member(&self, guid: u64) -> u64 {
        self.md.bot_rooted_party_member(guid)
    }
    fn spell_cooldown_ms(&self, caster: u64, spell_id: u32) -> u32 {
        self.md.spell_cooldown_ms(caster, spell_id)
    }
    fn spell_max_range(&self, spell_id: u32) -> f32 {
        self.md.spell_max_range(spell_id)
    }
    fn can_cast(&self, caster: u64, spell_id: u32, target: u64) -> bool {
        self.md.can_cast(caster, spell_id, target, &|from, to| {
            self.has_line_of_sight(from.raw(), to.raw())
        })
    }
    fn spell_gcd_ms(&self, spell_id: u32) -> u32 {
        self.md.spell_gcd_ms(spell_id)
    }
    fn unit_distance(&self, from: u64, to: u64) -> Option<f32> {
        self.md.unit_distance(from, to)
    }
    fn unit_is_moving(&self, guid: u64) -> bool {
        self.md.unit_is_moving(guid)
    }
    fn bot_av_endgame_target(&self, guid: u64, role: u8) -> Option<(f32, f32, f32)> {
        let _ = (guid, role);
        None
    }
    fn can_reach(&self, guid: u64, x: f32, y: f32, z: f32) -> bool {
        let Some(pos) = self.md.unit_position(guid) else {
            return false;
        };
        // A line-of-sight-to-point check, resident-tile nav, fail-open with no mesh (as `can_reach`).
        // `IGNORE_M2` because this stands in for the chase generator's own reachability probe
        // (`ChaseMovementGenerator::CutPath`, which casts with the `IGNORE_M2` define).
        self.los
            .line_of_sight((pos.0, pos.1, pos.2 + 2.0), (x, y, z + 2.0), nav::IGNORE_M2)
    }
    fn safe_position(&self, guid: u64, radius: f32) -> Option<(f32, f32, f32, f32)> {
        let pos = self.md.unit_position(guid)?;
        let (x, y, z) = self.los.random_point((pos.0, pos.1, pos.2), radius)?;
        Some((x, y, z, pos.3))
    }
    fn bot_flee_position(&self, guid: u64, min_dist: f32) -> Option<(f32, f32, f32, f32)> {
        /// Nav points sampled around the bot before scoring — mirrors the live `bot_flee_position`.
        const SAMPLES: usize = 12;
        /// How far to look for the hostiles a flee runs away from.
        const ENEMY_SCAN: f32 = 40.0;
        let origin = self.md.unit_position(guid)?;
        // The hostiles to flee from; with none nearby there is nothing to optimise against.
        let enemies: Vec<(f32, f32)> = self
            .units_near(guid, ENEMY_SCAN, true)
            .into_iter()
            .filter_map(|raw| self.md.unit_position(raw))
            .map(|p| (p.0, p.1))
            .collect();
        if enemies.is_empty() {
            return None;
        }
        // Keep the sampled walkable point maximising summed 2D distance to those hostiles.
        (0..SAMPLES)
            .filter_map(|_| {
                self.los
                    .random_point((origin.0, origin.1, origin.2), min_dist)
            })
            .map(|(x, y, z)| {
                let score: f32 = enemies.iter().map(|&(ex, ey)| (x - ex).hypot(y - ey)).sum();
                (score, x, y, z)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, x, y, z)| (x, y, z, origin.3))
    }
    fn units_near(&self, guid: u64, range: f32, hostile: bool) -> Vec<u64> {
        // Same hostile-scan LoS filter as the live `units_near`, but the raycast runs against the
        // lent resident-tile view over `MapData` positions (the parallel decide has no `self.nav`).
        self.md.units_near_los(guid, range, hostile, &|a, b| {
            let (Some(pa), Some(pb)) = (
                self.md.unit_position(a.raw()),
                self.md.unit_position(b.raw()),
            ) else {
                return false;
            };
            self.los.line_of_sight(
                (pa.0, pa.1, pa.2 + 2.0),
                (pb.0, pb.1, pb.2 + 2.0),
                nav::IGNORE_M2,
            )
        })
    }
    fn has_line_of_sight(&self, from: u64, to: u64) -> bool {
        let (Some(a), Some(b)) = (self.md.unit_position(from), self.md.unit_position(to)) else {
            return false;
        };
        self.los
            .line_of_sight((a.0, a.1, a.2 + 2.0), (b.0, b.1, b.2 + 2.0), nav::IGNORE_M2)
    }
    fn sim_data(&self) -> &MapData {
        self.md
    }
    fn los_view(&self) -> nav::LosView<'_> {
        self.los
    }
    fn bot_destroy_all_equipped_items(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotDestroyAllEquippedItems { guid });
    }
    fn bot_equip_new_item_in_slot(
        &mut self,
        guid: u64,
        slot: u8,
        item_id: u32,
        random_property: u32,
    ) -> bool {
        self.intents.push(BotIntent::BotEquipNewItemInSlot {
            guid,
            slot,
            item_id,
            random_property,
        });
        true
    }
    fn bot_init_stats_for_level(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotInitStatsForLevel { guid });
    }
    fn bot_enchant_all_equipment(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotEnchantAllEquipment { guid });
    }
    fn bot_sell_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents.push(BotIntent::BotSellItem { guid, item_id });
        true
    }
    fn bot_auction_post(&mut self, guid: u64, item_id: u32, start_bid: u32, buyout: u32) -> bool {
        self.intents.push(BotIntent::BotAuctionPost {
            guid,
            item_id,
            start_bid,
            buyout,
        });
        true
    }
    fn bot_auction_buy(&mut self, guid: u64, auction_id: u32, buyout: u32) -> bool {
        if auction_id == 0 || buyout == 0 {
            return false;
        }
        let bot = ObjectGuid::from_raw(guid);
        if self
            .md
            .bot_nearest_npc_with_flag(bot, super::npcflag::AUCTIONEER)
            .is_none()
        {
            return false;
        }
        if !matches!(
            self.md.map.get(bot),
            Some(Entity::Player(player)) if player.money >= buyout
        ) {
            return false;
        }
        self.intents.push(BotIntent::BotAuctionBuy {
            guid,
            auction_id,
            buyout,
        });
        true
    }
    fn bot_sell_grey_items(&mut self, guid: u64) -> u32 {
        self.intents.push(BotIntent::BotSellGreyItems { guid });
        0
    }
    fn bot_vendor_sell_junk(&mut self, guid: u64) -> u32 {
        self.intents.push(BotIntent::BotVendorSellJunk { guid });
        0
    }
    fn bot_buy_from_vendor(&mut self, guid: u64, item_id: u32, qty: u32) -> bool {
        self.intents
            .push(BotIntent::BotBuyFromVendor { guid, item_id, qty });
        true
    }
    fn bot_repair_all(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotRepairAll { guid });
        true
    }
    fn bot_repair_all_free(&mut self, guid: u64) -> usize {
        let count = match self.md.map.get(ObjectGuid::from_raw(guid)) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .filter(|item| {
                    item.max_durability > 0
                        && item.durability < item.max_durability
                        && ((item.bag == crate::inventory::BUILTIN_BAG
                            && item.slot < crate::inventory::BACKPACK_END)
                            || (crate::inventory::FIRST_BAG_SLOT..=crate::inventory::LAST_BAG_SLOT)
                                .contains(&item.bag))
                })
                .count(),
            _ => 0,
        };
        if count > 0 {
            self.intents.push(BotIntent::BotRepairAllFree { guid });
        }
        count
    }
    fn bot_train_at(&mut self, guid: u64, trainer: u64, reserve: u32) -> u32 {
        self.intents.push(BotIntent::BotTrainAt {
            guid,
            trainer,
            reserve,
        });
        0
    }
    fn bot_sell_multiplier(&mut self, guid: u64) -> u32 {
        self.intents.push(BotIntent::BotSellMultiplier { guid });
        0
    }
    fn bot_open_loot(&mut self, guid: u64, target: u64) -> bool {
        self.intents.push(BotIntent::BotOpenLoot { guid, target });
        true
    }
    fn bot_take_all_loot(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotTakeAllLoot { guid });
        true
    }
    fn bot_take_loot_slot(&mut self, guid: u64, slot: u8) -> bool {
        self.intents.push(BotIntent::BotTakeLootSlot { guid, slot });
        true
    }
    fn bot_finish_looting(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotFinishLooting { guid });
        true
    }
    fn bot_emote(&mut self, guid: u64, emote: u32) -> bool {
        self.intents.push(BotIntent::BotEmote { guid, emote });
        true
    }
    fn bot_text_emote(&mut self, guid: u64, text_emote: u32) -> bool {
        self.intents
            .push(BotIntent::BotTextEmote { guid, text_emote });
        true
    }
    fn bot_whisper(&mut self, guid: u64, target: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotWhisper {
            guid,
            target,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_whisper_addon(&mut self, guid: u64, target: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotWhisperAddon {
            guid,
            target,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_group_addon(&mut self, guid: u64, prefix: &str, msg: &str) -> bool {
        self.intents.push(BotIntent::BotGroupAddon {
            guid,
            prefix: prefix.to_owned(),
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_say_general(&mut self, guid: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotSayGeneral {
            guid,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_say_channel(&mut self, guid: u64, channel: &str, msg: &str) -> bool {
        self.intents.push(BotIntent::BotSayChannel {
            guid,
            channel: channel.to_owned(),
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_yell(&mut self, guid: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotYell {
            guid,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_guild_say(&mut self, guid: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotGuildSay {
            guid,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_say_trade(&mut self, guid: u64, msg: &str) -> bool {
        self.intents.push(BotIntent::BotSayTrade {
            guid,
            msg: msg.to_owned(),
        });
        true
    }
    fn bot_greet_nearby_player(&mut self, guid: u64, line: &str) -> bool {
        self.intents.push(BotIntent::BotGreetNearbyPlayer {
            guid,
            line: line.to_owned(),
        });
        true
    }
    fn bot_set_stand_state(&mut self, guid: u64, state: u8) -> bool {
        self.intents
            .push(BotIntent::BotSetStandState { guid, state });
        true
    }
    fn bot_group_accept_invite(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotGroupAcceptInvite { guid });
        true
    }
    fn bot_clear_raid_binds_on_group_join(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotClearRaidBindsOnGroupJoin { guid });
    }
    fn bot_group_invite(&mut self, guid: u64, target: u64) -> bool {
        self.intents
            .push(BotIntent::BotGroupInvite { guid, target });
        true
    }
    fn bot_group_leave(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotGroupLeave { guid });
        true
    }
    fn bot_group_set_leader(&mut self, guid: u64, target: u64) -> bool {
        self.intents
            .push(BotIntent::BotGroupSetLeader { guid, target });
        true
    }
    fn bot_group_accept_ready_check(&mut self, guid: u64) -> bool {
        self.intents
            .push(BotIntent::BotGroupAcceptReadyCheck { guid });
        true
    }
    fn bot_group_start_ready_check(&mut self, guid: u64) -> bool {
        // Answer from the snapshot: only a grouped bot has a ready check to start.
        let grouped = self
            .md
            .loot_state
            .group
            .contains_key(&ObjectGuid::from_raw(guid));
        if grouped {
            self.intents
                .push(BotIntent::BotGroupStartReadyCheck { guid });
        }
        grouped
    }
    fn bot_group_say(&mut self, guid: u64, msg: &str, warning: bool) -> bool {
        let grouped = self
            .md
            .loot_state
            .group
            .contains_key(&ObjectGuid::from_raw(guid));
        if grouped && !msg.is_empty() {
            self.intents.push(BotIntent::BotGroupSay {
                guid,
                msg: msg.to_owned(),
                warning,
            });
        }
        grouped && !msg.is_empty()
    }
    fn bot_group_set_raid_target(&mut self, guid: u64, target: u64, icon: u8) -> bool {
        self.intents
            .push(BotIntent::BotGroupSetRaidTarget { guid, target, icon });
        true
    }
    fn bot_pet_attack(&mut self, guid: u64, target: u64) -> bool {
        self.intents.push(BotIntent::BotPetAttack { guid, target });
        true
    }
    fn bot_pet_cast_spell(&mut self, guid: u64, spell_id: u32, target: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks. A pet that does not know the spell, or whose
        // spell, category or global cooldown is still running, is refused by the handler, so it is
        // refused here too: an unconditional "pet alive" let a warlock's Spell Lock interrupt win
        // its selector every tick — with an imp out, or with Spell Lock cooling down.
        let ready = self
            .md
            .bot_pet_cast_ready(guid, spell_id, tokio::time::Instant::now());
        if ready {
            self.intents.push(BotIntent::BotPetCastSpell {
                guid,
                spell_id,
                target,
            });
        }
        ready
    }
    fn bot_revive_pet(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotRevivePet { guid });
        true
    }
    fn bot_summon_to_player(&mut self, guid: u64, requester: u64) -> bool {
        self.intents
            .push(BotIntent::BotSummonToPlayer { guid, requester });
        true
    }
    fn bot_feed_pet(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotFeedPet { guid });
        true
    }
    fn bot_share_quest(&mut self, guid: u64, quest_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotShareQuest { guid, quest_id });
        true
    }
    // The death actions PREDICT their apply outcome (read-only) so the death subtree's `Sel` branches
    // identically off-thread and on. Returning an unconditional `true` here (the bug the off-thread
    // refactor introduced) made `AcceptResurrect` — the Sel's first child — always "succeed" during
    // decide, short-circuiting the whole self-revive chain (release → corpse-run → spirit-heal): every
    // dead bot with no rez offer stranded as a ghost forever. Each mirrors its `bot_ops` counterpart,
    // and queues the intent only when success is predicted so apply doesn't re-fire a no-op each tick.
    fn bot_release_spirit(&mut self, guid: u64) -> bool {
        // Release only a FRESH corpse (dead, not yet a ghost); an already-released ghost falls through.
        let bot = ObjectGuid::from_raw(guid);
        let fresh =
            matches!(self.md.map.get(bot), Some(Entity::Player(p)) if p.is_dead() && !p.is_ghost());
        if fresh {
            self.intents.push(BotIntent::BotReleaseSpirit { guid });
        }
        fresh
    }
    fn bot_ghost_hearth(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotGhostHearth { guid });
        true
    }
    fn bot_reclaim_corpse(&mut self, guid: u64) -> bool {
        // Reclaim revives only when the ghost is within the reclaim radius of its corpse (the delay
        // then just makes it wait on the body); out of range, fall through to corpse-run / spirit-heal.
        const RECLAIM_RADIUS_SQ: f32 = 39.0 * 39.0;
        let in_range = match (
            self.md.bot_corpse_position(guid),
            self.md.unit_position(guid),
        ) {
            (Some((cx, cy, _)), Some((x, y, _, _))) => {
                (cx - x).powi(2) + (cy - y).powi(2) <= RECLAIM_RADIUS_SQ
            }
            _ => false,
        };
        if in_range {
            self.intents.push(BotIntent::BotReclaimCorpse { guid });
        }
        in_range
    }
    fn bot_accept_resurrect(&mut self, guid: u64) -> bool {
        // Succeed only when a rez offer is actually pending — else this leaf would block the self-revive
        // chain for every dead bot that nobody is resurrecting.
        let pending = self
            .md
            .resurrect_requests
            .contains_key(&ObjectGuid::from_raw(guid));
        if pending {
            self.intents.push(BotIntent::BotAcceptResurrect { guid });
        }
        pending
    }
    fn bot_resurrect_full(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotResurrectFull { guid });
    }
    fn bot_combat_stop(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotCombatStop { guid });
    }
    fn bot_set_player_flag(&mut self, guid: u64, flag: u32, set: bool) {
        self.intents
            .push(BotIntent::BotSetPlayerFlag { guid, flag, set });
    }
    fn bot_equip_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents.push(BotIntent::BotEquipItem { guid, item_id });
        true
    }
    fn bot_unequip_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotUnequipItem { guid, item_id });
        true
    }
    fn bot_destroy_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotDestroyItem { guid, item_id });
        true
    }
    fn bot_bank_deposit_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotBankDepositItem { guid, item_id });
        true
    }
    fn bot_bank_withdraw_item(&mut self, guid: u64, item_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotBankWithdrawItem { guid, item_id });
        true
    }
    fn bot_mail_take_all(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotMailTakeAll { guid });
        true
    }
    fn bot_mail_return_to_sender(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotMailReturnToSender { guid });
        true
    }
    fn bot_mail_take_index(&mut self, guid: u64, mail_index: u32) -> bool {
        self.intents
            .push(BotIntent::BotMailTakeIndex { guid, mail_index });
        true
    }
    fn bot_send_mail_item(&mut self, guid: u64, receiver: u64, item_id: u32, money: u32) -> bool {
        self.intents.push(BotIntent::BotSendMailItem {
            guid,
            receiver,
            item_id,
            money,
        });
        true
    }
    fn bot_accept_duel(&mut self, guid: u64) -> bool {
        // Predict apply: succeed only with an un-started duel the bot can still accept.
        let bot = ObjectGuid::from_raw(guid);
        let pending = self
            .md
            .duel_of(bot)
            .and_then(|key| self.md.interactions.duels.get(&key))
            .is_some_and(|duel| !duel.started);
        if pending {
            self.intents.push(BotIntent::BotAcceptDuel { guid });
        }
        pending
    }
    fn bot_decline_duel(&mut self, guid: u64) -> bool {
        // Same pending predicate as accept — only a live challenge is declinable.
        let bot = ObjectGuid::from_raw(guid);
        let pending = self
            .md
            .duel_of(bot)
            .and_then(|key| self.md.interactions.duels.get(&key))
            .is_some_and(|duel| !duel.started);
        if pending {
            self.intents.push(BotIntent::BotDeclineDuel { guid });
        }
        pending
    }
    fn bot_accept_trade(&mut self, guid: u64) -> bool {
        // Predict apply: succeed only with a trade session actually open for this bot.
        let pending = self
            .md
            .interactions
            .trades
            .contains_key(&ObjectGuid::from_raw(guid));
        if pending {
            self.intents.push(BotIntent::BotAcceptTrade { guid });
        }
        pending
    }
    fn bot_trade_add_item(&mut self, guid: u64, item_id: u32, count: u32) -> bool {
        self.intents.push(BotIntent::BotTradeAddItem {
            guid,
            item_id,
            count,
        });
        true
    }
    fn bot_interact_npc(&mut self, guid: u64, npc: u64) -> bool {
        self.intents.push(BotIntent::BotInteractNpc { guid, npc });
        true
    }
    fn bot_gossip_hello_entry(&mut self, guid: u64, entry: u32) -> bool {
        self.intents
            .push(BotIntent::BotGossipHelloEntry { guid, entry });
        true
    }
    fn bot_use_gameobject(&mut self, guid: u64, go: u64) -> bool {
        self.intents.push(BotIntent::BotUseGameobject { guid, go });
        true
    }
    fn bot_gather_node(&mut self, guid: u64, go: u64) -> u32 {
        self.intents.push(BotIntent::BotGatherNode { guid, go });
        0
    }
    fn bot_use_nearby_quest_object(&mut self, guid: u64, range: f32) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let found = self.md.bot_nearest_quest_container(guid, range).is_some();
        if found {
            self.intents
                .push(BotIntent::BotUseNearbyQuestObject { guid, range });
        }
        found
    }
    fn bot_interrupt_own_cast(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotInterruptOwnCast { guid });
        true
    }
    fn bot_rebind_home_at_inn(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotRebindHomeAtInn { guid });
        true
    }
    fn bot_activate_area_trigger_here(&mut self, guid: u64) -> bool {
        /// upstream `WithinAreaTrigger`'s containment slack (mirrors the apply predicate).
        const DELTA: f32 = 0.5;
        // Queue the fire only when the bot is actually standing in a non-teleport area trigger (the
        // apply owns the entering-EDGE / fire-once gate and no-ops if it isn't a fresh trigger), but
        // PREDICT `false` for the BT. Returning `here` (mere CONTAINMENT) claimed the tick every
        // throttle window for as long as the bot lingered INSIDE a volume — pinning a bot standing on
        // a world trigger (a ghost/idle bot on an explore trigger) and starving its living-world tick.
        // The decide can't see the fire-once edge from `md`, and firing a trigger never needs to claim
        // the bot's tick (it's a background credit/rest side-effect), so it must not short-circuit.
        let here = if let Some(Entity::Player(p)) = self.md.map.get(ObjectGuid::from_raw(guid)) {
            !p.is_dead()
                && self
                    .md
                    .dbc
                    .area_trigger_containing(
                        p.position.map,
                        p.position.x,
                        p.position.y,
                        p.position.z,
                        DELTA,
                    )
                    .is_some_and(|id| !self.md.areatrigger_teleports.contains_key(&id))
        } else {
            false
        };
        if here {
            self.intents
                .push(BotIntent::BotActivateAreaTriggerHere { guid });
        }
        false
    }
    fn bot_reveal_gathering_node(&mut self, guid: u64) -> bool {
        self.intents
            .push(BotIntent::BotRevealGatheringNode { guid });
        true
    }
    fn bot_clear_unneeded_at_war(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotClearUnneededAtWar { guid });
        true
    }
    fn bot_auto_shoot(&mut self, guid: u64, target: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let los = |from: ObjectGuid, to: ObjectGuid| self.has_line_of_sight(from.raw(), to.raw());
        let feasible = self.md.bot_auto_shoot_feasible(guid, target, &los);
        if feasible {
            self.intents.push(BotIntent::BotAutoShoot { guid, target });
        }
        feasible
    }
    fn bot_use_emergency_potion(&mut self, guid: u64, want_mana: bool) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let usable = self.md.bot_emergency_potion_usable(guid, want_mana);
        if usable {
            self.intents
                .push(BotIntent::BotUseEmergencyPotion { guid, want_mana });
        }
        usable
    }
    fn bot_add_aura(&mut self, guid: u64, spell: u32) -> bool {
        self.intents.push(BotIntent::BotAddAura { guid, spell });
        true
    }
    fn bot_remove_aura(&mut self, guid: u64, spell: u32) {
        self.intents.push(BotIntent::BotRemoveAura { guid, spell });
    }
    fn bot_set_facing(&mut self, guid: u64, angle: f32) {
        self.intents.push(BotIntent::BotSetFacing { guid, angle });
    }
    fn bot_unlearn_spell(&mut self, guid: u64, spell: u32) {
        self.intents
            .push(BotIntent::BotUnlearnSpell { guid, spell });
    }
    fn bot_skin_corpse(&mut self, guid: u64, corpse: u64) -> u32 {
        self.intents.push(BotIntent::BotSkinCorpse { guid, corpse });
        0
    }
    fn bot_mount_up(&mut self, guid: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let feasible = self.md.bot_mount_feasible(guid);
        if feasible {
            self.intents.push(BotIntent::BotMountUp { guid });
        }
        feasible
    }
    fn bot_dismount(&mut self, guid: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let mounted = self.md.bot_has_mount_aura(guid);
        if mounted {
            self.intents.push(BotIntent::BotDismount { guid });
        }
        mounted
    }
    fn bot_is_indoor(&mut self, guid: u64) -> bool {
        // A pure query: answer it from the resident nav geometry. The old unconditional `true` told
        // every bot it stood indoors, so the mount subtree dismounted every mounted bot each tick and
        // never mounted one. Fail-open (outdoors) like the apply side when the tile is not resident.
        // upstream: `Player::IsOutdoors` / `TerrainInfo::IsOutdoors`.
        self.md
            .unit_position(guid)
            .and_then(|(x, y, z, _)| self.los.is_indoors((x, y, z)))
            .unwrap_or(false)
    }
    fn bot_use_spirit_healer(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotUseSpiritHealer { guid });
        true
    }
    fn bot_use_meeting_stone(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotUseMeetingStone { guid });
        true
    }
    fn bot_lfg_join(&mut self, guid: u64, area_id: u32) -> bool {
        self.intents.push(BotIntent::BotLfgJoin { guid, area_id });
        true
    }
    fn bot_lfg_leave(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotLfgLeave { guid });
        true
    }
    fn bot_join_group_of(&mut self, guid: u64, leader: u64, convert_to_raid: bool) -> bool {
        self.intents.push(BotIntent::BotJoinGroupOf {
            guid,
            leader,
            convert_to_raid,
        });
        true
    }
    fn bot_request_group_need(&mut self, need: crate::bot_host::GroupNeed) -> bool {
        self.intents.push(BotIntent::BotRequestGroupNeed { need });
        true
    }
    fn bot_meeting_stone_summon(&mut self, guid: u64, summonee: u64) -> bool {
        self.intents
            .push(BotIntent::BotMeetingStoneSummon { guid, summonee });
        true
    }
    fn bot_start_fishing(&mut self, guid: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let feasible = self.md.bot_fishing_feasible(guid);
        if feasible {
            self.intents.push(BotIntent::BotStartFishing { guid });
        }
        feasible
    }
    fn bot_update_fishing(&mut self, guid: u64) -> u32 {
        self.intents.push(BotIntent::BotUpdateFishing { guid });
        0
    }
    fn bot_has_taxi_route_to(&self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        self.md.bot_has_taxi_route_to(guid, dest_map, x, y, z)
    }
    fn bot_city_elevator_travel(
        &mut self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
    ) -> (u8, Option<(f32, f32, f32)>) {
        match self.md.city_elevator_step(guid, x, y, z) {
            CityElevatorStep::NotNeeded => (0, None),
            CityElevatorStep::Disembark { .. } => {
                self.intents
                    .push(BotIntent::BotCityElevatorTravel { guid, x, y, z });
                (1, None)
            }
            CityElevatorStep::Board { .. } => {
                self.intents
                    .push(BotIntent::BotCityElevatorTravel { guid, x, y, z });
                (2, None)
            }
            CityElevatorStep::Riding => (2, None),
            CityElevatorStep::Waiting => (3, None),
            CityElevatorStep::WalkTo { landing } => (4, Some(landing)),
        }
    }
    fn bot_take_taxi_toward(&mut self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        // A QUERY, not fire-and-forget: the BT needs to know THIS tick whether a taxi is actually
        // boardable (flight master in reach + a known route to the dest node), so a wilderness bot
        // that can't board falls through to walking-to-a-flight-master instead of freezing on a fake
        // "flight started". Decide it from the resident sim view (the same `taxi_plan` the map thread
        // reads); defer only the `activate_taxi` mutation via the intent. The old impl returned an
        // optimistic `true` — the bot thought it was flying and stood still. upstream:
        // `Player::ActivateTaxiPathTo` is a synchronous board-or-fail, not a deferred effect.
        if self.md.taxi_plan(guid, dest_map, x, y, z).is_none() {
            return false;
        }
        self.intents.push(BotIntent::BotTakeTaxiToward {
            guid,
            dest_map,
            x,
            y,
            z,
        });
        true
    }
    fn bot_set_travel_target(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) {
        // Setting the destination + planning the route is a map mutation (owns per-bot job state), so
        // defer it; the map thread re-derives the same plan deterministically. The plan is idempotent
        // under repeat calls with the same target, so pushing this every tick is cheap.
        self.intents
            .push(BotIntent::BotSetTravelTarget { guid, map, x, y, z });
    }
    fn bot_clear_travel_target(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotClearTravelTarget { guid });
    }
    fn bot_travel_active(&self, guid: u64) -> bool {
        // A plain resident read of the shared job map — identical on the map thread and off-thread.
        self.md.bot_travel_active(guid)
    }
    fn bot_travel_route_exists(&self, guid: u64, dest_map: u32) -> bool {
        // Pure resident read (transport schedule + area-trigger table) — no cross-task round-trip, so
        // it is safe on the parallel decide worker.
        self.md.bot_travel_route_exists(guid, dest_map)
    }
    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, guid: u64) -> Vec<(f32, f32, f32)> {
        // A plain resident read of the mover's spline — identical on the map thread and off-thread.
        self.md.unit_move_path(guid)
    }
    #[cfg(feature = "bot-debug")]
    fn bot_travel_route(&self, guid: u64) -> Option<crate::bot_host::BotTravelRoute> {
        // A plain resident read of the shared job map — identical on the map thread and off-thread.
        self.md.bot_travel_route(guid)
    }
    fn bot_accept_bg_invite(&mut self, guid: u64) -> bool {
        // Queue the accept side-effect — the apply resolves the real pending invite from the
        // cross-map BG registry (an async round-trip, NOT readable from `md`) and no-ops when there
        // is none — but PREDICT `false`: a bot has no pending invite on the overwhelming majority of
        // ticks, and the apply that DID accept ports the bot by a map change (the BT return that tick
        // is irrelevant). Returning the blanket `true` this used to made every non-queued bot "accept"
        // every throttle window, short-circuiting its living-world tick — the "AcceptBgInvite flicker".
        // A real invite is still accepted via the pushed intent; it just no longer claims the tick.
        self.intents.push(BotIntent::BotAcceptBgInvite { guid });
        false
    }
    fn bot_buy_quest_items(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotBuyQuestItems { guid });
        true
    }
    fn bot_pending_summoner(&self, guid: u64) -> Option<(u64, bool)> {
        self.md.bot_pending_summoner(guid)
    }
    fn bot_accept_summon(&mut self, guid: u64) -> bool {
        // Predict apply: succeed only when a summon offer is actually pending, else this leaf would
        // "succeed" every throttle window with nothing to accept (trace noise + false Sel success).
        let pending = self
            .md
            .summons
            .pending
            .contains_key(&ObjectGuid::from_raw(guid));
        if pending {
            self.intents.push(BotIntent::BotAcceptSummon { guid });
        }
        pending
    }
    fn bot_jump(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotJump { guid });
        true
    }
    fn bot_mount_special_anim(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotMountSpecialAnim { guid });
        true
    }
    fn bot_summon_marker_creature(
        &mut self,
        guid: u64,
        entry: u32,
        x: f32,
        y: f32,
        z: f32,
        o: f32,
        despawn_ms: u32,
        scale: f32,
    ) {
        self.intents.push(BotIntent::BotSummonMarkerCreature {
            guid,
            entry,
            x,
            y,
            z,
            o,
            despawn_ms,
            scale,
        });
    }
    fn bot_auto_equip_upgrades(&mut self, guid: u64, scores: Vec<(u32, u64)>) -> u32 {
        self.intents
            .push(BotIntent::BotAutoEquipUpgrades { guid, scores });
        0
    }
    fn bot_equip_better_bags(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotEquipBetterBags { guid });
        true
    }
    fn bot_vote_loot_roll(&mut self, guid: u64, corpse: u64, slot: u8, vote: u8) -> bool {
        self.intents.push(BotIntent::BotVoteLootRoll {
            guid,
            corpse,
            slot,
            vote,
        });
        true
    }
    fn bot_cast_loot_roll(&mut self, guid: u64, vote: u8) -> bool {
        self.intents.push(BotIntent::BotCastLootRoll { guid, vote });
        true
    }
    fn bot_auto_loot_roll(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotAutoLootRoll { guid });
        true
    }
    fn bot_turn_in_quest(&mut self, guid: u64, npc: u64, quest_id: u32) -> bool {
        self.intents.push(BotIntent::BotTurnInQuest {
            guid,
            npc,
            quest_id,
        });
        true
    }
    fn bot_quest_accept_from(&mut self, guid: u64, npc: u64) -> bool {
        self.intents
            .push(BotIntent::BotQuestAcceptFrom { guid, npc });
        true
    }
    fn bot_accept_all_quests(&mut self, guid: u64, npc: u64) -> bool {
        self.intents
            .push(BotIntent::BotAcceptAllQuests { guid, npc });
        true
    }
    fn bot_talk_to_nearby_quest_npc(&mut self, guid: u64, range: f32) -> bool {
        self.intents
            .push(BotIntent::BotTalkToNearbyQuestNpc { guid, range });
        true
    }
    fn bot_quest_abandon(&mut self, guid: u64, quest_id: u32) -> bool {
        self.intents
            .push(BotIntent::BotQuestAbandon { guid, quest_id });
        true
    }
    fn bot_guild_leave(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotGuildLeave { guid });
        true
    }
    fn bot_accept_guild_invite(&mut self, guid: u64) -> bool {
        self.intents.push(BotIntent::BotAcceptGuildInvite { guid });
        true
    }
    fn bot_guild_invite(&mut self, guid: u64, name: &str) -> bool {
        self.intents.push(BotIntent::BotGuildInvite {
            guid,
            name: name.to_owned(),
        });
        true
    }
    fn bot_guild_promote(&mut self, guid: u64, name: &str) -> bool {
        self.intents.push(BotIntent::BotGuildPromote {
            guid,
            name: name.to_owned(),
        });
        true
    }
    fn bot_guild_demote(&mut self, guid: u64, name: &str) -> bool {
        self.intents.push(BotIntent::BotGuildDemote {
            guid,
            name: name.to_owned(),
        });
        true
    }
    fn bot_guild_remove(&mut self, guid: u64, name: &str) -> bool {
        self.intents.push(BotIntent::BotGuildRemove {
            guid,
            name: name.to_owned(),
        });
        true
    }
    fn bot_guild_set_leader(&mut self, guid: u64, name: &str) -> bool {
        self.intents.push(BotIntent::BotGuildSetLeader {
            guid,
            name: name.to_owned(),
        });
        true
    }
    fn bot_add_item_to_bags(&mut self, guid: u64, item_id: u32, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        self.intents.push(BotIntent::BotAddItemToBags {
            guid,
            item_id,
            count,
        });
        count
    }
    fn bot_set_ammo(&mut self, guid: u64, item_id: u32) {
        self.intents.push(BotIntent::BotSetAmmo { guid, item_id });
    }
    fn bot_set_skill(&mut self, guid: u64, skill_id: u32, value: u32, max: u32) {
        self.intents.push(BotIntent::BotSetSkill {
            guid,
            skill_id,
            value,
            max,
        });
    }
    fn bot_clear_skill(&mut self, guid: u64, skill_id: u32) {
        self.intents
            .push(BotIntent::BotClearSkill { guid, skill_id });
    }
    fn bot_update_skills_for_level(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotUpdateSkillsForLevel { guid });
    }
    fn bot_learn_spell(&mut self, guid: u64, spell_id: u32) {
        self.intents
            .push(BotIntent::BotLearnSpell { guid, spell_id });
    }
    fn bot_learn_default_spells(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotLearnDefaultSpells { guid });
    }
    fn bot_learn_class_level_spells(&mut self, guid: u64, include_quest_rewards: bool) {
        self.intents.push(BotIntent::BotLearnClassLevelSpells {
            guid,
            include_quest_rewards,
        });
    }
    fn bot_learn_class_quest_spells(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotLearnClassQuestSpells { guid });
    }
    fn bot_reset_spells(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotResetSpells { guid });
    }
    fn bot_reset_all_quests(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotResetAllQuests { guid });
    }
    fn bot_learn_tradeskill_recipes(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotLearnTradeskillRecipes { guid });
    }
    fn bot_learn_all_trainer_recipes(&mut self, guid: u64) -> u32 {
        self.intents
            .push(BotIntent::BotLearnAllTrainerRecipes { guid });
        0
    }
    fn bot_pet_learn_spell(&mut self, guid: u64, spell_id: u32) {
        self.intents
            .push(BotIntent::BotPetLearnSpell { guid, spell_id });
    }
    fn bot_pet_toggle_autocast(&mut self, guid: u64, spell_id: u32, enable: bool) {
        self.intents.push(BotIntent::BotPetToggleAutocast {
            guid,
            spell_id,
            enable,
        });
    }
    fn bot_create_hunter_pet(&mut self, guid: u64, entry: u32) -> bool {
        self.intents
            .push(BotIntent::BotCreateHunterPet { guid, entry });
        true
    }
    fn bot_pet_refresh_stats(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotPetRefreshStats { guid });
    }
    fn bot_pet_force_dismiss(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotPetForceDismiss { guid });
    }
    fn bot_set_money(&mut self, guid: u64, amount: u32) {
        self.intents.push(BotIntent::BotSetMoney { guid, amount });
    }
    fn bot_set_level_reset_xp(&mut self, guid: u64, level: u32) {
        self.intents
            .push(BotIntent::BotSetLevelResetXp { guid, level });
    }
    fn bot_set_reputation(&mut self, guid: u64, faction: u32, value: i32) -> bool {
        self.intents.push(BotIntent::BotSetReputation {
            guid,
            faction,
            value,
        });
        true
    }
    fn bot_remove_all_auras(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotRemoveAllAuras { guid });
    }
    fn bot_reset_talents(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotResetTalents { guid });
    }
    fn bot_destroy_inventory(&mut self, guid: u64, include_bank: bool) {
        self.intents
            .push(BotIntent::BotDestroyInventory { guid, include_bank });
    }
    fn bot_store_new_in_best_slots(&mut self, guid: u64, item_id: u32, count: u32) -> bool {
        self.intents.push(BotIntent::BotStoreNewInBestSlots {
            guid,
            item_id,
            count,
        });
        true
    }
    fn bot_save_to_db(&mut self, guid: u64) {
        self.intents.push(BotIntent::BotSaveToDb { guid });
    }
    fn bot_set_taxi_node(&mut self, guid: u64, node: u32) {
        self.intents.push(BotIntent::BotSetTaxiNode { guid, node });
    }
    fn bot_learn_quest_rewarded_spells(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotLearnQuestRewardedSpells { guid });
    }
    fn bot_reward_quest_complete(&mut self, guid: u64, quest_id: u32) {
        self.intents
            .push(BotIntent::BotRewardQuestComplete { guid, quest_id });
    }
    fn bot_reset_talents_if_over_budget(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotResetTalentsIfOverBudget { guid });
    }
    fn bot_update_free_talent_points(&mut self, guid: u64) {
        self.intents
            .push(BotIntent::BotUpdateFreeTalentPoints { guid });
    }
    fn bot_kv_set(&mut self, guid_low: u32, event: &str, value: u32, valid_in_s: i32) {
        self.intents.push(BotIntent::BotKvSet {
            guid_low,
            event: event.to_owned(),
            value,
            valid_in_s,
        });
    }
    fn bot_pick_spec_no(&mut self, guid: u64, incremental: bool) -> u32 {
        self.intents
            .push(BotIntent::BotPickSpecNo { guid, incremental });
        0
    }
    fn factory_guild_add_member(&mut self, guid: u64, guild_id: u32, rank: u32) -> bool {
        self.intents.push(BotIntent::FactoryGuildAddMember {
            guid,
            guild_id,
            rank,
        });
        true
    }
    fn bot_cross_continent_travel(
        &mut self,
        guid: u64,
        dest_map: u32,
    ) -> (u8, Option<(f32, f32, f32)>) {
        // Cross-continent travel is a QUERY — the BT needs the real (state, dock) THIS tick to decide
        // whether to walk to a dock or give up. The old impl pushed an intent and returned the
        // `Default` placeholder `(0, None)` ("no dock"), so an off-thread follower ALWAYS read "no way
        // across", blacklisted the master, and idled — the crossing never happened. Decide it here for
        // real from the resident sim view (same code the map thread runs), using the read-only resident
        // nav (`LosView`) for the reachable-dock preference, and defer ONLY the board/disembark
        // `track_aboard` mutation to the map thread via the intent (it re-derives the same board this
        // tick). upstream: PlayerbotAI transport travel — a synchronous decision, not fire-and-forget.
        let (bp, docks) = match self.md.cross_continent_prep(guid, dest_map) {
            CrossStep::NoDock => return (0, None),
            CrossStep::Disembark => {
                self.intents
                    .push(BotIntent::BotCrossContinentTravel { guid, dest_map });
                return (1, None);
            }
            CrossStep::Riding => return (2, None),
            CrossStep::Candidates { bp, docks } => (bp, docks),
        };
        let reachable = docks.iter().find(|(_, d)| {
            super::bot_can_path(self.los, self.md, ObjectGuid::from_raw(guid), bp, *d)
        });
        let Some(&(entry, dock)) = reachable.or_else(|| docks.first()) else {
            return (0, None);
        };
        match self.md.cross_continent_finalize(bp, entry, dock) {
            CrossFinal::Board { .. } => {
                self.intents
                    .push(BotIntent::BotCrossContinentTravel { guid, dest_map });
                (3, None)
            }
            CrossFinal::WalkTo { dock } => (4, Some(dock)),
        }
    }
    fn bot_use_item(&mut self, caster: u64, item_id: u32, target: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let usable = self.md.bot_item_usable(caster, item_id);
        if usable {
            self.intents.push(BotIntent::BotUseItem {
                caster,
                item_id,
                target,
            });
        }
        usable
    }
    fn bot_use_item_on_equipped(&mut self, caster: u64, item_id: u32, hand: u8) -> bool {
        // As `bot_use_item`: answer from the snapshot so the tree reads an honest result.
        let usable = self.md.bot_item_usable(caster, item_id);
        if usable {
            self.intents.push(BotIntent::BotUseItemOnEquipped {
                caster,
                item_id,
                hand,
            });
        }
        usable
    }
    fn bot_can_pathfind_to(&mut self, guid: u64, x: f32, y: f32, z: f32) -> bool {
        // A CONNECTIVITY QUERY: is there a real navmesh corridor from the bot to `(x,y,z)`? The old
        // impl deferred it and returned an optimistic `true`, so an off-thread bot was told EVERY
        // point was reachable — the walk-to-a-flight-master leg (and travel-dest reachability) could
        // never fall through honestly. Decide it here from the read-only resident nav (`LosView`),
        // exactly as the map thread does with `find_path`. A point beyond the resident/walkable range
        // returns `false`, which is the honest "can't get there from here" the caller needs. No mesh
        // resident yet → `find_path` returns `None` → `false` (the map thread can `ensure_loaded`;
        // the decide worker reads only resident tiles, and the caller falls back to nearest).
        let Some((px, py, pz, _)) = self.md.unit_position(guid) else {
            return false;
        };
        // upstream: PlayerBots `WorldPosition::canPathTo`.
        super::bot_can_path(
            self.los,
            self.md,
            ObjectGuid::from_raw(guid),
            (px, py, pz),
            (x, y, z),
        )
    }
    #[cfg(feature = "playerbots")]
    fn refresh_cross_map_masters(&mut self) {
        self.intents.push(BotIntent::RefreshCrossMapMasters);
    }
    fn bot_give_shared_item(
        &mut self,
        giver: u64,
        receiver: u64,
        item_id: u32,
        count: u32,
    ) -> bool {
        self.intents.push(BotIntent::BotGiveSharedItem {
            giver,
            receiver,
            item_id,
            count,
        });
        true
    }
    #[cfg(feature = "playerbots")]
    fn bot_accept_trade_add_discount(&mut self, guid: u64, trader: u64, delta: i32) -> bool {
        self.intents.push(BotIntent::BotAcceptTradeAddDiscount {
            guid,
            trader,
            delta,
        });
        true
    }
    fn bot_enter_area_trigger(&mut self, guid: u64, trigger: u32) -> bool {
        self.intents
            .push(BotIntent::BotEnterAreaTrigger { guid, trigger });
        true
    }
    fn bot_cast_spell(&mut self, caster: u64, spell_id: u32, target: u64) -> bool {
        // The snapshot's `CanCastSpell`, not an unconditional `true`. Most leaves ask `can_cast`
        // first, but several cast straight away (Revive Pet, the pet summon, Conjure Mana Gem,
        // Create Soulstone, Cannibalize, Blessing of Protection) — and a refused Revive Pet or a
        // level-8 hunter's Call Pet then read as Success every tick, starving the whole maintenance
        // tree beneath it. A cast `can_cast` refuses would be refused by `begin_cast` too, so it is
        // not recorded at all. Apply-time refusals the snapshot cannot see come back as a
        // `CastOutcome`.
        if !self.can_cast(caster, spell_id, target) {
            return false;
        }
        self.intents.push(BotIntent::BotCastSpell {
            caster,
            spell_id,
            target,
        });
        true
    }
    fn bot_cast_spell_pos(&mut self, caster: u64, spell_id: u32, x: f32, y: f32, z: f32) -> bool {
        // A ground-targeted cast has no unit to validate: only the caster-side readiness half of
        // `can_cast` applies.
        if !self.md.can_cast_caster_side(caster, spell_id) {
            return false;
        }
        self.intents.push(BotIntent::BotCastSpellPos {
            caster,
            spell_id,
            x,
            y,
            z,
        });
        true
    }
    fn bot_attack(&mut self, caster: u64, target: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let feasible = self.md.bot_attack_feasible(caster, target);
        if feasible {
            self.intents.push(BotIntent::BotAttack { caster, target });
        }
        feasible
    }
    fn bot_select_target(&mut self, guid: u64, target: u64) {
        self.intents
            .push(BotIntent::BotSelectTarget { guid, target });
    }
    fn bot_auto_attack(&mut self, caster: u64, enable: bool) -> bool {
        self.intents
            .push(BotIntent::BotAutoAttack { caster, enable });
        true
    }
    fn bot_stop_auto_repeat(&mut self, caster: u64) {
        if self
            .md
            .melee
            .auto_repeat
            .contains_key(&ObjectGuid::from_raw(caster))
        {
            self.intents.push(BotIntent::BotStopAutoRepeat { caster });
        }
    }
    fn bot_taunt(&mut self, caster: u64, victim: u64) -> bool {
        // Answer from the snapshot, not an unconditional `true`: the tree reads this as Success and
        // it wins its priority selector (see `MapData`'s decide-phase feasibility pre-checks). The apply
        // re-runs the command and its own checks.
        let feasible = self.md.bot_taunt_feasible(caster, victim);
        if feasible {
            self.intents.push(BotIntent::BotTaunt { caster, victim });
        }
        feasible
    }
    fn unit_say(&mut self, guid: u64, msg: &str) {
        self.intents.push(BotIntent::UnitSay {
            guid,
            msg: msg.to_owned(),
        });
    }
    fn move_to(&mut self, guid: u64, x: f32, y: f32, z: f32) {
        self.intents.push(BotIntent::MoveTo { guid, x, y, z });
    }
    fn bot_move_avoiding_mobs(&mut self, guid: u64, x: f32, y: f32, z: f32, except: u64) -> bool {
        self.intents.push(BotIntent::BotMoveAvoidingMobs {
            guid,
            x,
            y,
            z,
            except,
        });
        true
    }
    fn follow(&mut self, guid: u64, target: u64, dist: f32, angle: f32) {
        self.intents.push(BotIntent::Follow {
            guid,
            target,
            dist,
            angle,
        });
    }
    fn chase(&mut self, guid: u64, target: u64) {
        self.intents.push(BotIntent::Chase { guid, target });
    }
    fn stop_moving(&mut self, guid: u64) {
        self.intents.push(BotIntent::StopMoving { guid });
    }
    fn bot_teleport(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) -> bool {
        // Teleport is a mutation: defer it to the map thread. The decide pass only records intent; the
        // ground-snap + relocate runs on apply, so an off-thread follower and a map-thread one both
        // blink the same way.
        self.intents
            .push(BotIntent::BotTeleport { guid, map, x, y, z });
        true
    }
}

/// Replay a recorded [`BotIntent`] on the live map, through the same command it was
/// recorded from. Called on the map thread after the decide pass.
pub fn apply_bot_intent(map: &mut dyn MapAccess, intent: BotIntent) {
    match intent {
        BotIntent::BotDestroyAllEquippedItems { guid } => {
            map.bot_destroy_all_equipped_items(guid);
        }
        BotIntent::BotEquipNewItemInSlot {
            guid,
            slot,
            item_id,
            random_property,
        } => {
            map.bot_equip_new_item_in_slot(guid, slot, item_id, random_property);
        }
        BotIntent::BotInitStatsForLevel { guid } => {
            map.bot_init_stats_for_level(guid);
        }
        BotIntent::BotEnchantAllEquipment { guid } => {
            map.bot_enchant_all_equipment(guid);
        }
        BotIntent::BotSellItem { guid, item_id } => {
            map.bot_sell_item(guid, item_id);
        }
        BotIntent::BotAuctionPost {
            guid,
            item_id,
            start_bid,
            buyout,
        } => {
            map.bot_auction_post(guid, item_id, start_bid, buyout);
        }
        BotIntent::BotAuctionBuy {
            guid,
            auction_id,
            buyout,
        } => {
            map.bot_auction_buy(guid, auction_id, buyout);
        }
        BotIntent::BotSellGreyItems { guid } => {
            map.bot_sell_grey_items(guid);
        }
        BotIntent::BotVendorSellJunk { guid } => {
            map.bot_vendor_sell_junk(guid);
        }
        BotIntent::BotBuyFromVendor { guid, item_id, qty } => {
            map.bot_buy_from_vendor(guid, item_id, qty);
        }
        BotIntent::BotRepairAll { guid } => {
            map.bot_repair_all(guid);
        }
        BotIntent::BotRepairAllFree { guid } => {
            map.bot_repair_all_free(guid);
        }
        BotIntent::BotTrainAt {
            guid,
            trainer,
            reserve,
        } => {
            map.bot_train_at(guid, trainer, reserve);
        }
        BotIntent::BotSellMultiplier { guid } => {
            map.bot_sell_multiplier(guid);
        }
        BotIntent::BotOpenLoot { guid, target } => {
            map.bot_open_loot(guid, target);
        }
        BotIntent::BotTakeAllLoot { guid } => {
            map.bot_take_all_loot(guid);
        }
        BotIntent::BotTakeLootSlot { guid, slot } => {
            map.bot_take_loot_slot(guid, slot);
        }
        BotIntent::BotFinishLooting { guid } => {
            map.bot_finish_looting(guid);
        }
        BotIntent::BotEmote { guid, emote } => {
            map.bot_emote(guid, emote);
        }
        BotIntent::BotTextEmote { guid, text_emote } => {
            map.bot_text_emote(guid, text_emote);
        }
        BotIntent::BotWhisper { guid, target, msg } => {
            map.bot_whisper(guid, target, &msg);
        }
        BotIntent::BotWhisperAddon { guid, target, msg } => {
            map.bot_whisper_addon(guid, target, &msg);
        }
        BotIntent::BotGroupAddon { guid, prefix, msg } => {
            map.bot_group_addon(guid, &prefix, &msg);
        }
        BotIntent::BotSayGeneral { guid, msg } => {
            map.bot_say_general(guid, &msg);
        }
        BotIntent::BotSayChannel { guid, channel, msg } => {
            map.bot_say_channel(guid, &channel, &msg);
        }
        BotIntent::BotYell { guid, msg } => {
            map.bot_yell(guid, &msg);
        }
        BotIntent::BotGuildSay { guid, msg } => {
            map.bot_guild_say(guid, &msg);
        }
        BotIntent::BotSayTrade { guid, msg } => {
            map.bot_say_trade(guid, &msg);
        }
        BotIntent::BotGreetNearbyPlayer { guid, line } => {
            map.bot_greet_nearby_player(guid, &line);
        }
        BotIntent::BotSetStandState { guid, state } => {
            map.bot_set_stand_state(guid, state);
        }
        BotIntent::BotGroupAcceptInvite { guid } => {
            map.bot_group_accept_invite(guid);
        }
        BotIntent::BotClearRaidBindsOnGroupJoin { guid } => {
            map.bot_clear_raid_binds_on_group_join(guid);
        }
        BotIntent::BotGroupInvite { guid, target } => {
            map.bot_group_invite(guid, target);
        }
        BotIntent::BotGroupLeave { guid } => {
            map.bot_group_leave(guid);
        }
        BotIntent::BotGroupSetLeader { guid, target } => {
            map.bot_group_set_leader(guid, target);
        }
        BotIntent::BotGroupAcceptReadyCheck { guid } => {
            map.bot_group_accept_ready_check(guid);
        }
        BotIntent::BotGroupStartReadyCheck { guid } => {
            map.bot_group_start_ready_check(guid);
        }
        BotIntent::BotGroupSay { guid, msg, warning } => {
            map.bot_group_say(guid, &msg, warning);
        }
        BotIntent::BotGroupSetRaidTarget { guid, target, icon } => {
            map.bot_group_set_raid_target(guid, target, icon);
        }
        BotIntent::BotPetAttack { guid, target } => {
            map.bot_pet_attack(guid, target);
        }
        BotIntent::BotPetCastSpell {
            guid,
            spell_id,
            target,
        } => {
            map.bot_pet_cast_spell(guid, spell_id, target);
        }
        BotIntent::BotRevivePet { guid } => {
            map.bot_revive_pet(guid);
        }
        BotIntent::BotSummonToPlayer { guid, requester } => {
            map.bot_summon_to_player(guid, requester);
        }
        BotIntent::BotFeedPet { guid } => {
            map.bot_feed_pet(guid);
        }
        BotIntent::BotShareQuest { guid, quest_id } => {
            map.bot_share_quest(guid, quest_id);
        }
        BotIntent::BotReleaseSpirit { guid } => {
            map.bot_release_spirit(guid);
        }
        BotIntent::BotReclaimCorpse { guid } => {
            map.bot_reclaim_corpse(guid);
        }
        BotIntent::BotGhostHearth { guid } => {
            map.bot_ghost_hearth(guid);
        }
        BotIntent::BotAcceptResurrect { guid } => {
            map.bot_accept_resurrect(guid);
        }
        BotIntent::BotResurrectFull { guid } => {
            map.bot_resurrect_full(guid);
        }
        BotIntent::BotCombatStop { guid } => {
            map.bot_combat_stop(guid);
        }
        BotIntent::BotSetPlayerFlag { guid, flag, set } => {
            map.bot_set_player_flag(guid, flag, set);
        }
        BotIntent::BotEquipItem { guid, item_id } => {
            map.bot_equip_item(guid, item_id);
        }
        BotIntent::BotUnequipItem { guid, item_id } => {
            map.bot_unequip_item(guid, item_id);
        }
        BotIntent::BotDestroyItem { guid, item_id } => {
            map.bot_destroy_item(guid, item_id);
        }
        BotIntent::BotBankDepositItem { guid, item_id } => {
            map.bot_bank_deposit_item(guid, item_id);
        }
        BotIntent::BotBankWithdrawItem { guid, item_id } => {
            map.bot_bank_withdraw_item(guid, item_id);
        }
        BotIntent::BotMailTakeAll { guid } => {
            map.bot_mail_take_all(guid);
        }
        BotIntent::BotMailReturnToSender { guid } => {
            map.bot_mail_return_to_sender(guid);
        }
        BotIntent::BotMailTakeIndex { guid, mail_index } => {
            map.bot_mail_take_index(guid, mail_index);
        }
        BotIntent::BotSendMailItem {
            guid,
            receiver,
            item_id,
            money,
        } => {
            map.bot_send_mail_item(guid, receiver, item_id, money);
        }
        BotIntent::BotAcceptDuel { guid } => {
            map.bot_accept_duel(guid);
        }
        BotIntent::BotDeclineDuel { guid } => {
            map.bot_decline_duel(guid);
        }
        BotIntent::BotAcceptTrade { guid } => {
            map.bot_accept_trade(guid);
        }
        BotIntent::BotTradeAddItem {
            guid,
            item_id,
            count,
        } => {
            map.bot_trade_add_item(guid, item_id, count);
        }
        BotIntent::BotInteractNpc { guid, npc } => {
            map.bot_interact_npc(guid, npc);
        }
        BotIntent::BotGossipHelloEntry { guid, entry } => {
            map.bot_gossip_hello_entry(guid, entry);
        }
        BotIntent::BotUseGameobject { guid, go } => {
            map.bot_use_gameobject(guid, go);
        }
        BotIntent::BotGatherNode { guid, go } => {
            map.bot_gather_node(guid, go);
        }
        BotIntent::BotUseNearbyQuestObject { guid, range } => {
            map.bot_use_nearby_quest_object(guid, range);
        }
        BotIntent::BotInterruptOwnCast { guid } => {
            map.bot_interrupt_own_cast(guid);
        }
        BotIntent::BotRebindHomeAtInn { guid } => {
            map.bot_rebind_home_at_inn(guid);
        }
        BotIntent::BotActivateAreaTriggerHere { guid } => {
            map.bot_activate_area_trigger_here(guid);
        }
        BotIntent::BotRevealGatheringNode { guid } => {
            map.bot_reveal_gathering_node(guid);
        }
        BotIntent::BotClearUnneededAtWar { guid } => {
            map.bot_clear_unneeded_at_war(guid);
        }
        BotIntent::BotAutoShoot { guid, target } => {
            map.bot_auto_shoot(guid, target);
        }
        BotIntent::BotUseEmergencyPotion { guid, want_mana } => {
            map.bot_use_emergency_potion(guid, want_mana);
        }
        BotIntent::BotAddAura { guid, spell } => {
            map.bot_add_aura(guid, spell);
        }
        BotIntent::BotRemoveAura { guid, spell } => {
            map.bot_remove_aura(guid, spell);
        }
        BotIntent::BotSetFacing { guid, angle } => {
            map.bot_set_facing(guid, angle);
        }
        BotIntent::BotUnlearnSpell { guid, spell } => {
            map.bot_unlearn_spell(guid, spell);
        }
        BotIntent::BotSkinCorpse { guid, corpse } => {
            map.bot_skin_corpse(guid, corpse);
        }
        BotIntent::BotMountUp { guid } => {
            map.bot_mount_up(guid);
        }
        BotIntent::BotDismount { guid } => {
            map.bot_dismount(guid);
        }
        BotIntent::BotIsIndoor { guid } => {
            map.bot_is_indoor(guid);
        }
        BotIntent::BotUseSpiritHealer { guid } => {
            map.bot_use_spirit_healer(guid);
        }
        BotIntent::BotUseMeetingStone { guid } => {
            map.bot_use_meeting_stone(guid);
        }
        BotIntent::BotLfgJoin { guid, area_id } => {
            map.bot_lfg_join(guid, area_id);
        }
        BotIntent::BotLfgLeave { guid } => {
            map.bot_lfg_leave(guid);
        }
        BotIntent::BotJoinGroupOf {
            guid,
            leader,
            convert_to_raid,
        } => {
            map.bot_join_group_of(guid, leader, convert_to_raid);
        }
        BotIntent::BotRequestGroupNeed { need } => {
            map.bot_request_group_need(need);
        }
        BotIntent::BotMeetingStoneSummon { guid, summonee } => {
            map.bot_meeting_stone_summon(guid, summonee);
        }
        BotIntent::BotStartFishing { guid } => {
            map.bot_start_fishing(guid);
        }
        BotIntent::BotUpdateFishing { guid } => {
            map.bot_update_fishing(guid);
        }
        BotIntent::BotTakeTaxiToward {
            guid,
            dest_map,
            x,
            y,
            z,
        } => {
            map.bot_take_taxi_toward(guid, dest_map, x, y, z);
        }
        BotIntent::BotSetTravelTarget {
            guid,
            map: m,
            x,
            y,
            z,
        } => {
            map.bot_set_travel_target(guid, m, x, y, z);
        }
        BotIntent::BotClearTravelTarget { guid } => {
            map.bot_clear_travel_target(guid);
        }
        BotIntent::BotAcceptBgInvite { guid } => {
            map.bot_accept_bg_invite(guid);
        }
        BotIntent::BotBuyQuestItems { guid } => {
            map.bot_buy_quest_items(guid);
        }
        BotIntent::BotAcceptSummon { guid } => {
            map.bot_accept_summon(guid);
        }
        BotIntent::BotJump { guid } => {
            map.bot_jump(guid);
        }
        BotIntent::BotMountSpecialAnim { guid } => {
            map.bot_mount_special_anim(guid);
        }
        BotIntent::BotSummonMarkerCreature {
            guid,
            entry,
            x,
            y,
            z,
            o,
            despawn_ms,
            scale,
        } => {
            map.bot_summon_marker_creature(guid, entry, x, y, z, o, despawn_ms, scale);
        }
        BotIntent::BotAutoEquipUpgrades { guid, scores } => {
            map.bot_auto_equip_upgrades(guid, scores);
        }
        BotIntent::BotEquipBetterBags { guid } => {
            map.bot_equip_better_bags(guid);
        }
        BotIntent::BotVoteLootRoll {
            guid,
            corpse,
            slot,
            vote,
        } => {
            map.bot_vote_loot_roll(guid, corpse, slot, vote);
        }
        BotIntent::BotCastLootRoll { guid, vote } => {
            map.bot_cast_loot_roll(guid, vote);
        }
        BotIntent::BotAutoLootRoll { guid } => {
            map.bot_auto_loot_roll(guid);
        }
        BotIntent::BotTurnInQuest {
            guid,
            npc,
            quest_id,
        } => {
            map.bot_turn_in_quest(guid, npc, quest_id);
        }
        BotIntent::BotQuestAcceptFrom { guid, npc } => {
            map.bot_quest_accept_from(guid, npc);
        }
        BotIntent::BotAcceptAllQuests { guid, npc } => {
            map.bot_accept_all_quests(guid, npc);
        }
        BotIntent::BotTalkToNearbyQuestNpc { guid, range } => {
            map.bot_talk_to_nearby_quest_npc(guid, range);
        }
        BotIntent::BotQuestAbandon { guid, quest_id } => {
            map.bot_quest_abandon(guid, quest_id);
        }
        BotIntent::BotGuildLeave { guid } => {
            map.bot_guild_leave(guid);
        }
        BotIntent::BotAcceptGuildInvite { guid } => {
            map.bot_accept_guild_invite(guid);
        }
        BotIntent::BotGuildInvite { guid, name } => {
            map.bot_guild_invite(guid, &name);
        }
        BotIntent::BotGuildPromote { guid, name } => {
            map.bot_guild_promote(guid, &name);
        }
        BotIntent::BotGuildDemote { guid, name } => {
            map.bot_guild_demote(guid, &name);
        }
        BotIntent::BotGuildRemove { guid, name } => {
            map.bot_guild_remove(guid, &name);
        }
        BotIntent::BotGuildSetLeader { guid, name } => {
            map.bot_guild_set_leader(guid, &name);
        }
        BotIntent::BotAddItemToBags {
            guid,
            item_id,
            count,
        } => {
            map.bot_add_item_to_bags(guid, item_id, count);
        }
        BotIntent::BotSetAmmo { guid, item_id } => {
            map.bot_set_ammo(guid, item_id);
        }
        BotIntent::BotSetSkill {
            guid,
            skill_id,
            value,
            max,
        } => {
            map.bot_set_skill(guid, skill_id, value, max);
        }
        BotIntent::BotClearSkill { guid, skill_id } => {
            map.bot_clear_skill(guid, skill_id);
        }
        BotIntent::BotUpdateSkillsForLevel { guid } => {
            map.bot_update_skills_for_level(guid);
        }
        BotIntent::BotLearnSpell { guid, spell_id } => {
            map.bot_learn_spell(guid, spell_id);
        }
        BotIntent::BotLearnDefaultSpells { guid } => {
            map.bot_learn_default_spells(guid);
        }
        BotIntent::BotLearnClassLevelSpells {
            guid,
            include_quest_rewards,
        } => {
            map.bot_learn_class_level_spells(guid, include_quest_rewards);
        }
        BotIntent::BotLearnClassQuestSpells { guid } => {
            map.bot_learn_class_quest_spells(guid);
        }
        BotIntent::BotResetSpells { guid } => {
            map.bot_reset_spells(guid);
        }
        BotIntent::BotResetAllQuests { guid } => {
            map.bot_reset_all_quests(guid);
        }
        BotIntent::BotLearnTradeskillRecipes { guid } => {
            map.bot_learn_tradeskill_recipes(guid);
        }
        BotIntent::BotLearnAllTrainerRecipes { guid } => {
            map.bot_learn_all_trainer_recipes(guid);
        }
        BotIntent::BotPetLearnSpell { guid, spell_id } => {
            map.bot_pet_learn_spell(guid, spell_id);
        }
        BotIntent::BotPetToggleAutocast {
            guid,
            spell_id,
            enable,
        } => {
            map.bot_pet_toggle_autocast(guid, spell_id, enable);
        }
        BotIntent::BotCreateHunterPet { guid, entry } => {
            map.bot_create_hunter_pet(guid, entry);
        }
        BotIntent::BotPetRefreshStats { guid } => {
            map.bot_pet_refresh_stats(guid);
        }
        BotIntent::BotPetForceDismiss { guid } => {
            map.bot_pet_force_dismiss(guid);
        }
        BotIntent::BotSetMoney { guid, amount } => {
            map.bot_set_money(guid, amount);
        }
        BotIntent::BotSetLevelResetXp { guid, level } => {
            map.bot_set_level_reset_xp(guid, level);
        }
        BotIntent::BotSetReputation {
            guid,
            faction,
            value,
        } => {
            map.bot_set_reputation(guid, faction, value);
        }
        BotIntent::BotRemoveAllAuras { guid } => {
            map.bot_remove_all_auras(guid);
        }
        BotIntent::BotResetTalents { guid } => {
            map.bot_reset_talents(guid);
        }
        BotIntent::BotDestroyInventory { guid, include_bank } => {
            map.bot_destroy_inventory(guid, include_bank);
        }
        BotIntent::BotStoreNewInBestSlots {
            guid,
            item_id,
            count,
        } => {
            map.bot_store_new_in_best_slots(guid, item_id, count);
        }
        BotIntent::BotSaveToDb { guid } => {
            map.bot_save_to_db(guid);
        }
        BotIntent::BotSetTaxiNode { guid, node } => {
            map.bot_set_taxi_node(guid, node);
        }
        BotIntent::BotLearnQuestRewardedSpells { guid } => {
            map.bot_learn_quest_rewarded_spells(guid);
        }
        BotIntent::BotRewardQuestComplete { guid, quest_id } => {
            map.bot_reward_quest_complete(guid, quest_id);
        }
        BotIntent::BotUpdateFreeTalentPoints { guid } => {
            map.bot_update_free_talent_points(guid);
        }
        BotIntent::BotResetTalentsIfOverBudget { guid } => {
            map.bot_reset_talents_if_over_budget(guid);
        }
        BotIntent::BotKvSet {
            guid_low,
            event,
            value,
            valid_in_s,
        } => {
            map.bot_kv_set(guid_low, &event, value, valid_in_s);
        }
        BotIntent::BotPickSpecNo { guid, incremental } => {
            map.bot_pick_spec_no(guid, incremental);
        }
        BotIntent::FactoryGuildAddMember {
            guid,
            guild_id,
            rank,
        } => {
            map.factory_guild_add_member(guid, guild_id, rank);
        }
        BotIntent::BotCrossContinentTravel { guid, dest_map } => {
            map.bot_cross_continent_travel(guid, dest_map);
        }
        BotIntent::BotCityElevatorTravel { guid, x, y, z } => {
            map.bot_city_elevator_travel(guid, x, y, z);
        }
        BotIntent::BotUseItem {
            caster,
            item_id,
            target,
        } => {
            map.bot_use_item(caster, item_id, target);
        }
        BotIntent::BotUseItemOnEquipped {
            caster,
            item_id,
            hand,
        } => {
            map.bot_use_item_on_equipped(caster, item_id, hand);
        }
        #[cfg(feature = "playerbots")]
        BotIntent::RefreshCrossMapMasters => {
            map.refresh_cross_map_masters();
        }
        #[cfg(feature = "playerbots")]
        BotIntent::Configure { config } => {
            map.bot_configure(config);
        }
        BotIntent::BotGiveSharedItem {
            giver,
            receiver,
            item_id,
            count,
        } => {
            map.bot_give_shared_item(giver, receiver, item_id, count);
        }
        #[cfg(feature = "playerbots")]
        BotIntent::BotAcceptTradeAddDiscount {
            guid,
            trader,
            delta,
        } => {
            map.bot_accept_trade_add_discount(guid, trader, delta);
        }
        BotIntent::BotEnterAreaTrigger { guid, trigger } => {
            map.bot_enter_area_trigger(guid, trigger);
        }
        BotIntent::BotCastSpell {
            caster,
            spell_id,
            target,
        } => {
            map.bot_cast_spell(caster, spell_id, target);
        }
        BotIntent::BotCastSpellPos {
            caster,
            spell_id,
            x,
            y,
            z,
        } => {
            map.bot_cast_spell_pos(caster, spell_id, x, y, z);
        }
        BotIntent::BotAttack { caster, target } => {
            map.bot_attack(caster, target);
        }
        BotIntent::BotSelectTarget { guid, target } => {
            map.bot_select_target(guid, target);
        }
        BotIntent::BotAutoAttack { caster, enable } => {
            map.bot_auto_attack(caster, enable);
        }
        BotIntent::BotStopAutoRepeat { caster } => {
            map.bot_stop_auto_repeat(caster);
        }
        BotIntent::BotTaunt { caster, victim } => {
            map.bot_taunt(caster, victim);
        }
        BotIntent::UnitSay { guid, msg } => {
            map.unit_say(guid, &msg);
        }
        BotIntent::MoveTo { guid, x, y, z } => {
            map.move_to(guid, x, y, z);
        }
        BotIntent::BotMoveAvoidingMobs {
            guid,
            x,
            y,
            z,
            except,
        } => {
            map.bot_move_avoiding_mobs(guid, x, y, z, except);
        }
        BotIntent::Follow {
            guid,
            target,
            dist,
            angle,
        } => {
            map.follow(guid, target, dist, angle);
        }
        BotIntent::Chase { guid, target } => {
            map.chase(guid, target);
        }
        BotIntent::StopMoving { guid } => {
            map.stop_moving(guid);
        }
        BotIntent::BotTeleport {
            guid,
            map: dest,
            x,
            y,
            z,
        } => {
            map.bot_teleport(guid, dest, x, y, z);
        }
    }
}

/// The decide phase answers a command from the snapshot instead of an unconditional `true`: a
/// behaviour-tree leaf reads that `true` as Success, which wins its priority selector and starves
/// every sibling beneath it. The known case: a bot under 30% HP with no potion "drank" every tick
/// and never targeted or swung again.
#[cfg(test)]
mod decide_feasibility_tests {
    use std::sync::Arc;

    use super::DecideAccess;
    use crate::bot_host::MapAccess;
    use crate::entities::OwnedItem;
    use crate::items::{ItemUse, ItemUseSpell, ItemUseStore};
    use crate::spells::SpellTemplate;
    use crate::world::harness::TestMap;

    const POTION: u32 = 118; // Minor Healing Potion
    const POTION_SPELL: u32 = 2_024;
    /// `SPELL_EFFECT_HEAL`.
    const EFFECT_HEAL: i32 = 10;
    /// The shared "Combat Potion" category.
    const POTION_CATEGORY: u32 = 4;

    fn use_slot(spell: u32) -> ItemUseSpell {
        ItemUseSpell {
            index: 0,
            spell,
            charges: -1,
            cooldown_ms: -1,
            category: POTION_CATEGORY,
            category_cooldown_ms: 120_000,
            no_delay: false,
        }
    }

    /// A bot that carries a healing potion (or not).
    fn bot(with_potion: bool) -> (TestMap, u64) {
        let mut heal = SpellTemplate::test_zeroed();
        heal.id = POTION_SPELL;
        heal.effect = [EFFECT_HEAL, 0, 0];
        let mut fixture = TestMap::new().with_spells([heal]);
        fixture.map().sim.item_store = Arc::new(ItemUseStore::from_rows(
            [(
                POTION,
                ItemUse {
                    spells: vec![use_slot(POTION_SPELL)],
                    equip_spells: Vec::new(),
                    combat_spells: Vec::new(),
                },
            )],
            [],
        ));
        let guid = fixture.spawn_player(|player| {
            player.is_bot = true;
            if with_potion {
                let mut potion = OwnedItem::test_dummy(9_001);
                potion.entry = POTION;
                potion.item_class = 0;
                potion.item_subclass = 1;
                player.items.push(potion);
            }
        });
        (fixture, guid.raw())
    }

    #[tokio::test]
    async fn a_bot_with_no_potion_does_not_drink_one() {
        let (mut fixture, guid) = bot(false);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(!decide.bot_use_emergency_potion(guid, false));
        assert!(
            decide.intents.is_empty(),
            "nothing to drink, nothing recorded"
        );
    }

    #[tokio::test]
    async fn a_carried_potion_is_drunk() {
        let (mut fixture, guid) = bot(true);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(decide.bot_use_emergency_potion(guid, false));
        assert_eq!(decide.intents.len(), 1);
    }

    #[tokio::test]
    async fn a_potion_on_the_shared_cooldown_is_not_drunk_and_the_item_is_not_used() {
        let (mut fixture, guid) = bot(true);
        let ready = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        fixture
            .map()
            .sim
            .cooldown_state
            .category
            .insert((shared::ObjectGuid::from_raw(guid), POTION_CATEGORY), ready);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(!decide.bot_use_emergency_potion(guid, false));
        // The same holds for a direct item use (a mage's mana gem on its cooldown).
        assert!(!decide.bot_use_item(guid, POTION, guid));
        assert!(decide.intents.is_empty());
    }

    #[tokio::test]
    async fn an_uncastable_spell_is_not_recorded_as_cast() {
        let (mut fixture, guid) = bot(false);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        // The bot does not know the spell: `begin_cast` would drop it, so the decide says so.
        assert!(!decide.bot_cast_spell(guid, POTION_SPELL, 0));
        assert!(decide.intents.is_empty());
    }

    #[tokio::test]
    async fn an_unmounted_bot_has_nothing_to_dismount_and_reads_outdoors() {
        let (mut fixture, guid) = bot(false);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(!decide.bot_dismount(guid));
        assert!(!decide.bot_mount_up(guid), "no mount to summon");
        assert!(!decide.bot_is_indoor(guid), "no indoor geometry: outdoors");
        assert!(decide.intents.is_empty());
    }

    /// The combat commands a leaf turns into Success: no ranged weapon → no shot (a melee puller
    /// then reaches its taunt / attack fallback), no pet → no Spell Lock, a dead mob → no swing,
    /// a player → no taunt; and the out-of-combat ones: no rod → no fishing, nothing nearby → no
    /// quest object.
    #[tokio::test]
    async fn commands_the_bot_cannot_carry_out_are_answered_false() {
        let (mut fixture, guid) = bot(false);
        let dead = fixture.spawn_creature(|creature| creature.health = 0).raw();
        let other_player = fixture.spawn_player(|_| {}).raw();
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(!decide.bot_auto_shoot(guid, dead), "no ranged weapon");
        assert!(!decide.bot_pet_cast_spell(guid, 19_244, dead), "no pet");
        assert!(!decide.bot_attack(guid, dead), "a corpse");
        assert!(!decide.bot_taunt(guid, other_player), "not a creature");
        assert!(!decide.bot_start_fishing(guid), "no fishing spell");
        assert!(
            !decide.bot_use_nearby_quest_object(guid, 20.0),
            "nothing nearby"
        );
        assert!(decide.intents.is_empty());
    }

    #[tokio::test]
    async fn a_live_mob_is_attacked_and_taunted() {
        let (mut fixture, guid) = bot(false);
        let mob = fixture.spawn_creature(|_| {}).raw();
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(decide.bot_attack(guid, mob));
        assert!(decide.bot_taunt(guid, mob));
        assert_eq!(decide.intents.len(), 2);
    }

    /// Spell Lock (rank 2), the warlock bot's interrupt through its felhunter.
    const SPELL_LOCK: u32 = 19_647;
    const SPELL_LOCK_CATEGORY: u32 = 24;
    const SPELL_LOCK_GCD_CATEGORY: u32 = 133;

    /// A bot whose pet holds `spells`, with a Spell Lock template in the store.
    fn bot_with_pet(spells: Vec<u32>) -> (TestMap, u64, shared::ObjectGuid, u64) {
        let mut lock = SpellTemplate::test_zeroed();
        lock.id = SPELL_LOCK;
        lock.category = SPELL_LOCK_CATEGORY;
        lock.start_recovery_category = SPELL_LOCK_GCD_CATEGORY;
        let mut fixture = TestMap::new().with_spells([lock]);
        let owner = fixture.spawn_player(|player| player.is_bot = true);
        let pet = fixture.spawn_creature(|creature| {
            creature.health = 500;
            creature.max_health = 500;
        });
        let mob = fixture.spawn_creature(|_| {}).raw();
        let now = tokio::time::Instant::now();
        fixture.map().sim.controlled.insert_active_pet(
            pet,
            crate::pets::Controlled {
                owner,
                command: crate::pets::COMMAND_FOLLOW,
                react: crate::pets::REACT_DEFENSIVE,
                spells,
                autocast: Vec::new(),
                teach: Vec::new(),
                spells_disabled_until: now,
                next_follow_at: now,
                next_happiness_at: now,
                next_loyalty_at: now,
                next_focus_at: now,
                last_attack_command_at: None,
                stay_pos: None,
                mode_flags: crate::pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: crate::pets::Aspect::SummonPet(crate::pets::SummonPet {
                    pet_number: 1,
                    name: "Felhunter".to_owned(),
                    level: 40,
                    created_by_spell: 0,
                }),
            },
        );
        (fixture, owner.raw(), pet, mob)
    }

    /// A pet cast the handler would refuse is answered `false`, so the bot's interrupt leaf does
    /// not read "Spell Lock cast" every tick — with an imp out (no Spell Lock), or while Spell Lock
    /// cools down — and starve the warlock's own actions.
    #[tokio::test]
    async fn a_pet_cast_the_pet_cannot_make_is_answered_false() {
        let (mut fixture, guid, _, mob) = bot_with_pet(Vec::new());
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(
            !decide.bot_pet_cast_spell(guid, SPELL_LOCK, mob),
            "the pet does not know the spell"
        );
        assert!(decide.intents.is_empty());

        for cooling in ["spell", "category", "gcd"] {
            let (mut fixture, guid, pet, mob) = bot_with_pet(vec![SPELL_LOCK]);
            let later = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
            let state = &mut fixture.map().sim.cooldown_state;
            match cooling {
                "spell" => {
                    state.spell.insert((pet, SPELL_LOCK), later);
                }
                "category" => {
                    state.category.insert((pet, SPELL_LOCK_CATEGORY), later);
                }
                _ => {
                    state
                        .gcd_categories
                        .insert((pet, SPELL_LOCK_GCD_CATEGORY), later);
                }
            }
            let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
            assert!(
                !decide.bot_pet_cast_spell(guid, SPELL_LOCK, mob),
                "the pet's {cooling} cooldown is running"
            );
            assert!(decide.intents.is_empty());
        }

        let (mut fixture, guid, _, mob) = bot_with_pet(vec![SPELL_LOCK]);
        let mut decide = DecideAccess::new(&fixture.map().sim, nav::LosView::empty());
        assert!(
            decide.bot_pet_cast_spell(guid, SPELL_LOCK, mob),
            "a known, ready pet spell is cast"
        );
        assert_eq!(decide.intents.len(), 1);
    }
}
