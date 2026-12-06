// The trait is the AI's whole surface to the game: prose-heavy domain docs and
// inherently many-argument game APIs (cast/move/loot/...). `doc_markdown` and
// `too_many_arguments` fire across that surface where a stylistic rewrite would
// buy nothing; allow them for this module only.
#![expect(clippy::doc_markdown, clippy::too_many_arguments)]
#![forbid(unsafe_code)]

//! The `World` trait — the playerbot AI's abstraction over the game world.
//!
//! The production implementation lives in `playerbot-host`, over the owning
//! map's `&mut` state and spatial index; `MockWorld` (behind the `mock`
//! feature) is the in-memory regression net used by the AI's tests.
//!
//! Because bots tick in-map with direct access to live state, the seam reads
//! state through **granular live accessors** (`unit_health(u)`,
//! `unit_is_casting(u)`, the `bot_*` group/zone family) rather than handing
//! back a snapshot struct — see `docs/porting/PLAYERBOTS.md` D1.

use crate::{
    BotAhListing, BotAuraInfo, BotLootSlot, BotMailSummary, BotPendingRoll, BotPosition, BotRole,
    BotSpellInfo, BotTradeOffer, ItemId, SpellId, UnitHandle,
    owned::{
        AuraList, BotSpellList, GatherableList, InventoryList, OwnedList, QuestLog, ReputationList,
        SkillList, TalentList, TaxiNodeList, ThreatList, TravelDestList, UnitList,
    },
};

/// Where a follower should head instead of its group leader's own position — the arms of upstream's
/// `MovementAction::Follow` that aim somewhere else. Backs [`World::master_follow_aim`].
#[derive(Debug, Clone, Copy)]
pub enum FollowAim {
    /// The leader is dead and the follower alive: go to the leader's corpse (upstream: the
    /// `!target->IsAlive()` → `GetCorpse()` arm). Always on the follower's own map.
    Corpse(BotPosition),
    /// The leader is on a flight: go to where it lands (upstream: `IsTaxiFlying()` →
    /// `GetTaxiPathSpline().back()`).
    TaxiEnd(BotPosition),
    /// The leader is a bot on a travel job: go where it is going (upstream: `"last long move"`).
    LeaderDestination(BotPosition),
}

impl FollowAim {
    /// The position this aim points at (its `map_id` is the destination map).
    #[must_use]
    pub const fn position(self) -> BotPosition {
        match self {
            Self::Corpse(pos) | Self::TaxiEnd(pos) | Self::LeaderDestination(pos) => pos,
        }
    }
}

/// What a [`BotNotice`] is about. Backs [`World::bot_notices`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotNoticeKind {
    /// A door refused the bot on its way to its master; the text says why. Always worth saying.
    Refused,
    /// The master stepped through a portal too far off to follow straight in. Always worth saying.
    TooFar,
    /// The master stepped through a portal in sight; the bot is on its way. Cosmetic narration.
    WaitForMe,
}

impl BotNoticeKind {
    /// Whether this is cosmetic narration, spoken only at high verbosity (versus information the
    /// master needs: why the bot is not where they are).
    #[must_use]
    pub const fn is_narration(self) -> bool {
        matches!(self, Self::WaitForMe)
    }
}

/// One thing the core told this bot's brain. Backs [`World::bot_notices`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotNotice {
    /// Strictly increasing; the brain remembers the last one it handled.
    pub seq: u64,
    /// What it is about.
    pub kind: BotNoticeKind,
    /// Who the bot would tell (its master).
    pub to: u64,
    /// What it would say.
    pub text: String,
}

/// Summary data pulled from `Guild*` for `PlayerbotFactory::InitGuild`.
///
/// Backs `World::factory_query_guild_summary`. The C++ side looks up the
/// guild by id, reads the leader's team via `sObjectMgr.GetPlayerTeamByGUID`,
/// grabs the live member count, parses the `GINFO` string as a cap, and
/// returns the guild name for logging.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildSummary {
    /// Team of the guild leader. 0 = Alliance, 1 = Horde.
    pub leader_team: u8,
    /// `guild->GetMemberSize()`.
    pub member_size: u32,
    /// `atoi(guild->GetGINFO().c_str())`. 0 when the GINFO string is empty
    /// or non-numeric — `PlayerbotFactory::InitGuild` falls back to
    /// `urand(10, 15)` in that case.
    pub max_members_hint: u32,
    /// `guild->GetName()` — captured for log output.
    pub name: String,
}

/// The complete interface a bot has to the game world.
///
/// List-returning methods hand back an [`OwnedList`]; scalar methods return
/// owned `T`. Unit state is read through granular `unit_*(handle)` accessors and
/// the bot's own group/zone context through the `bot_*` family — there is no
/// snapshot struct, because the AI ticks in-map and every read is live
/// (`docs/porting/PLAYERBOTS.md` D1). The `Send` bound is retained for now; a
/// later phase flips the trait to `&mut self`.
pub trait World: Send {
    /* ── Unit state (live, per-handle) ───────────────────────────────── */

    /// This bot's own unit handle — pass it to the `unit_*` accessors to read
    /// the bot's own state (e.g. `self.unit_health(self.bot_self())`).
    fn bot_self(&self) -> UnitHandle;

    fn unit_health(&self, unit: UnitHandle) -> u32;
    fn unit_max_health(&self, unit: UnitHandle) -> u32;
    fn unit_mana(&self, unit: UnitHandle) -> u32;
    fn unit_max_mana(&self, unit: UnitHandle) -> u32;
    /// Power kind: 0=mana, 1=rage, 2=focus, 3=energy, 4=happiness.
    fn unit_power_type(&self, unit: UnitHandle) -> u8;
    fn unit_class(&self, unit: UnitHandle) -> u8;
    fn unit_race(&self, unit: UnitHandle) -> u8;
    fn unit_level(&self, unit: UnitHandle) -> u8;
    /// Team: 0=Alliance, 1=Horde.
    fn unit_team(&self, unit: UnitHandle) -> u8;
    /// Role bitmask as stored on the unit (tank/heal/dps bits).
    fn unit_role(&self, unit: UnitHandle) -> u8;
    fn unit_combo_points(&self, unit: UnitHandle) -> u8;
    fn unit_shapeshift_form(&self, unit: UnitHandle) -> u8;
    fn unit_position(&self, unit: UnitHandle) -> BotPosition;
    fn unit_is_alive(&self, unit: UnitHandle) -> bool;
    fn unit_is_ghost(&self, unit: UnitHandle) -> bool;
    fn unit_on_taxi(&self, unit: UnitHandle) -> bool;
    fn unit_in_combat(&self, unit: UnitHandle) -> bool;
    fn unit_is_casting(&self, unit: UnitHandle) -> bool;
    fn unit_is_moving(&self, unit: UnitHandle) -> bool;
    fn unit_is_channeling(&self, unit: UnitHandle) -> bool;
    fn unit_casting_spell_id(&self, unit: UnitHandle) -> u32;
    fn unit_casting_progress(&self, unit: UnitHandle) -> f32;
    fn unit_current_target(&self, unit: UnitHandle) -> UnitHandle;
    /// `unit`'s display name (player or creature). Empty when unknown. Default empty so the mock and
    /// non-map hosts need not model names; the in-map native impl resolves it from the entity.
    fn unit_name(&self, _unit: UnitHandle) -> String {
        String::new()
    }
    fn unit_aura_state_mask(&self, unit: UnitHandle) -> u32;
    fn unit_npc_entry(&self, unit: UnitHandle) -> u32;
    fn unit_is_mounted(&self, unit: UnitHandle) -> bool;
    fn unit_creature_type(&self, unit: UnitHandle) -> u8;

    /// Fraction of max health in `0.0..=1.0`; `1.0` when the unit has no max.
    // Health is bounded well under f32's 2^24 exact-integer limit, so the ratio
    // loses no meaningful precision.
    #[expect(clippy::cast_precision_loss)]
    fn unit_hp_pct(&self, unit: UnitHandle) -> f32 {
        let max = self.unit_max_health(unit);
        if max == 0 {
            1.0
        } else {
            self.unit_health(unit) as f32 / max as f32
        }
    }
    /// Fraction of max mana in `0.0..=1.0`; `1.0` when the unit has no max.
    // Mana is bounded well under f32's 2^24 exact-integer limit.
    #[expect(clippy::cast_precision_loss)]
    fn unit_mana_pct(&self, unit: UnitHandle) -> f32 {
        let max = self.unit_max_mana(unit);
        if max == 0 {
            1.0
        } else {
            self.unit_mana(unit) as f32 / max as f32
        }
    }
    /// Current rage (valid only for the rage power type).
    fn unit_rage(&self, unit: UnitHandle) -> u32 {
        if self.unit_power_type(unit) == 1 {
            self.unit_mana(unit)
        } else {
            0
        }
    }
    /// Current energy (valid only for the energy power type).
    fn unit_energy(&self, unit: UnitHandle) -> u32 {
        if self.unit_power_type(unit) == 3 {
            self.unit_mana(unit)
        } else {
            0
        }
    }
    /// True when `unit` is casting exactly `spell_id`.
    fn unit_is_casting_spell(&self, unit: UnitHandle, spell_id: SpellId) -> bool {
        self.unit_is_casting(unit) && self.unit_casting_spell_id(unit) == spell_id.raw()
    }

    /* ── Bot context (group / zone / guild) ──────────────────────────── */

    /// The bot's active group/raid members (empty slots and self excluded).
    fn bot_group_members(&self) -> UnitList;
    fn bot_group_size(&self) -> u8;
    fn bot_instance_id(&self) -> u32;
    fn bot_zone_id(&self) -> u32;
    fn bot_area_id(&self) -> u32;
    /// The `AreaTable` level of the area the bot stands in, else of its zone; `0` if neither has
    /// one.
    fn bot_area_level(&self) -> i32 {
        0
    }
    /// Server clock for this tick, milliseconds.
    fn bot_server_time_ms(&self) -> u64;
    fn bot_is_leader(&self) -> bool;
    /// The authoritative core group leader, whether human or bot.
    fn bot_group_leader(&self) -> Option<UnitHandle> {
        None
    }
    /// The bot's master in its group: a human leader; when a bot leads (the bot itself included),
    /// the first online human of the bot's party; with no human in it, the leader (the bot itself
    /// when it leads). `None` ungrouped. Defaults to [`bot_group_leader`](Self::bot_group_leader).
    /// upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp `PlayerbotAI::UpdateAI`
    /// ("test BG master set").
    fn bot_group_master(&self) -> Option<UnitHandle> {
        self.bot_group_leader()
    }
    /// The bot's master: its group leader when that leader is a real (human) player and not the bot
    /// itself, else `None`. This is the same-map leader read behind PlayerBots' `GetGroupMaster` ->
    /// `HasRealPlayerMaster` gate. A self-botting real player (its own master) is resolved by the
    /// host, not here. upstream: `PlayerbotAI::GetGroupMaster` / `HasRealPlayerMaster`.
    fn bot_real_player_master(&self) -> Option<UnitHandle> {
        None
    }
    fn bot_subgroup(&self) -> u8;
    fn bot_is_raid_group(&self) -> bool;
    /// Whether a real (sessioned, non-bot) human player is within `range` yards of this bot. Drives
    /// the AI LOD's "human nearby" tier by *actual* proximity rather than group membership, so a
    /// bot-only party does not classify as Active. Defaults to `false` (mock/test worlds opt out);
    /// the live map answers it from its sessioned-player set.
    fn bot_human_player_nearby(&self, _range: f32) -> bool {
        false
    }
    /// Whether a real (sessioned, non-bot) human player on the bot's map stands within `range`
    /// yards (ground distance) of the point `(x, y)` — the "would anyone see it" test for something
    /// that happens somewhere other than where the bot stands now (a ghost reviving at its graveyard
    /// or at its corpse, design D23). Defaults to `false` (mock/test worlds opt out); the live map
    /// answers it from its sessioned-player set.
    fn human_player_near_point(&self, _x: f32, _y: f32, _range: f32) -> bool {
        false
    }
    fn bot_in_guild(&self) -> bool;
    fn bot_is_guild_leader(&self) -> bool;
    fn bot_guild_id(&self) -> u32;
    fn bot_durability_pct(&self) -> u8;
    /// The durability percentage of the bot's *worst* equipped item (100 when nothing
    /// durability-bearing is equipped) — the per-item repair trigger that catches a single
    /// near-broken weapon the average hides. Defaults to 100 (nothing near-broken) for test mocks.
    fn bot_lowest_item_durability_pct(&self) -> u8 {
        100
    }
    fn bot_bag_space_pct(&self) -> u8;
    fn bot_equip_gear_score(&self) -> u32;
    fn bot_is_overworld(&self) -> bool;
    /// Unit currently wearing raid-target `icon` (0..8), or 0 when unset.
    fn bot_raid_target_icon(&self, icon: u8) -> UnitHandle;
    fn bot_map_name_lower(&self) -> String;
    fn bot_area_name_lower(&self) -> String;
    /// The bot's zone and area names as the client shows them (`("Elwynn Forest", "Goldshire")`);
    /// empty when unknown. The bot text placeholders `%zone_name` / `%area_name`.
    fn bot_zone_and_area_names(&self) -> (String, String) {
        (String::new(), String::new())
    }
    fn bot_guild_name(&self) -> String;
    fn bot_guild_rank_name(&self) -> String;
    /// Hand `amount` of `item_id` from the bot to `receiver` (a same-map guild member), bag space
    /// permitting. Returns whether the transfer happened. upstream: `GuildShareItemAction::Execute`.
    fn bot_give_shared_item(&mut self, receiver: UnitHandle, item_id: u32, amount: u32) -> bool {
        let _ = (receiver, item_id, amount);
        false
    }
    /// A pending incoming trade the bot should react to (a real player opened it and pressed Accept),
    /// or `None`. Drives the trade-familiarity reaction behind `Bt::AcceptTradeRequest`. upstream: the
    /// `TRADE_STATUS_TRADE_ACCEPT` branch of `TradeStatusAction::Execute`.
    fn bot_pending_trade_offer(&self) -> Option<BotTradeOffer> {
        None
    }
    /// Accept the bot's pending trade with `trader` (completing it) and fold `delta`
    /// (= playerMoney − botMoney) into the persistent trade-familiarity discount with that player.
    /// Returns whether the trade completed. upstream: the money branch of `TradeStatusAction::Execute`
    /// + `RandomPlayerbotMgr::AddTradeDiscount`.
    fn bot_accept_trade_add_discount(&mut self, trader: u64, delta: i32) -> bool {
        let _ = (trader, delta);
        false
    }
    /// The member count of the guild the bot has a pending invite to, or `None` when it has no
    /// pending invite. Drives the accept/decline decision. upstream: the `GetGuildIdInvited` +
    /// `Guild::GetMemberSize` reads in `GuildAcceptAction`.
    fn bot_pending_guild_invite(&self) -> Option<u32> {
        None
    }
    /// Accept the bot's pending guild invite. Returns whether the request was sent. upstream:
    /// `GuildAcceptAction` (`CMSG_GUILD_ACCEPT`).
    fn bot_accept_guild_invite(&mut self) -> bool {
        false
    }
    /// Promote guild member `name` (one rank up). Routed through the cross-map guild registry, which
    /// re-validates the bot's rights and the rank ordering. Returns whether the request was sent.
    /// upstream: `GuildPromoteAction` (`CMSG_GUILD_PROMOTE`).
    fn bot_guild_promote(&mut self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Demote guild member `name` (one rank down). Routed through the cross-map guild registry, which
    /// re-validates the bot's rights and the rank ordering. Returns whether the request was sent.
    /// upstream: `GuildDemoteAction` (`CMSG_GUILD_DEMOTE`).
    fn bot_guild_demote(&mut self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Kick guild member `name` from the bot's guild. Routed through the cross-map guild registry,
    /// which re-validates the bot's `REMOVE` right, that the target is a member, and that it is
    /// neither the bot nor the guild master. Returns whether the request was sent. upstream:
    /// `CMSG_GUILD_REMOVE` (`Guild::DelMember`).
    fn bot_guild_remove(&mut self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Transfer guild leadership to member `name`. Routed through the cross-map guild registry,
    /// which re-validates that the bot is the current leader and that the target is a member, then
    /// swaps their ranks. Returns whether the request was sent. upstream: `CMSG_GUILD_LEADER`
    /// (`Guild::SetLeader`).
    fn bot_guild_set_leader(&mut self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Invite player `name` to the bot's guild. Routed through the cross-map guild registry, which
    /// re-validates the bot's rights and the target's eligibility. Returns whether the request was
    /// sent; `false` means "suppressed, try the next candidate" — the target is not resident, or is
    /// still owed quiet from an earlier offer or a decline. upstream: `GuildInviteAction`
    /// (`CMSG_GUILD_INVITE`).
    fn bot_guild_invite(&mut self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Quest ids currently in the bot's log.
    fn bot_current_quest_ids(&self) -> OwnedList<u32>;
    /// The `(required item id, required count)` objectives of the bot's incomplete quests.
    /// upstream: the `Quest::ReqItemId/ReqItemCount` walk in `ItemUsageValue::IsNeededForQuest`.
    fn bot_incomplete_quest_req_items(&self) -> OwnedList<(u32, u32)> {
        OwnedList::empty()
    }
    /// The bot's worst-case gear repair bill (the money to reserve for repairs). upstream:
    /// `MaxGearRepairCostValue`.
    fn bot_max_repair_cost(&self) -> u32 {
        0
    }
    /// What "Repair All" would cost the bot right now (every damaged item it covers), before any
    /// reputation discount. 0 when nothing is damaged, or when the host can't tell.
    fn bot_repair_bill(&self) -> u32 {
        0
    }
    /// The cheapest single repair among the damaged items "Repair All" covers: the least a
    /// repairer visit needs to mend anything. 0 when nothing is damaged, or when the host can't
    /// tell.
    fn bot_cheapest_repair(&self) -> u32 {
        0
    }
    /// Whether crafting `spell_id` would still raise the bot's skill. upstream:
    /// `ShouldCraftSpellValue::SpellGivesSkillUp`.
    fn bot_spell_gives_skill_up(&self, _spell_id: u32) -> bool {
        false
    }
    /// Total gold to train every spell available from trainers of `trainer_type` (0 class / 1 mounts
    /// / 2 tradeskills). upstream: `TrainCostValue`.
    fn bot_train_cost(&self, _trainer_type: u8) -> u32 {
        0
    }
    /// Cheat-learn every tradeskill recipe the bot currently qualifies for, for free, and return how
    /// many were newly learned. Drives the trainer town chore (a bot standing at a profession trainer
    /// "trains up" its remaining recipes). upstream: `PlayerbotFactory::InitTradeSkills`' learn loop.
    fn learn_trainer_recipes(&mut self) -> u32 {
        0
    }
    /// The slot count of the bot's smallest equipped bag (`0` if it has a free bag slot). upstream:
    /// `ItemUsageValue::GetSmallestBagSize`.
    fn bot_smallest_bag_size(&self) -> u32 {
        0
    }
    /// The bot's sell-price multiplier as a percentage (`80..=250`, default `100`). upstream:
    /// `RandomPlayerbotMgr::GetSellMultiplier`.
    fn bot_sell_multiplier(&self) -> u32 {
        100
    }
    /// Nonzero when the bot has just leveled up this tick.
    fn bot_just_leveled(&self) -> u8;

    /// The bot's current experience points (`PLAYER_XP`). The death-count tracker watches this for
    /// progress: any change (a gain, or the wrap on level-up) resets the bot's death count. upstream:
    /// the `XpGainAction` reset of the `"death count"` AI value.
    fn bot_xp(&self) -> u32 {
        0
    }
    /// The bot's lifetime honorable-kill count. The death-count tracker watches this: each new
    /// honorable kill decrements the bot's death count by one. upstream: the `HonorGainAction`
    /// decrement of the `"death count"` AI value on `SMSG_PVP_CREDIT`.
    fn bot_honorable_kills(&self) -> u32 {
        0
    }

    /// The exit portal of the bot's instance nearest it: `(area trigger, x, y, z)` on this map, or
    /// `None` (no instance, or no exit known).
    fn bot_instance_exit(&self) -> Option<(u32, f32, f32, f32)> {
        None
    }

    /// True when the bot is inside an instance.
    fn bot_in_instance(&self) -> bool {
        self.bot_instance_id() != 0
    }
    /// Fraction of the bot's own max health, `0.0..=1.0`.
    fn bot_hp_pct(&self) -> f32 {
        self.unit_hp_pct(self.bot_self())
    }
    /// Fraction of the bot's own max mana, `0.0..=1.0`.
    fn bot_mana_pct(&self) -> f32 {
        self.unit_mana_pct(self.bot_self())
    }

    /* ── Aura queries ────────────────────────────────────────────────── */

    fn has_aura(&self, unit: UnitHandle, spell_id: SpellId) -> bool;
    fn get_aura(&self, unit: UnitHandle, spell_id: SpellId) -> Option<BotAuraInfo>;
    /// All auras on `unit`. Used for encounter phase detection and debuff tracking.
    fn get_auras(&self, unit: UnitHandle) -> AuraList;

    /* ── Threat queries ──────────────────────────────────────────────── */

    /// Full threat list on `target_unit` (e.g. boss), ordered highest→lowest.
    fn get_threat_list(&self, target_unit: UnitHandle) -> ThreatList;
    /// Threat that `from_unit` has on `target_unit`.
    fn get_unit_threat(&self, target_unit: UnitHandle, from_unit: UnitHandle) -> f32;
    /// Whether `unit` is currently fleeing (running for assistance / low-health
    /// flee). Used by the `threat` strategy to skip throttling a target that's
    /// already running away. upstream: `FLEEING_MOTION_TYPE` / `TIMED_FLEEING_MOTION_TYPE`.
    fn unit_is_fleeing(&self, _unit: UnitHandle) -> bool {
        false
    }

    /* ── Unit queries ────────────────────────────────────────────────── */

    fn unit_distance(&self, target: UnitHandle) -> f32;
    /// Whether the bot could start `spell_id` at `target` right now — the bot's
    /// `PlayerbotAI::CanCastSpell`: caster readiness (known, form, not casting, GCD, cooldowns),
    /// a valid target for the spell, line of sight, range, power cost and reagents. Facing is not
    /// part of it (the cast turns the bot). On the native world it is also `false` for a short
    /// hold after the live map refused this same cast, so a rotation falls through to its next
    /// ability instead of re-picking the refused one.
    fn can_cast(&self, spell_id: SpellId, target: UnitHandle) -> bool;
    /// Whether the live map refused a cast of `spell_id` (at any target) within the refusal hold —
    /// the cue that a local GCD this spell armed never really started. Default `false` (no apply
    /// feedback outside the native world).
    fn cast_recently_refused(&self, _spell_id: SpellId) -> bool {
        false
    }
    /// The global cooldown `spell_id` starts, in ms — `0` for an off-GCD spell (no recovery time,
    /// or an on-next-swing ability). Default: the standard 1.5 s GCD.
    /// upstream: `Player::AddGCD`'s `StartRecoveryTime` read.
    fn spell_gcd_ms(&self, _spell_id: SpellId) -> u32 {
        1_500
    }
    fn spell_cooldown_ms(&self, spell_id: SpellId) -> u32;
    fn has_los(&self, target: UnitHandle) -> bool;
    /// Maximum range in yards a cast of `spell_id` reaches (`SpellRange.dbc` max for the spell's
    /// range index). Used to reject an out-of-range candidate before committing to it — the cast
    /// itself enforces the full `CheckRange`. Defaults to unbounded for worlds that don't model
    /// spell ranges. upstream: `SpellMgr::GetSpellMaxRange`.
    fn spell_max_range(&self, _spell_id: SpellId) -> f32 {
        f32::MAX
    }
    fn get_nearby_units(&self, range: f32, hostile: bool) -> UnitList;
    /// Whether a friendly, non-player unit that is alive and below full health is
    /// within `range` yards of the bot. upstream: `RpgHealTrigger::IsActive` — the
    /// gate for a healer bot's idle `rpg heal` flourish.
    fn bot_injured_friendly_npc_nearby(&self, _range: f32) -> bool {
        false
    }
    /// Map-side inputs to `LeaveFarAwayAction::isUseful` and the `leader is afk` trigger that the
    /// per-bot tick can't derive locally (group-member safety + the leader's AFK/level/guild).
    /// `None` = not in a group / no group leader. upstream: `LeaveFarAwayAction::isUseful` +
    /// `LeaderIsAfkTrigger`.
    fn bot_leave_far_away_facts(&self) -> Option<crate::BotLeaveFarAwayFacts> {
        None
    }
    /// Fire the teleport portal `trigger` this bot has reached, entering the instance behind its
    /// master. Returns whether `trigger` was a known portal. upstream: `AreaTriggerAction`.
    fn bot_enter_area_trigger(&mut self, _trigger: u32) -> bool {
        false
    }
    /// Units that have this bot on their threat list (actual attackers).
    /// Unlike `get_nearby_units(hostile=true)`, only returns mobs fighting the bot.
    fn get_attackers(&self) -> UnitList {
        OwnedList::empty()
    }
    /// True if the bot is currently positioned in `target`'s rear arc.
    /// Used to gate abilities like Backstab that require being behind.
    fn bot_is_behind(&self, _target: UnitHandle) -> bool {
        false
    }
    /// True when the bot is on `target`'s flank — outside both the front
    /// cleave/breath cone and the rear arc. Used to position melee at the
    /// side of tail-sweeping dragons (Onyxia, Nefarian, …) where "behind"
    /// is the tail-sweep zone.
    fn bot_is_at_flank(&self, _target: UnitHandle) -> bool {
        false
    }
    /// ItemPrototype.SubClass of the weapon in `slot` (0=mainhand, 1=offhand,
    /// 2=ranged), or `u32::MAX` when empty / non-weapon. Values match
    /// `ITEM_SUBCLASS_WEAPON_*` (dagger=15, sword=7, etc.).
    fn bot_equipped_weapon_subclass(&self, _slot: u8) -> u32 {
        u32::MAX
    }
    /// Total count of `item_id` in the bot's inventory (bags, not bank).
    fn bot_item_count(&self, _item_id: ItemId) -> u32 {
        0
    }
    /// Bitmask of active totem slots (bit 0=fire, 1=earth, 2=water, 3=air).
    fn bot_active_totem_mask(&self) -> u8 {
        0
    }
    /// True if the weapon in `slot` (0=main, 1=off) has a temporary enchant.
    fn bot_weapon_enchanted(&self, _slot: u8) -> bool {
        false
    }
    /// Bitmask of ready death-knight rune slots (`WotLK` only; bits 0–5).
    fn bot_runes_ready_mask(&self) -> u8 {
        0
    }
    /// True if the bot has learned `spell_id` (`Player::HasSpell`). Does not
    /// check cooldown or power cost — use `can_cast` for full castability.
    /// Default `true` so existing mocks stay happy; real impl calls C.
    fn knows_spell(&self, _spell_id: SpellId) -> bool {
        true
    }
    /// Resolve `spell_id` to the highest rank of its spell chain the bot actually knows: returns
    /// `spell_id` unchanged if the bot knows it, otherwise the highest LOWER rank it has (so a
    /// leveling bot whose rotation asks for the max rank still casts the rank appropriate to its
    /// level), or `spell_id` unchanged if it knows no rank. Rotations cast fixed (usually max) ranks;
    /// this is the down-ranking every real caster does. Default is identity (mocks unaffected).
    fn highest_known_rank(&self, spell_id: SpellId) -> SpellId {
        spell_id
    }
    /// Look up the spell name from the server spell DB. Returns an empty
    /// string if the spell does not exist. Used by the debug monitor for
    /// human-readable logging.
    fn get_spell_name(&self, _spell_id: SpellId) -> String {
        String::new()
    }

    /* ── Pathfinding / positioning ───────────────────────────────────── */

    /// Position directly behind `target` at `distance` yards (cleave avoidance).
    fn get_behind_position(&self, target: UnitHandle, distance: f32) -> BotPosition;
    /// Nearest reachable position not in a ground hazard within `search_radius` yards.
    fn get_safe_position(&self, search_radius: f32) -> Option<BotPosition>;
    /// An enemy-aware flee destination within `min_dist` yards: the sampled nav point that
    /// maximises summed distance to nearby hostiles, so a fleeing bot runs away from the pack
    /// rather than in a blind random direction. `None` when no hostile is near or no point scores —
    /// callers fall back to [`get_safe_position`](Self::get_safe_position). Defaults to `None` for
    /// worlds without an enemy-aware nav (mocks, command harnesses).
    fn get_flee_position(&self, min_dist: f32) -> Option<BotPosition> {
        let _ = min_dist;
        None
    }
    /// Spread position: this bot is index `idx` of `total` bots spreading at `radius` around `center`.
    fn get_spread_position(
        &self,
        center: UnitHandle,
        radius: f32,
        idx: u8,
        total: u8,
    ) -> BotPosition;
    /// Returns true if the bot has line-of-sight to (x, y, z).
    fn can_reach(&self, x: f32, y: f32, z: f32) -> bool;
    /// Returns true if the bot can reach (x, y, z) via navmesh pathfinding
    /// (not just line-of-sight). More expensive than `can_reach` but
    /// respects walls, terrain boundaries, and obstacles.
    fn can_pathfind_to(&self, x: f32, y: f32, z: f32) -> bool {
        // Default: fall back to LoS check for test mocks.
        self.can_reach(x, y, z)
    }

    /// Like [`Self::can_pathfind_to`] but does a REAL navmesh corridor query (`find_path`), which
    /// needs `&mut` because it loads the destination tile. Use this to reject a travel dest that sits
    /// on a disconnected mesh pocket (no corridor) — LoS alone can't tell that apart. Default falls
    /// back to the LoS check so test mocks don't need a mesh.
    fn nav_can_pathfind_to(&mut self, x: f32, y: f32, z: f32) -> bool {
        self.can_reach(x, y, z)
    }

    /* ── Movement arbitration ──────────────────────────────────────────── */

    /// The bot's [`MovementArbiter`](crate::MovementArbiter), when this world arbitrates movement
    /// (the native world and the mock do; thin test wrappers return `None` and pass every op
    /// straight through). See [`crate::movement`].
    fn movement_arbiter(&mut self) -> Option<&mut crate::MovementArbiter> {
        None
    }

    /// Open this tick's movement window: from now until [`movement_flush`](Self::movement_flush)
    /// every movement op is buffered and only the strongest is applied.
    fn movement_begin(&mut self, now_ms: u64) {
        if let Some(arbiter) = self.movement_arbiter() {
            arbiter.begin(now_ms);
        }
    }

    /// Stamp `class` on the movement ops issued from now on; returns the previous class so the
    /// caller restores it after the code it classified.
    fn movement_set_class(&mut self, class: crate::MoveClass) -> crate::MoveClass {
        self.movement_arbiter()
            .map_or(class, |arbiter| arbiter.set_class(class))
    }

    /// Offer `goal` to the arbiter. `true` = buffered, the caller must not apply it; `false` = no
    /// window is open (or the arbiter is applying its own winner), apply it now. Every movement op
    /// of an arbitrating world starts with this.
    fn movement_intercept(&mut self, goal: crate::MoveGoal) -> bool {
        self.movement_arbiter()
            .is_some_and(|arbiter| arbiter.request(goal))
    }

    /// Close the tick's movement window and apply the winning request (if any) through the normal
    /// movement ops. Returns the goal applied.
    fn movement_flush(&mut self) -> Option<crate::MoveGoal> {
        use crate::MoveGoal;
        let moving = {
            let me = self.bot_self();
            self.unit_is_moving(me)
        };
        let goal = self.movement_arbiter()?.finish(moving)?;
        match goal {
            MoveGoal::MoveTo { x, y, z } => {
                self.move_to(x, y, z);
            }
            MoveGoal::MoveAvoiding { x, y, z, except } => {
                self.move_to_avoiding_mobs(x, y, z, except);
            }
            MoveGoal::Follow {
                target,
                dist,
                angle,
            } => {
                self.follow(target, dist, angle);
            }
            MoveGoal::Chase {
                target,
                dist,
                angle,
            } => {
                self.chase(target, dist, angle);
            }
            MoveGoal::Stop => {
                self.stop_moving();
            }
            MoveGoal::Travel { map, x, y, z } => self.set_travel_target(map, x, y, z),
        }
        if let Some(arbiter) = self.movement_arbiter() {
            arbiter.end_apply();
        }
        Some(goal)
    }

    /* ── Commands ────────────────────────────────────────────────────── */

    fn cast_spell(&mut self, spell_id: SpellId, target: UnitHandle) -> bool;
    fn cast_spell_pos(&mut self, spell_id: SpellId, x: f32, y: f32, z: f32) -> bool;
    fn move_to(&mut self, x: f32, y: f32, z: f32) -> bool;
    /// Like [`move_to`](Self::move_to), but routes around nearby hostile mob packs (the `avoid mobs`
    /// strategy). `except` is a mob to *not* route around (its handle, or `0` for none) — used when
    /// approaching a chosen grind target so the bot dodges every *other* pack but still walks up to
    /// the one it means to pull. Defaults to a plain [`move_to`](Self::move_to) — only the native
    /// world has nav. upstream: `SetAvoidAreaAction` + `GeneratePathAvoidingHazards`.
    fn move_to_avoiding_mobs(&mut self, x: f32, y: f32, z: f32, except: UnitHandle) -> bool {
        let _ = except;
        self.move_to(x, y, z)
    }
    fn follow(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool;
    /// Close on `target` in combat. What moves the bot depends on the request — see
    /// [`plan_chase`](crate::chase::plan_chase), which every implementation must route through so the
    /// mock and the live server agree:
    ///
    /// - `angle != 0` → an offset follow at `(dist, angle)` (behind / flank positioning);
    /// - front, `dist <=` [`MELEE_CHASE_MAX_DIST`](crate::chase::MELEE_CHASE_MAX_DIST) → a melee
    ///   pursuit to contact (`MoveChase` on the native world; `dist` is not an offset there);
    /// - front, longer `dist` → a ranged approach that walks to `dist - CONTACT_DISTANCE` from the
    ///   target and stops there, or — already inside that ring — does not move and returns `false`.
    ///
    /// The default has no contact mover, so it follows at `dist` for the melee case; the native world
    /// overrides that arm with a real `MoveChase`. Returns whether a move was issued.
    fn chase(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool {
        let me = self.unit_position(self.bot_self());
        let them = self.unit_position(target);
        let cur = self.unit_distance(target);
        match crate::chase::plan_chase(&me, &them, cur, dist, angle) {
            crate::chase::ChasePlan::Offset { .. } | crate::chase::ChasePlan::Contact => {
                self.follow(target, dist, angle)
            }
            crate::chase::ChasePlan::Standoff { x, y, z } => self.move_to(x, y, z),
            crate::chase::ChasePlan::InRange => false,
        }
    }
    fn stop_moving(&mut self) -> bool;
    /// Set the bot's facing angle (radians). Stops movement and sends a
    /// heartbeat so the server acknowledges the orientation immediately.
    fn set_facing(&mut self, _angle: f32) {}
    fn attack(&mut self, target: UnitHandle) -> bool;
    /// Select `target` without a melee swing — how a ranged/caster bot engages (upstream
    /// `Unit::Attack(target, meleeAttack = false)`): the selection makes it the bot's current target,
    /// which puts the bot in its combat tree, where the ranged positioning and the rotation take over.
    /// Returns whether the selection was made. Defaults to `false` for worlds without selections.
    fn select_target(&mut self, _target: UnitHandle) -> bool {
        false
    }
    fn auto_attack(&mut self, enable: bool) -> bool;
    /// Stop the bot's auto-repeat ranged attack (Auto Shot / wand Shoot), if one is running.
    fn stop_auto_shoot(&mut self) {}
    /// Ranged auto-attack (auto-repeat). Inspects the bot's ranged
    /// slot and fires the appropriate spell (Auto Shot 75 for
    /// bow/gun/crossbow, Shoot 5019 for wand) at `target`. Returns
    /// false when the bot has no ranged weapon, doesn't know the
    /// matching spell, or the cast fails. Used by the combat engage of a
    /// ranged attacker; a pull fires its class pull action through
    /// `cast_spell` instead (`playerbot::combat::pull`).
    fn auto_shoot(&mut self, _target: UnitHandle) -> bool {
        false
    }
    fn say(&mut self, msg: &str, lang: u32) -> bool;
    /// Say `msg` in the bot's current-zone General channel (joining it server-side first). Returns
    /// whether a line was dispatched (`false` when the zone is unknown, so callers can fall back to
    /// a local `say`). upstream: `BroadcastHelper::SayToGeneral`.
    fn say_general(&mut self, _msg: &str) -> bool {
        false
    }
    /// Say `msg` in a named global chat channel — `"World"` or `"LookingForGroup"` — joining it
    /// server-side first. Returns whether a line was dispatched. upstream: `SayToWorld`/`SayToLFG`.
    fn say_channel(&mut self, _channel: &str, _msg: &str) -> bool {
        false
    }
    /// `/yell` `msg` from the bot (local). Returns whether it was said. upstream: `SayToYell`.
    fn yell(&mut self, _msg: &str) -> bool {
        false
    }
    /// Say `msg` in the bot's guild chat, or `false` when it has no guild. upstream: `SayToGuild`.
    fn say_guild(&mut self, _msg: &str) -> bool {
        false
    }
    /// Say `msg` in the bot's current city Trade channel (`"Trade - <zone>"`). Only meaningful in a
    /// city. upstream: `BroadcastHelper::SayToTrade`.
    fn say_trade(&mut self, _msg: &str) -> bool {
        false
    }
    /// Whether the bot is in a capital city — gates the city-only `SAY_CITY`/`YELL_CITY`/Trade
    /// broadcast channels. upstream: `current_area->flags & AREA_FLAG_CAPITAL`.
    fn is_in_capital(&self) -> bool {
        false
    }
    /// Whisper a message directly to a specific player (`target_guid`).
    /// Used for per-command replies to the sender.
    fn whisper(&mut self, _target_guid: u64, _msg: &str) -> bool {
        false
    }
    /// PlayerBots-style `TellPlayerNoFacing` routing: broadcasts the reply to the
    /// bot's PARTY/RAID channel when it is in a group, otherwise whispers
    /// the sender. Used by [`crate::commands::reply`] so bots respond in
    /// whatever channel PlayerBots would have — group chat for group members,
    /// whisper for solo bots answering a stranger.
    fn tell_player(&mut self, _target_guid: u64, _msg: &str) -> bool {
        false
    }
    /// Addon-channel reply: send a message back over `CHAT_MSG_ADDON` /
    /// `LANG_ADDON` to the requester so the Mangosbot / `RaidControl` UI's
    /// addon-message listener consumes it. Used when the incoming command
    /// arrived via the addon wire (`#a` prefix, `SendAddonMessage("BOT",…)`,
    /// or the `debug …` shortcut). Mirrors PlayerBots `PlayerbotAI.cpp:3475-3485`.
    fn tell_addon(&mut self, _target_guid: u64, _msg: &str) -> bool {
        false
    }
    /// Broadcast an addon message to the bot's group/raid. Wire format is
    /// `"PREFIX\tBODY"` — identical to the client's `SendAddonMessage()`.
    /// Used for protocols like KLHThreatMeter.
    fn send_group_addon(&mut self, _prefix: &str, _msg: &str) -> bool {
        false
    }
    fn use_item(&mut self, item_id: ItemId, target: UnitHandle) -> bool;
    /// Use the bag item `item_id` on the bot's own equipped weapon in `hand` (`0` = main hand,
    /// `1` = off hand, as [`World::bot_weapon_enchanted`]) — a rogue applying a poison. Returns
    /// whether the use was issued. upstream: `PlayerbotAI::ImbueItem`.
    fn use_item_on_weapon(&mut self, _item_id: ItemId, _hand: u8) -> bool {
        false
    }
    /// Drink a health (`want_mana=false`) or mana (`want_mana=true`) potion from
    /// the bags when critical. Returns true if one was used.
    fn use_emergency_potion(&mut self, _want_mana: bool) -> bool {
        false
    }
    /// Equip larger bags from the backpack into empty/smaller bag slots.
    /// Returns true if any bag was equipped.
    fn equip_better_bags(&mut self) -> bool {
        false
    }
    fn taunt(&mut self, target: UnitHandle) -> bool;

    /// Teleport the bot to an absolute world position. Used by the
    /// `summon` chat command to snap the bot to the requester.
    fn teleport_to(&mut self, _map_id: u32, _x: f32, _y: f32, _z: f32, _o: f32) -> bool {
        false
    }

    /// Resolve a player GUID to its current world position. Returns
    /// `None` if the player is offline or not found. Used by the
    /// `summon` command to look up the requester's location.
    fn get_player_position(&self, _player_guid: u64) -> Option<BotPosition> {
        None
    }

    /// Full-fat summon: mirrors PlayerBots `SummonAction::Teleport` exactly
    /// (angle search + LOS check around the requester, in-place revive
    /// if the bot is dead, motion-master clear, teleport, transport
    /// re-parenting). Returns true when the bot was successfully moved.
    fn summon_to_player(&mut self, _requester_guid: u64) -> bool {
        false
    }

    /// Find the nearest hostile unit currently marked with the given raid
    /// target icon (1 = star, 2 = circle, 3 = diamond, 4 = triangle,
    /// 5 = moon, 6 = square, 7 = cross, 8 = skull). Returns `None` if
    /// no unit is marked with that icon in range.
    fn get_unit_with_raid_icon(&self, icon: u8) -> Option<UnitHandle> {
        let _ = icon;
        None
    }

    /// Assign raid target icon `icon` (0..=7, raw `Group::SetTargetIcon`
    /// indexing — star=0, circle=1, diamond=2, triangle=3, moon=4,
    /// square=5, cross=6, skull=7) to `target`. Broadcasts
    /// `MSG_RAID_TARGET_UPDATE` to every group member so Mangosbot
    /// marker UI and other clients redraw. Returns `false` when the
    /// bot is ungrouped, the icon is out of range, or the target
    /// cannot be resolved. Passing `target = 0` clears the icon.
    /// Used by `Bt::MarkRti` / `Bt::MarkRtiCc`.
    ///
    /// GOTCHA: this uses 0..=7 indexing (raw `Group::SetTargetIcon`), while
    /// [`Self::get_unit_with_raid_icon`] and every user-facing path (`rti`,
    /// `rti_icon_name`, `BotSettings::preferred_rti_icon`) use 1..=8 — the BT
    /// handlers translate at the boundary. Keep the two straight: indexing the
    /// 8-slot marker array with a 1..=8 icon silently loses the skull off the
    /// end and returns the next mark up for everything else.
    fn group_set_target_icon(&mut self, _target: UnitHandle, _icon: u8) -> bool {
        false
    }

    /// Say `msg` to the bot's group: party chat (raid chat in a raid group). With `warning` the
    /// line goes out as a raid warning where the bot may send one (a raid's leader or assistant),
    /// and as the ordinary group line otherwise. Returns whether a line was dispatched (`false`
    /// when the bot is ungrouped). The dungeon coordinator's leader voice speaks through this
    /// (`docs/design/bot-role-and-raid-coordination.md` D12).
    fn group_say(&mut self, _msg: &str, _warning: bool) -> bool {
        false
    }

    /// Start a ready check for the bot's group — a leader / assistant action (the server refuses
    /// it otherwise). Returns whether the request was dispatched. upstream: the leader branch of
    /// `MSG_RAID_READY_CHECK`.
    fn start_ready_check(&mut self) -> bool {
        false
    }

    /* ── Group / raid ────────────────────────────────────────────────── */

    fn group_get_tank(&self) -> Option<UnitHandle>;
    fn group_get_healer(&self) -> Option<UnitHandle>;
    fn group_get_role(&self, member: UnitHandle) -> BotRole;

    /* ── Death / resurrection ───────────────────────────────────────── */

    fn accept_resurrect(&mut self) -> bool {
        false
    }
    fn get_corpse_position(&self) -> Option<BotPosition> {
        None
    }
    /// Where the bot's corpse lies, on whichever map that is (`map_id` set) — unlike
    /// [`get_corpse_position`](Self::get_corpse_position), which sees only a body on the bot's own
    /// map. A ghost released out of an instance stands on the continent while its body lies inside.
    /// upstream: `Player::GetCorpse` (`FindCorpseAction`'s `corpsePos`, map included).
    fn corpse_location(&self) -> Option<BotPosition> {
        None
    }
    /// The graveyard the bot's ghost released to — for weighing corpse-run vs. graveyard res when
    /// enemies are near. upstream: `BestGraveyardValue`. `None` when alive or unresolved.
    fn bot_graveyard_position(&self) -> Option<BotPosition> {
        None
    }
    fn use_spirit_healer(&mut self) -> bool {
        false
    }
    /// In-place revive at full HP — used by the `summon` command when the
    /// bot is being teleported while dead, mirroring PlayerBots'
    /// `SummonAction::Teleport` behavior (revive → spawn corpse bones →
    /// teleport). Returns false if the bot is already alive.
    fn resurrect_self(&mut self) -> bool {
        false
    }

    /// Release the spirit — become a ghost at the nearest graveyard so the bot
    /// can corpse-run back. Returns true if it released this call (false if
    /// already a ghost or still alive).
    fn release_spirit(&mut self) -> bool {
        false
    }

    /// Reclaim the corpse — if a ghost standing on its own corpse, resurrect
    /// there (no sickness). Returns true if it reclaimed.
    fn reclaim_corpse(&mut self) -> bool {
        false
    }

    /// A ghost in a death loop takes its hearth home (a ready Hearthstone's cooldown starts and the
    /// ghost moves to its home bind). Returns whether it went or, where queued, was asked to.
    fn ghost_hearth(&mut self) -> bool {
        false
    }

    /* ── Mount ──────────────────────────────────────────────────────── */

    fn is_mounted(&self) -> bool {
        false
    }
    fn mount_up(&mut self) -> bool {
        false
    }
    fn dismount(&mut self) -> bool {
        false
    }
    /// Whether the bot is standing inside an indoor WMO group. `&mut self` because the nav query
    /// lazily loads the terrain tile it tests against.
    fn is_indoor(&mut self) -> bool {
        false
    }

    /* ── Loot ───────────────────────────────────────────────────────── */

    fn get_nearby_lootable(&self, _range: f32) -> UnitList {
        OwnedList::empty()
    }
    fn open_loot(&mut self, _target: UnitHandle) -> bool {
        false
    }
    fn take_all_loot(&mut self) -> bool {
        false
    }
    /// The takeable items in the bot's open loot window, for selective looting. upstream: the
    /// loot-item enumeration in `StoreLootAction::Execute`.
    fn bot_loot_slots(&self) -> OwnedList<BotLootSlot> {
        OwnedList::empty()
    }
    /// Take one item `slot` from the open loot window. upstream: `HandleAutostoreLootItemOpcode`.
    fn bot_take_loot_slot(&mut self, _slot: u8) -> bool {
        false
    }
    /// Take the money and close the open loot window (selective companion to [`Self::take_all_loot`]).
    /// upstream: `HandleLootMoneyOpcode` + `HandleLootReleaseOpcode`.
    fn bot_finish_looting(&mut self) -> bool {
        false
    }

    /* ── NPC interaction ────────────────────────────────────────────── */

    fn get_nearby_npcs(&self, _range: f32, _npc_flags: u32) -> UnitList {
        OwnedList::empty()
    }
    fn interact_npc(&mut self, _npc: UnitHandle) -> bool {
        false
    }
    fn repair_all(&mut self) -> bool {
        false
    }
    fn sell_grey_items(&mut self) -> bool {
        false
    }
    /// Sell every vendor-bound stack (grey junk + unwanted low green gear) to a nearby vendor, per the
    /// shared town-economy policy — the wider "offload loot" pass a bot runs on a town trip, holding
    /// back everything the auction pass will list. Returns whether anything was sold.
    fn vendor_sell_junk(&mut self) -> bool {
        false
    }
    fn has_sellable_items(&self) -> bool {
        false
    }
    fn get_durability_pct(&self) -> f32 {
        1.0
    }

    /* ── Quest ──────────────────────────────────────────────────────── */

    fn get_quest_log(&self) -> QuestLog {
        OwnedList::empty()
    }
    /// A clickable quest chat link (`|Hquest:…|h[Title]|h|r`) for `quest_id`, or empty when the
    /// quest template is unknown. Used to advertise a quest in idle chatter. upstream:
    /// `ChatHelper::formatQuest`.
    fn quest_link(&self, _quest_id: u32) -> String {
        String::new()
    }
    /// A chat link for a random crafting-reagent (trade-goods) item to suggest grinding, or empty
    /// when none are available. `seed` selects the item. upstream:
    /// `SuggestWhatToDoAction::grindMaterials`.
    fn random_trade_good_link(&self, _seed: u64) -> String {
        String::new()
    }
    /// `(item_link, formatted_price)` for a non-soulbound trade good in the bot's bags to advertise
    /// for sale, or `None` when it carries none. `seed` selects the item. upstream:
    /// `SuggestTradeAction::Execute`.
    fn sell_suggestion(&self, _seed: u64) -> Option<(String, String)> {
        None
    }
    /// A chat link for a random item in the bot's bags (the toxic-suggestion item filler), or empty
    /// when it has none. `seed` selects the item. upstream: `%random_inventory_item_link`.
    fn random_item_link(&self, _seed: u64) -> String {
        String::new()
    }
    fn accept_all_quests(&mut self, _npc: UnitHandle) -> bool {
        false
    }

    /// True if `npc` has at least one quest the bot can accept right now
    /// (eligible + room in the log) — so the AI doesn't walk to an exhausted
    /// quest giver.
    fn npc_has_available_quest(&self, _npc: UnitHandle) -> bool {
        false
    }

    /// True if `npc` accepts the turn-in for `quest_id` — so the AI hands a
    /// completed quest in at the RIGHT npc instead of the nearest quest giver.
    fn npc_can_turn_in_quest(&self, _npc: UnitHandle, _quest_id: u32) -> bool {
        false
    }
    fn turn_in_quest(&mut self, _npc: UnitHandle, _quest_id: u32) -> bool {
        false
    }
    /// Use a nearby gameobject that satisfies a "use object" objective of one
    /// of the bot's incomplete quests. Returns true if one was used.
    fn use_nearby_quest_object(&mut self, _range: f32) -> bool {
        false
    }
    /// Nearest gameobject container (chest/box) within `range` whose loot holds
    /// a still-needed quest item ("collect from container"). Returns
    /// `Some((guid, x, y, z))` or `None`.
    fn nearest_quest_container(&self, _range: f32) -> Option<(u64, f32, f32, f32)> {
        None
    }
    /// Loot a gameobject container by guid (must be in interaction range):
    /// grants the still-needed quest items it can drop and deactivates it.
    fn loot_gameobject(&mut self, _go_guid: u64) -> bool {
        false
    }
    /// Talk to a nearby friendly creature that satisfies a "speak to" objective
    /// of one of the bot's incomplete quests. Returns true if one was talked to.
    fn talk_to_nearby_quest_npc(&mut self, _range: f32) -> bool {
        false
    }
    /// True if `entry` is a creature the bot still needs to kill for an
    /// incomplete quest objective.
    fn is_quest_objective_creature(&self, _entry: u32) -> bool {
        false
    }

    /// Handle of a nearby creature actively escorting the bot for an
    /// incomplete escort quest, or `0`. The bot follows it so the escort
    /// keeps progressing; combat handles ambushes.
    fn active_escort_npc(&self) -> UnitHandle {
        0
    }

    /// Greet a nearby real (non-bot) player the bot hasn't greeted while they stayed nearby: face
    /// them, `/hello` at them, and `/say` `line` (nothing when empty). The caller throttles this.
    /// Returns true if a human was greeted. upstream: `GreetAction::Execute`.
    fn bot_greet_nearby_player(&mut self, _line: &str) -> bool {
        false
    }

    /// Sit down (`1`), stand up (`0`), sleep (`3`) or kneel (`8`). Returns whether it was applied.
    /// upstream: `Unit::SetStandState`.
    fn set_stand_state(&mut self, _state: u8) -> bool {
        false
    }

    /* ── Unit queries (extended) ────────────────────────────────────── */

    /// Whether the bot may PICK `target` on its own: [`can_attack`](Self::can_attack), not a
    /// critter, and — for a neutral (yellow) unit — only once it is fighting the bot or its group.
    /// The target pickers (assist, RTI, adds, crowd-control victims) use this; grinding and explicit
    /// orders, which may open on an uninvolved neutral mob, use [`can_attack`](Self::can_attack).
    /// upstream: `AttackersValue::IsValid` (an NPC must be `InCombat` with the bot).
    fn is_attackable(&self, _target: UnitHandle) -> bool {
        false
    }
    /// Whether `target` is a valid unit for the bot to attack at all — alive, not friendly (neutral
    /// passes), not barred by its unit flags, not evading, and not held by a crowd control damage
    /// would break (a bot never breaks its group's sheep / sap / shackle). An existing focus that
    /// stops passing this is dropped. upstream: `PossibleTargetsValue::IsValid` +
    /// `AttackersValue::IsValid` + `PossibleAttackTargetsValue::HasBreakableCC`.
    fn can_attack(&self, _target: UnitHandle) -> bool {
        false
    }
    fn get_unit_level(&self, _target: UnitHandle) -> u8 {
        0
    }
    fn is_casting_interruptible(&self, _target: UnitHandle) -> bool {
        false
    }
    /// Whether `target` is mid-cast on a positive (heal/buff) spell — the enemy-healer interrupt
    /// check. upstream: the `IsPositiveSpell(GetCurrentSpell(...))` test in `EnemyHealerTargetValue`.
    fn is_casting_positive(&self, _target: UnitHandle) -> bool {
        false
    }
    /// `target`'s model bounding radius (a creature's, or the default world-object size). A melee bot
    /// backs out when it is standing inside this radius. upstream: `WorldObject::GetObjectBoundingRadius`.
    fn unit_bounding_radius(&self, _target: UnitHandle) -> f32 {
        0.0
    }
    /// Whether a humanoid/undead corpse lies within 5y — the prerequisite for Cannibalize.
    /// upstream: the `nearest corpses` proximity/creature-type check in `CannibalizeTrigger`.
    fn cannibalize_corpse_nearby(&self) -> bool {
        false
    }
    /// The first living party member within `range` whose bags hold none of `item_ids` (`0` if
    /// none) — e.g. a member missing conjured food/water. upstream: `PartyMemberWithoutItemValue`.
    fn party_member_lacking_item(&self, _item_ids: &[u32], _range: f32) -> UnitHandle {
        0
    }
    /// A unit's creature elite rank (`0` normal … `3` world boss; `0` for players). Used to avoid
    /// grinding mobs above the bot's weight. upstream: `CreatureInfo::Rank`.
    fn unit_creature_rank(&self, _target: UnitHandle) -> u8 {
        0
    }
    /// The live creatures that would join a fight with `target` the moment it is pulled: its
    /// creature-linking aggro mates and the rest of a spawn group that aggroes together. Empty for a
    /// lone spawn, a player or an unknown unit. A solo wild bot never pulls a mob that has any
    /// (design D23). upstream: `CreatureLinkingHolder::DoCreatureLinkingEvent` (`LINKING_EVENT_AGGRO`)
    /// + `CreatureGroup::TriggerLinkingEvent`.
    fn unit_pack_mates(&self, _target: UnitHandle) -> UnitList {
        OwnedList::empty()
    }
    /// How close (yards, centre to centre) this bot may come to `unit` before `unit` aggroes on
    /// sight: its level-scaled aggro distance against the bot plus both bodies' bounding radii. `0`
    /// for anything that would not aggro on sight (a player, a friendly or neutral creature, a
    /// service NPC, a corpse). A solo wild bot keeps out of these rings while it waits, rests or
    /// revives (design D23). upstream: `Unit::GetAttackDistance`, as `WorldPosition::getUnitsAggro`
    /// reads it.
    fn unit_aggro_reach(&self, _unit: UnitHandle) -> f32 {
        0.0
    }
    /// Whether this bot stands fully submerged in water or ocean (its breath running out; it drowns
    /// once it is). upstream: `TerrainInfo::IsUnderWater`.
    fn self_under_water(&self) -> bool {
        false
    }
    /// The live creatures standing within `radius` yards (ground) of `(x, y, z)` that would aggro
    /// this bot on sight ([`World::unit_aggro_reach`] `> 0`), read off the map: no line-of-sight
    /// filter and no bot-centred range, unlike the cached nearby scan — so the mobs of a camp 100
    /// yards off, or inside a mine, are all there. upstream: `WorldPosition::getUnitsAggro`.
    fn aggro_units_near(&self, _x: f32, _y: f32, _z: f32, _radius: f32) -> UnitList {
        OwnedList::empty()
    }
    /// A walkable point within `radius` yards of `(x, y, z)`, nearest the bot, that no hostile
    /// creature's aggro reach plus `margin` covers — the bot's own position when that is already
    /// clear; `None` when no clear point was found. upstream: `FleeManager` as `FindCorpseAction`
    /// uses it ("moving to revive some where safe").
    fn safe_spot_near(
        &self,
        _x: f32,
        _y: f32,
        _z: f32,
        _radius: f32,
        _margin: f32,
    ) -> Option<BotPosition> {
        None
    }
    /// Rebind the hearthstone at a nearby innkeeper when the current home is far away (recall near
    /// where the bot operates); returns whether it rebound. upstream: `RpgHomeBindTrigger`.
    fn rebind_home_at_inn(&mut self) -> bool {
        false
    }
    /// Fire a non-teleport DBC area trigger the bot just entered (exploration credit + tavern rest);
    /// returns whether one fired. upstream: `AreaTriggerAction`.
    fn activate_area_trigger_here(&mut self) -> bool {
        false
    }
    /// If grouped and a workable gathering node is in sight, ping the party minimap at it and say a
    /// heads-up; returns whether it called one out. upstream: `RevealGatheringItemAction`.
    fn reveal_gathering_node(&mut self) -> bool {
        false
    }
    /// Untick the at-war flag on factions the bot is needlessly at-war with; returns whether it
    /// cleared any. upstream: `AtWarTrigger` → `NoWarStrategy`.
    fn clear_unneeded_at_war(&mut self) -> bool {
        false
    }
    /// Coarse category for `target`:
    /// 0 = other/unknown, 1 = player, 2 = pet, 3 = critter.
    fn unit_kind(&self, _target: UnitHandle) -> u8 {
        0
    }

    /* ── Pet management ─────────────────────────────────────────────── */

    fn has_pet(&self) -> bool {
        false
    }
    fn pet_is_alive(&self) -> bool {
        false
    }
    /// The bot's active combat pet as a targetable handle (`0` when none), for heal/buff targeting.
    /// upstream: `PetTargetValue`.
    fn pet_handle(&self) -> UnitHandle {
        0
    }
    /// The active combat pet of an arbitrary friendly unit `owner` (`0` when it has none), so
    /// party-buff selection can buff a grouped hunter/warlock's pet — upstream's `FindPartyMember`
    /// checks each `player->GetPet()`. Never a vanity/mini-pet.
    fn unit_pet_handle(&self, _owner: UnitHandle) -> UnitHandle {
        0
    }
    fn pet_happiness(&self) -> u8 {
        3
    } // 1=unhappy, 2=content, 3=happy
    fn pet_health_pct(&self) -> u8 {
        0
    } // 0..100, 0 if no pet or dead
    fn revive_pet(&mut self) -> bool {
        false
    }
    fn feed_pet(&mut self) -> bool {
        false
    }
    /// Command the bot's pet to attack `target` (PlayerBots AttackAction). Returns
    /// false if the pet is passive/absent or already on that victim.
    fn pet_attack(&mut self, _target: UnitHandle) -> bool {
        false
    }
    /// The bot's active pet's reaction stance, or `None` when it has no pet. upstream:
    /// `CreatureAI::GetReactState`, read by `PullStartAction` to restore it after the pull.
    fn pet_react_state(&self) -> Option<crate::PetReactState> {
        None
    }
    /// Set the bot's active pet's reaction stance. Returns whether the bot has a pet to set. Only
    /// the stance changes; the pet keeps what it is doing. upstream: `CreatureAI::SetReactState`, as
    /// `PullStartAction` (passive for the pull) and `PullEndAction` (restore) call it.
    fn set_pet_react_state(&mut self, _state: crate::PetReactState) -> bool {
        false
    }
    /// Command the bot's pet to cast `spell_id` on `target` (e.g. Felhunter
    /// Spell Lock). Returns false if the pet is absent/dead, doesn't know the
    /// spell, it's on cooldown, or `CheckCast` rejects it.
    fn cast_pet_spell(&mut self, _spell_id: SpellId, _target: UnitHandle) -> bool {
        false
    }

    /* ── Dispel / party aura queries ────────────────────────────────── */

    /// Find a group member with a dispellable debuff that this bot can remove.
    /// Returns (`member_handle`, `debuff_spell_id`).
    ///
    /// `dispel_mask` restricts the search to specific schools. It's a
    /// bitmask over `DispelType` values — bit 1 = magic, bit 2 = curse,
    /// bit 3 = disease, bit 4 = poison (matching `1 << DispelType`).
    /// Passing `0` means "any school the bot can dispel" (the PlayerBots
    /// `DispelTrigger` default).
    fn find_dispellable_target(&self, _dispel_mask: u8) -> Option<(UnitHandle, SpellId)> {
        None
    }

    /// Find a dead group member that can be resurrected.
    fn find_dead_party_member(&self) -> Option<UnitHandle> {
        None
    }

    /// Return the item id of the first usable potion in the bot's bags
    /// matching `category`, or `ItemId(0)` if none. `category`: 0 = buff
    /// potion (stat/damage elixirs), 1 = utility potion (free action,
    /// invulnerability, swiftness). Healing/mana potions are not covered
    /// here — they're selected via `factory_pick_potion_for_level`.
    fn find_potion_in_bags(&self, _category: u8) -> ItemId {
        ItemId(0)
    }

    /// The buff consumables in the bot's bags it could use now, as `(kind, item id)` sorted by
    /// kind: `0` elixir, `1` flask, `2` scroll, `3` food, `4` weapon enchant. Ones whose buff the
    /// bot already wears are left out. upstream: `BuffAction`'s `FindBuffVisitor`.
    fn bot_buff_items(&self) -> Vec<(u8, u32)> {
        Vec::new()
    }

    /// The lootable objects within `range` the bot could open now (spawned chests, herb nodes and
    /// veins whose lock it can work), nearest first, as `(handle, entry, name, distance)`.
    /// upstream: `SurveyAction`'s scan kept to `LootObject::IsLootPossible`.
    fn bot_collectables_near(&self, _range: f32) -> Vec<(u64, u32, String, f32)> {
        Vec::new()
    }

    /// Find the best food or drink in the bot's bags for its level.
    /// `category`: 11 = food (HP regen), 59 = drink (mana regen).
    /// Returns `ItemId(0)` if nothing suitable found.
    fn find_food_drink_in_bags(&self, _category: u32) -> ItemId {
        ItemId(0)
    }

    /// Whether the bot's last death was to a player (a `PvP` death).
    fn bot_died_to_player(&self) -> bool {
        false
    }

    /// How many food (`category == 11`) or drink (`category == 59`) items the bot carries.
    fn food_drink_count(&self, _category: u32) -> u32 {
        0
    }

    /// The food or drink `vendor` sells that suits the bot, as `(item, buy_count, buy_price)` per
    /// purchase click: unlimited and unconditional rows only, the best tier the bot's level allows.
    fn vendor_food_drink(&self, _vendor: UnitHandle, _category: u32) -> Option<(u32, u32, u32)> {
        None
    }

    /// The nearest living trainer of the bot's own class within `range`, if any.
    fn class_trainer_near(&self, _range: f32) -> Option<UnitHandle> {
        None
    }

    /// Buy, from the class or profession trainer `trainer` (within interaction range), every spell
    /// the bot can learn and pay for while keeping `reserve` copper: damage spells first, then heals,
    /// then the rest; never a new primary profession. The bot pays the trainer's price for each. Returns the copper spent where the host
    /// applies it at once, `0` where it is queued.
    fn train_at(&mut self, _trainer: UnitHandle, _reserve: u32) -> u32 {
        0
    }

    /// True when the bot's shared potion item cooldown (category 4) is
    /// ready. Cheap gate to run before `UseBuffPotion` action leaves
    /// enter the cast path. Defaults to `true` so stubs don't block
    /// strategies that never actually query it.
    fn potion_cooldown_ready(&self) -> bool {
        true
    }

    /* ── Social / group actions (11i) ──────────────────────────────────── */

    /// Accept a pending group/raid invitation. Returns false when no
    /// invite is pending.
    fn accept_group_invite(&mut self) -> bool {
        false
    }
    /// Notify the host that the bot just transitioned into a *new* group, so it can adopt the new
    /// group's raid lock (drop the bot's own saved raid binds that aren't on its current map).
    /// Called exactly once per join, not per tick — see `BotState::refresh_group_membership`.
    /// upstream: `AcceptInvitationAction` → `ResetRaidsAction`. Defaults to a no-op for mocks.
    fn note_group_joined(&mut self) {}

    /// This bot's group leader's current location `(map_id, position)` — a human or a bot leader —
    /// resolved even when the leader is on another map. Unlike `unit_position(master)` (which falls
    /// back to the bot's own spot for an off-map unit), this returns the leader's TRUE map+position,
    /// so `tick_follow` can route a cross-map journey to them. `None` means the position is unknown
    /// right now (no leader, the leader is offline, or mid-transfer) — wait, never guess. Defaults to
    /// `None` for mocks. upstream: `GetGroupMaster()->GetPosition()` (free in single-process).
    fn master_location(&self) -> Option<(u32, BotPosition)> {
        None
    }
    /// Where to head instead of the master's own position — its corpse while it is dead (and the bot
    /// alive), its landing point while it flies, or a travelling bot master's destination — or
    /// `None` to follow the master itself. Only resolved for a master on the bot's map. Defaults to
    /// `None` for mocks. upstream: the corpse / `IsTaxiFlying` / `"last long move"` arms of
    /// `MovementAction::Follow`.
    fn master_follow_aim(&self) -> Option<FollowAim> {
        None
    }
    /// The notices the core holds for this bot past sequence number `after`, oldest first — a door
    /// that refused it, a master it saw step through a portal. A read-only poll: the brain keeps the
    /// last `seq` it handled and decides whether to speak. Defaults to none for mocks.
    fn bot_notices(&self, _after: u64) -> Vec<BotNotice> {
        Vec::new()
    }
    /// Leave the bot's current group/raid.
    fn leave_group(&mut self) -> bool {
        false
    }
    /// Accept a pending ready check.
    fn accept_ready_check(&mut self) -> bool {
        false
    }
    /// Accept a pending trade window.
    fn accept_trade(&mut self) -> bool {
        false
    }
    /// Accept an incoming duel request (`duel_state` == 1).
    fn accept_duel(&mut self) -> bool {
        false
    }
    /// Decline an incoming duel request.
    fn decline_duel(&mut self) -> bool {
        false
    }
    /// Accept a pending warlock/meeting-stone summon.
    fn accept_summon(&mut self) -> bool {
        false
    }
    /// The summoner of the bot's pending summon offer and whether they are a GM, or `None` when no
    /// offer is pending. upstream: the summoner guid `SMSG_SUMMON_REQUEST` carries.
    fn pending_summoner(&self) -> Option<(UnitHandle, bool)> {
        None
    }
    /// Interact with a nearby meeting stone and queue for summoning.
    fn use_meeting_stone(&mut self) -> bool {
        false
    }

    /* ── PvP / duel / faction (11d) ──────────────────────────────────── */

    /// True when the bot currently has the `PvP` flag set
    /// (`Player::IsPvP`). Used by `PvpFlagged` BT condition to gate
    /// PvP-only strategies.
    fn is_pvp_flagged(&self) -> bool {
        false
    }

    /// Encoded duel state: `0` = no active duel, `1` = challenged /
    /// countdown (request pending, fight hasn't started), `2` = in
    /// progress (`DuelInfo::startTime > 0`). Direction (sender vs
    /// receiver) is intentionally collapsed — strategies only care
    /// whether a fight is about to happen or already happening.
    fn duel_state(&self) -> u8 {
        0
    }

    /// The opponent in the bot's in-progress duel (`0` when not dueling). PvP target selection
    /// prioritises it — a dueller stays same-faction, so the opponent is not in the hostile scan.
    /// upstream `EnemyPlayerValue`: `bot->duel->opponent` is returned first.
    fn bot_duel_opponent(&self) -> UnitHandle {
        0
    }

    /// The bot's reputation rank with `faction_id`, as `ReputationRank`
    /// (0=hated .. 7=exalted). Returns `3` (neutral) when the bot has
    /// no record for the faction — mirrors the client default — and
    /// `255` when the faction id doesn't exist in the DBC.
    fn reputation_rank(&self, _faction_id: u32) -> u8 {
        3
    }

    /* ── Battleground ───────────────────────────────────────────────── */

    /// True if the bot is currently in a battleground instance.
    fn is_in_battleground(&self) -> bool {
        false
    }
    /// True if the bot is waiting in any battleground queue — the `LeaveFarAway` gate keeps a queued
    /// bot in its group for the pop. upstream: `Player::InBattleGroundQueue`.
    fn bot_in_battleground_queue(&self) -> bool {
        false
    }
    /// Whether `spell_id` applies the fear aura — the predicate the reactive Fear Ward uses to spot
    /// an enemy mid-fear-cast. upstream: the `SPELL_AURA_MOD_FEAR` effect scan.
    fn spell_applies_fear(&self, _spell_id: u32) -> bool {
        false
    }
    /// A rooted/snared group member (self included) for the paladin's Blessing of Freedom, or `0`.
    /// upstream: `PartyMemberToRemoveRoots`.
    fn bot_rooted_party_member(&self) -> UnitHandle {
        0
    }
    /// BG type: 1=AV, 2=WSG, 3=AB. 0 if not in BG.
    fn battleground_type(&self) -> u8 {
        0
    }
    /// Get the position of a nearby capturable BG objective (flag, base).
    fn get_bg_objective(&self) -> Option<BotPosition> {
        None
    }
    /// Interact with a BG objective (pick up flag, capture base).
    fn capture_bg_objective(&mut self) -> bool {
        false
    }
    /// When this bot carries the enemy flag in Warsong Gulch, its own base flag-stand position to run
    /// the flag to (the capture area-trigger sits there). `None` when not in WSG or not carrying.
    /// upstream: `FlagCarrierValue` + the `WS_FLAG_POS_*` home.
    fn bot_wsg_carry_home(&self) -> Option<BotPosition> {
        None
    }
    /// The AB/AV nodes this bot's team and `role` should contest or defend, as `(node index, banner
    /// position)` (defenders hold neutral/friendly/under-assault nodes, attackers push
    /// neutral/under-assault/enemy nodes). Empty outside a node BG. The caller does the
    /// sticky-objective pick. upstream: the AB/AV arms of `BGTactics::selectObjective`.
    fn bot_bg_valid_nodes(&self, role: u8) -> Vec<(u32, BotPosition)> {
        let _ = role;
        Vec::new()
    }
    /// In Warsong Gulch, the position to move to to escort our own flag carrier or hunt the enemy
    /// carrier (`supporter` = `bg role < 4`). `None` outside WSG, when carrying, or with no carrier to
    /// escort/hunt. upstream: the WSG flag-carrier branch of `BGTactics::selectObjective`.
    fn bot_wsg_flag_carrier_target(&self, supporter: bool) -> Option<BotPosition> {
        let _ = supporter;
        None
    }
    /// In Alterac Valley, the bot's highest-priority endgame objective position (`role` = bg role):
    /// rush the enemy general once its towers are down, rally on / attack the enemy captain
    /// (non-supporters), or contest a nearby Snowfall graveyard (supporters). `None` outside AV or
    /// with no endgame objective, so the caller falls through to the node rotation. upstream:
    /// `BGTactics::SelectAvObjective{Alliance,Horde}`.
    fn bot_av_endgame_target(&self, role: u8) -> Option<BotPosition> {
        let _ = role;
        None
    }
    /// Get nearby enemy players within range.
    fn get_nearby_enemies(&self, _range: f32) -> UnitList {
        OwnedList::empty()
    }

    /* ── RPG / social ───────────────────────────────────────────────── */

    /// Get a random navigable point near the bot within range.
    fn get_random_point_nearby(&self, _range: f32) -> Option<BotPosition> {
        None
    }
    /// Play an emote (wave, bow, dance, etc.).
    fn emote(&mut self, _emote_id: u32) -> bool {
        false
    }
    /// Get nearby friendly NPCs to gossip with (non-vendor, non-quest).
    fn get_nearby_gossip_npcs(&self, _range: f32) -> UnitList {
        OwnedList::empty()
    }

    /* ── Gathering (mining, herbalism, skinning) ────────────────────── */

    /// True if the bot has any gathering profession (mining, herbalism, skinning).
    fn has_gathering_skill(&self) -> bool {
        false
    }
    /// Get nearby gatherable game objects (ore veins, herb nodes) or skinnable corpses.
    fn get_nearby_gatherables(&self, _range: f32) -> GatherableList {
        OwnedList::empty()
    }
    /// Drive one tick of gathering herb/mining node `handle`: `0` the bot can't work it, `1`
    /// gathering is in progress (an animated cast is running, shown to a nearby player), `2` the node
    /// was gathered (loot taken, skill checked, node depleted / vein refilled).
    fn gather_node(&mut self, _handle: u64) -> u32 {
        0
    }
    /// Skinnable corpses (dead creatures with hide the bot's skill can take) within range.
    fn get_nearby_skinnables(&self, _range: f32) -> GatherableList {
        OwnedList::empty()
    }
    /// Drive one tick of skinning corpse `handle`: `0` can't skin it, `1` skinning in progress (an
    /// animated cast is running, shown to a nearby player), `2` skinned (loot taken, skill checked).
    fn skin_corpse(&mut self, _handle: u64) -> u32 {
        0
    }
    /// Distance to a game object handle.
    fn gameobject_distance(&self, _handle: u64) -> f32 {
        f32::MAX
    }
    /// Position of a game object handle.
    fn gameobject_position(&self, _handle: u64) -> BotPosition {
        BotPosition::default()
    }
    /// Find the nearest spawned `GameObject` with `entry` within `range` yards.
    /// Returns the packed GUID, or `None` if no matching GO is in range.
    /// Used by instance FSMs for mechanics like BWL Suppression Devices and
    /// MC pre-Majordomo rune dousing.
    fn nearby_gameobject_by_entry(&self, _entry: u32, _range: f32) -> Option<u64> {
        None
    }
    /// Every spawned `GameObject` of `entry` within `range` yards as `(guid, position)` — the live
    /// hazards of that type the bot can see, cached into its hazard memory by the registration leaf.
    /// upstream: `CloseToGameObjectHazardTrigger::GetPossibleHazards`.
    fn gameobject_hazards_by_entry(&self, _entry: u32, _range: f32) -> Vec<(u64, BotPosition)> {
        Vec::new()
    }
    /// Invoke `GameObject::Use(Player*)` on `handle`. Returns `false` if the
    /// handle no longer resolves to a spawned GO.
    fn use_gameobject(&mut self, _handle: u64) -> bool {
        false
    }
    /// Convenience wrapper: true if the bot holds at least one `item_id` in
    /// backpack or carried bags (excludes bank). Default impl calls
    /// [`Self::item_count_in_bags`] so FFI mocks only need to stub the
    /// underlying count method.
    fn has_item(&self, item_id: ItemId) -> bool {
        self.item_count_in_bags(item_id) > 0
    }

    /* ── Factory: inventory mutation ─────────────────────────────────── */

    /// Destroy every equipped item plus every item in backpack + carried bags.
    /// Bank contents are left intact. Used by the factory before re-rolling gear.
    fn inventory_destroy_equipped_and_bags(&mut self) {}

    /// Destroy every item the bot owns (equipped, bags, and bank).
    fn inventory_destroy_all(&mut self) {}

    /// Return how many of `item_id` the bot holds in backpack + carried bags
    /// (excludes bank). Used by factory restock checks.
    fn item_count_in_bags(&self, _item_id: ItemId) -> u32 {
        0
    }

    /// Add `count` of `item_id` to the bot's bags. Returns the number actually
    /// added (may be less than requested if bags are full).
    fn inventory_add_item(&mut self, _item_id: ItemId, _count: u32) -> u32 {
        0
    }

    /// Max stack size for `item_id` (1 if the item prototype is unknown).
    fn item_max_stack_size(&self, _item_id: ItemId) -> u32 {
        1
    }

    /* ── Factory: consumable selection ────────────────────────────────── */

    /// Pick a potion item ID appropriate for `level` and spell effect
    /// (10 = `SPELL_EFFECT_HEAL`, 30 = `SPELL_EFFECT_ENERGIZE`). Returns 0 if
    /// no suitable potion exists for that level/effect.
    fn factory_pick_potion_for_level(&self, _level: u32, _effect: u32) -> ItemId {
        ItemId::NONE
    }

    /// Pick a food item ID appropriate for `level` and food category
    /// (11 = food, 59 = drink). Returns 0 if none.
    fn factory_pick_food_for_level(&self, _level: u32, _category: u32) -> ItemId {
        ItemId::NONE
    }

    /* ── RNG ─────────────────────────────────────────────────────────── */

    /// Uniform random integer in `[min, max]` (inclusive).
    fn random_u32(&self, _min: u32, _max: u32) -> u32 {
        0
    }

    /* ── Factory: progression wipe ───────────────────────────────────── */

    /// Zero out one trade skill on the bot. Called from the factory when
    /// re-rolling a bot's trade professions.
    fn bot_clear_skill(&mut self, _skill_id: u32) {}

    /// Reset the bot's spellbook to the class's starter spells
    /// (removes all learned spells except the defaults).
    fn bot_reset_spells(&mut self) {}

    /// Clear every quest from the bot's quest log and drop any
    /// completed/rewarded quest status (also deletes the DB rows).
    fn bot_reset_all_quests(&mut self) {}

    /* ── Factory: misc pre/post init ─────────────────────────────────── */

    /// Strip every aura (buffs and debuffs) currently on the bot.
    fn bot_remove_all_auras(&mut self) {}

    /// Remove all stacks of a specific spell's aura from the bot.
    fn remove_aura(&mut self, _spell_id: SpellId) {}

    /// Whether the bot has the given skill learned (at any rank).
    fn bot_has_skill(&self, _skill_id: u32) -> bool {
        false
    }

    /// Teach the bot a spell (`Player::learnSpell` with `dependent=false`).
    /// Used by the factory mount / spell initialization steps.
    fn bot_learn_spell(&mut self, _spell_id: u32) {}

    /// Teach the bot only its class quests' reward spells, not the trainer spells it pays for.
    fn bot_learn_class_quest_spells(&mut self) {}

    /// Remove a learned spell (`Player::removeSpell`). Used by RTSC
    /// `rtsc reset` to unlearn Aedm (spell 30758); mirrors PlayerBots
    /// `RtscAction.cpp:33`.
    fn bot_remove_spell(&mut self, _spell_id: u32) {}

    /// Teach the bot its race/class starter spells — wraps
    /// `Player::learnDefaultSpells()`.
    fn bot_learn_default_spells(&mut self) {}

    /// Teach every class spell available at the bot's current level — wraps
    /// `Player::learnClassLevelSpells`. `include_quest_rewards=true` also
    /// folds in quest-reward spells the bot qualifies for by level.
    fn bot_learn_class_level_spells(&mut self, _include_quest_rewards: bool) {}

    /* ── Spell store queries ─────────────────────────────────────────── */

    /// Look up a subset of `SpellEntry` fields for `spell_id`. Returns
    /// `None` when the id is not in the server's spell store.
    fn get_spell_info(&self, _spell_id: u32) -> Option<BotSpellInfo> {
        None
    }

    /// List the bot's currently-known (non-removed, non-disabled) spell IDs.
    /// Returns an empty vec when the bot has no spells.
    fn get_bot_spells(&self) -> BotSpellList {
        OwnedList::empty()
    }

    /// Whether the bot knows `spell_id` (a learned, non-removed spell). upstream: `Player::HasSpell`.
    fn bot_has_spell(&self, _spell_id: u32) -> bool {
        false
    }

    /// Resolve a spell name (case-insensitive) to a spell ID by querying the
    /// server's spell store. Returns the highest rank the bot knows, or the
    /// highest rank in the store if the bot doesn't know any. Returns 0 on miss.
    fn resolve_spell_by_name(&self, _name: &str) -> u32 {
        0
    }

    /// Resolve an item name (case-insensitive) to an item ID by querying the
    /// server's item store. Prefers exact matches over substring matches.
    /// Returns 0 on miss.
    fn resolve_item_by_name(&self, _name: &str) -> u32 {
        0
    }

    /// Equip an item by ID in the bot's best available slot.
    /// Returns true if the item was successfully equipped.
    fn equip_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Scan the bot's bags and equip every item that is a proper upgrade over
    /// what's currently worn (higher quality tier, item level as tiebreaker;
    /// empty slots count as 0). Returns the number of items equipped.
    fn auto_equip_upgrades(&mut self) -> u32 {
        0
    }

    /// The bot's inventory change-counter `(version, last-received-entry)` — `(0, 0)` when it has
    /// never received an item. A change in `version` since last tick means the bot received
    /// something (loot / quest / vendor / roll / trade / mail); the tick turns that into a one-shot
    /// `BotEvent::ItemReceived`, the event-driven equip trigger that replaced the bag-scan poll.
    /// See `docs/design/bot-event-driven-brain.md` §8 Round 1.
    fn bot_inventory_version(&self) -> (u64, u32) {
        (0, 0)
    }

    /// Transfer group/raid leadership from the bot to `target_guid`.
    /// Returns true if the bot was the leader and the transfer succeeded.
    fn give_leader(&mut self, _target_guid: UnitHandle) -> bool {
        false
    }

    /// Resolve a player name (case-insensitive) to their `ObjectGuid`.
    /// Returns 0 when no player matches.
    fn resolve_player_by_name(&self, _name: &str) -> UnitHandle {
        0
    }

    /// Unequip the item with the given `item_id` from equipped slots, moving it to bags.
    /// Returns true if the item was successfully unequipped.
    fn unequip_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Invite a player (by GUID) to the bot's group, creating one if needed.
    fn invite_to_group(&mut self, _target_guid: UnitHandle) -> bool {
        false
    }

    /// Destroy the first stack of `item_id` found in inventory.
    fn destroy_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Share a quest with the party. `quest_id=0` means first shareable quest.
    fn share_quest(&mut self, _quest_id: u32) -> bool {
        false
    }

    /// Perform a text emote (/wave, /dance, etc).
    fn do_text_emote(&mut self, _emote_id: u32) -> bool {
        false
    }

    /* ── Bag slot management ─────────────────────────────────────────── */

    /// Number of empty equipped bag slots (0..=4).
    fn bot_empty_bag_slot_count(&self) -> u32 {
        0
    }

    /// Store `count` of `item_id` via `Player::StoreNewItemInBestSlots`,
    /// auto-equipping bags into empty bag slots. Returns `true` on success.
    fn bot_store_new_in_best_slots(&mut self, _item_id: ItemId, _count: u32) -> bool {
        false
    }

    /// Set reputation with `faction_id` to `value` standing points. Returns
    /// `true` when the faction exists and has a reputation list, `false`
    /// otherwise. Used by the factory reputation initialization step.
    fn bot_set_reputation(&mut self, _faction_id: u32, _value: i32) -> bool {
        false
    }

    /* ── Ammo management ─────────────────────────────────────────────── */

    /// Weapon `SubClass` of the item in the ranged slot, or `u32::MAX` when
    /// no ranged weapon is equipped.
    fn bot_equipped_ranged_subclass(&self) -> u32 {
        u32::MAX
    }
    /// Whether the item in the ranged slot is broken (durability 0): it cannot fire.
    fn bot_ranged_weapon_broken(&self) -> bool {
        false
    }

    /// Item ids in the bot's four equipped bag slots (empty slots skipped). The item brain filters
    /// these to quivers/ammo pouches for the hunter-quiver upgrade check. upstream:
    /// `GetEquippedQuivers` / the bag-slot walk.
    fn bot_equipped_bag_item_ids(&self) -> OwnedList<u32> {
        OwnedList::empty()
    }

    /// Item id of the currently-equipped ammo (`PLAYER_AMMO_ID`), or 0.
    fn bot_current_ammo_id(&self) -> u32 {
        0
    }

    /// Wraps `sRandomItemMgr.GetAmmo(level, ammo_subclass)`. Returns 0 when
    /// no suitable ammo exists.
    fn factory_pick_ammo_for_level(&self, _level: u32, _ammo_subclass: u32) -> u32 {
        0
    }

    /// Equip `item_id` as the bot's active ammo (`Player::SetAmmo`).
    fn bot_set_ammo(&mut self, _item_id: u32) {}

    /* ── Skills ──────────────────────────────────────────────────────── */

    /// Current value of `skill_id` (0 when the skill is not known).
    fn bot_get_skill_value(&self, _skill_id: u32) -> u32 {
        0
    }

    /// Set (and, if necessary, learn) `skill_id` with the given value / max.
    fn bot_set_skill(&mut self, _skill_id: u32, _value: u32, _max: u32) {}

    /// `Player::UpdateSkillsForLevel(true)`.
    fn bot_update_skills_for_level(&mut self) {}

    /* ── Factory: refresh ────────────────────────────────────────────── */

    /// Bitmask of cheats currently enabled on this bot (parsed from
    /// `AiPlayerbot.BotCheats`). Bit 5 = item cheat; `PlayerbotFactory::Refresh`
    /// gates consumable top-ups on this. Returns 0 when no cheats are set.
    fn bot_cheat_mask(&self) -> u32 {
        0
    }

    /// `Player::SaveToDB()` guarded by a CharacterDatabase worker-queue check
    /// (mirrors `sRandomPlayerbotMgr.GetDatabaseDelay("CharacterDatabase") <
    /// 10ms` in `PlayerbotFactory::Refresh`). No-op when the queue is busy.
    fn bot_save_to_db_if_not_busy(&mut self) {}

    /* ── Factory: prepare ────────────────────────────────────────────── */

    /// `Player::ResurrectPlayer(1.0, false)` followed by
    /// `Player::SpawnCorpseBones()`. Brings a dead bot back to life in one
    /// atomic FFI call — the C++ side of `PlayerbotFactory::Prepare` always
    /// does both together.
    fn bot_resurrect_full(&mut self) {}

    /// `Player::CombatStop(true)` — drops target, clears threat, stops any
    /// in-progress cast. Called by `Prepare` before reshaping the bot.
    fn bot_combat_stop(&mut self) {}

    /// Set the bot's level to `level` and reset its current XP to 0 plus
    /// next-level XP to `sObjectMgr.GetXPForLevel(level)`. Atomic wrapper
    /// around the three C++ field writes in `PlayerbotFactory::Prepare`.
    fn bot_set_level_and_reset_xp(&mut self, _level: u32) {}

    /// Set or clear a bit in `PLAYER_FLAGS` via `Player::SetFlag` /
    /// `Player::RemoveFlag`. Used by `Prepare` for the helmet / cloak
    /// display flags; generalised so future factory steps can reuse it.
    fn bot_set_player_flag(&mut self, _flag: u32, _set: bool) {}

    /// `sPlayerbotAIConfig.disableRandomLevels` — when true, factory runs
    /// skip the level / XP reset in `Prepare` and bail out of `Randomize`.
    fn factory_config_disable_random_levels(&self) -> bool {
        false
    }

    /// `sPlayerbotAIConfig.randomBotShowHelmet` — when false, bots get the
    /// `PLAYER_FLAGS_HIDE_HELM` flag set during `Prepare`.
    fn factory_config_random_bot_show_helmet(&self) -> bool {
        true
    }

    /// `sPlayerbotAIConfig.randomBotShowCloak` — when false, bots get the
    /// `PLAYER_FLAGS_HIDE_CLOAK` flag set during `Prepare`.
    fn factory_config_random_bot_show_cloak(&self) -> bool {
        true
    }

    /* ── Factory: Randomize orchestration ────────────────────────────── */

    /// `sRandomPlayerbotMgr.IsRandomBot(bot)` — is the bot currently tracked
    /// in the random-bot account list? `PlayerbotFactory::Randomize` uses this
    /// to decide whether to run the full re-roll pipeline or just the "real
    /// player factory request" (incremental) slice.
    fn factory_is_random_bot(&self) -> bool {
        false
    }

    /// `ai->HasRealPlayerMaster()` — proxy through the PlayerbotRust accessor.
    /// Used by `Randomize` to distinguish a random bot that is claimed by a
    /// live player (do not wipe inventory / talents / auras) from a truly
    /// unclaimed random bot.
    fn factory_has_real_player_master(&self) -> bool {
        false
    }

    /// Whether the bot's group contains *any* real player (a human), across the leader AND every
    /// other member — resolved on the bot's own map or via the cross-map online-humans mirror. Unlike
    /// [`factory_has_real_player_master`] (which only sees a master who is *currently resolvable*),
    /// this is the "is this a human's party?" question the leave-far-away gate needs: a human-grouped
    /// bot must never autonomously leave, even while the human is momentarily unresolvable (tabbed
    /// out / a brief disconnect / on an instance the mirror hasn't caught up with). A bot-only party
    /// (no player member) returns `false`, so it can still dissolve via `LeaveFarAway` as before.
    fn factory_group_has_real_player(&self) -> bool {
        false
    }

    /// `ai->IsInRealGuild()` — same "is this bot claimed" gate as
    /// [`factory_has_real_player_master`], but checks the bot's guild instead
    /// of its master. A random bot in a guild that contains any real player
    /// is treated as claimed.
    fn factory_is_in_real_guild(&self) -> bool {
        false
    }

    /// `sPlayerbotAIConfig.minEnchantingBotLevel` — the cut-off level below
    /// which `PlayerbotFactory::Randomize` skips `LoadEnchantContainer`. The
    /// enchant container population happens C++-side when this returns true;
    /// the Rust layer only needs the scalar to decide whether to forward the
    /// trigger callback.
    fn factory_config_min_enchanting_bot_level(&self) -> u32 {
        0
    }

    /// `PlayerbotFactory::LoadEnchantContainer` — populate the per-bot
    /// enchant template container from the world DB. Called from
    /// `Randomize` after the min-enchanting-level gate passes. Delegated to
    /// C++ because the container lives on the (deleted) factory object; the
    /// Rust side has no table for it.
    fn factory_load_enchant_container(&mut self) {}

    /// `bot->resetTalents(true)` — wipe every learned talent. Called by
    /// `Randomize` in the non-incremental random-bot branch before learning
    /// fresh talents. The `true` arg tells CMaNGOS to refund the gold cost.
    fn bot_reset_talents(&mut self) {}

    /// `bot->learnQuestRewardedSpells()` — fold every quest-reward spell the
    /// bot qualifies for into its spellbook in one pass. Called by
    /// `Randomize` after rewarding the "special quest list" on a real random
    /// bot.
    fn bot_learn_quest_rewarded_spells(&mut self) {}

    /// `bot->GetMoney()` — current copper balance. Used by `Randomize` to
    /// top up rather than overwrite gold in the incremental branch.
    fn bot_get_money(&self) -> u32 {
        0
    }

    /// `bot->SetMoney(amount)` — set the bot's copper balance. Called by
    /// `Randomize` at the tail of the random-bot branch to hand out a small
    /// random stipend.
    fn bot_set_money(&mut self, _amount: u32) {}

    /// `PlayerbotFactory::InitGems` — socket gem fan-out for TBC / WotLK.
    /// Ports the whole per-slot `CMSG_SOCKET_GEMS` construction loop in one
    /// atomic callback. Classic has no sockets, so Rust only forwards this
    /// for `tbc`/`wotlk` feature builds. No-op on Classic bridges.
    fn factory_init_all_gems(&mut self) {}

    /// `PlayerbotFactory::EnchantEquipment` — per-slot enchant template
    /// dispatch. Ports the whole "for every equipped item, look up an
    /// enchant template and call `EnchantItem` on it" loop in one atomic
    /// callback. The C++ side is the only place that owns the enchant
    /// container, so the policy layer has nothing to iterate over itself.
    fn factory_enchant_all_equipment(&mut self) {}

    /* ── Factory: quests ─────────────────────────────────────────────── */

    /// Wraps `Player::SatisfyQuestClass(q,false) && q->GetMinLevel() <=
    /// bot->GetLevel() && Player::SatisfyQuestRace(q,false)` — the combined
    /// eligibility filter from `PlayerbotFactory::InitQuests`. The C++ side
    /// looks up the quest template, so the Rust caller only needs the id.
    /// Returns false when the quest is unknown.
    fn quest_is_eligible_for_bot(&self, _quest_id: u32) -> bool {
        false
    }

    /// Wraps `Player::SetQuestStatus(id, QUEST_STATUS_COMPLETE)` followed by
    /// `Player::RewardQuest(q, 0, bot, false)` — the mutation half of
    /// `PlayerbotFactory::InitQuests`. Silent no-op when the quest is unknown.
    fn bot_reward_quest_complete(&mut self, _quest_id: u32) {}

    /* ── Factory: arena team ─────────────────────────────────────────── */

    /// `bot->GetSession()->GetAccountId()` — the account id that owns this
    /// bot character. Used by `PlayerbotFactory::InitArenaTeam` to gate
    /// random-bot-only factory work against the live random-bot account
    /// list. Returns 0 when the session is unavailable.
    fn bot_get_account_id(&self) -> u32 {
        0
    }

    /* ── Factory: guild ──────────────────────────────────────────────── */

    /// `bot->GetGuildId()` — 0 when the bot has no guild. Used by
    /// `PlayerbotFactory::InitGuild` to skip the filter/pick pass when the
    /// bot is already a member. Equivalent to `bot_guild_id`, but the factory
    /// path keeps a dedicated getter to keep its call sites short.
    fn factory_bot_guild_id(&self) -> u32 {
        0
    }

    /// Read-only guild summary used by `PlayerbotFactory::InitGuild` to
    /// filter and rank the `random_bot_guilds` candidate list. Returns
    /// `None` when the guild id is unknown.
    fn factory_query_guild_summary(&self, _guild_id: u32) -> Option<GuildSummary> {
        None
    }

    /// `guild->AddMember(bot->GetObjectGuid(), rank)` — join an existing
    /// guild at `rank`. Returns false when the guild is unknown or the
    /// add failed. `PlayerbotFactory::InitGuild` calls this with a random
    /// rank between `GR_OFFICER` and `GR_INITIATE` (1..=4 in
    /// `Guild::Rank`).
    fn factory_guild_add_member(&mut self, _guild_id: u32, _rank: u32) -> bool {
        false
    }

    /// `guild->GetRankName(rank)` — look up the display name of a rank
    /// for log output. Returns `None` when the guild is unknown or the
    /// rank is out of range.
    fn factory_get_guild_rank_name(&self, _guild_id: u32, _rank: u32) -> Option<String> {
        None
    }

    /* ── Factory: per-bot KV store ───────────────────────────────────── */

    /// `sRandomPlayerbotMgr.GetValue(bot, key)` — read a per-bot scalar
    /// persisted in the random-bot event table. Used by
    /// `PlayerbotFactory::InitTradeSkills` to cache the two professions
    /// assigned to a bot so re-rolls keep the same pair.
    ///
    /// Returns 0 when the key is absent.
    fn factory_kv_get_u32(&self, _key: &str) -> u32 {
        0
    }

    /// `sRandomPlayerbotMgr.SetValue(bot, key, value)` — write a per-bot
    /// scalar back to the event table. The C++ manager is the sole
    /// authoritative store; the Rust `EventCache` picks up the update
    /// on its next tick.
    fn factory_kv_set_u32(&mut self, _key: &str, _value: u32) {}

    /// `PlayerbotFactory::InitTradeSkills` trainer-iteration loop —
    /// walk every creature template, inspect the trainer spell list,
    /// and call `bot->learnSpell` for every recipe the bot qualifies
    /// for under the "Apprentice + chosen profession or secondary"
    /// filter. Delegated to C++ because the iteration touches
    /// `sCreatureStorage` + `sSpellTemplate` + `m_trainerSpells` and
    /// would require several new FFI surfaces (plus adding
    /// `effect_trigger_spell` to `BotSpellInfo`) for zero behavioural
    /// benefit — the policy layer above is thin enough that moving
    /// just the loop across keeps the Rust port useful without
    /// bloating the vtable.
    fn factory_learn_tradeskill_recipes(&mut self) {}

    /* ── Item prototype queries ──────────────────────────────────────── */

    /// `ItemPrototype::Quality` (0..7). Returns 0 when the item id is unknown.
    fn item_prototype_quality(&self, _item_id: u32) -> u32 {
        0
    }

    /* ── Factory: equipment ──────────────────────────────────────────── */

    /// `bot->GetGUIDLow()` — used as the key into the itempool's
    /// per-player caches (`live_stat_weight`, `has_same_quest_rewards`).
    /// Returns 0 when the bot handle is unavailable.
    fn factory_bot_guid_low(&self) -> u32 {
        0
    }

    /// Item id currently equipped in `slot` (0..=18 per
    /// `EquipmentSlots`). Returns 0 when the slot is empty or the bot
    /// handle is unavailable. Mirrors `bot->GetItemByPos(INVENTORY_SLOT_BAG_0, slot)`
    /// followed by `GetProto()->ItemId` in `InitEquipment`.
    fn factory_bot_equipped_item_in_slot(&self, _slot: u8) -> u32 {
        0
    }

    /// Whether the item equipped in `slot` is broken (zero durability). upstream: `oldItemIsBroken`.
    fn factory_bot_equipped_item_broken(&self, _slot: u8) -> bool {
        false
    }

    /// Whether the bot's best held instance of `item_id` is broken. upstream: `itemIsBroken`.
    fn bot_item_broken(&self, _item_id: u32) -> bool {
        false
    }

    /// Walk every equipped slot and `Player::DestroyItem` each one.
    /// Mirrors the `DestroyItemsVisitor(bot)` +
    /// `InventoryIterateItems(ITERATE_ITEMS_IN_EQUIP)` pass at the top
    /// of `PlayerbotFactory::InitEquipment` (non-incremental branch).
    fn factory_destroy_all_equipped_items(&mut self) {}

    /// Repair everything "Repair All" covers for free — the random-bot refresh's repair. Returns
    /// how many items it mended. upstream: `RandomPlayerbotMgr::Refresh` →
    /// `Player::DurabilityRepairAll(false, 1.0f)`.
    fn factory_repair_all_free(&mut self) -> usize {
        0
    }

    /// Equip `item_id` in `slot`, optionally overwriting the existing
    /// item's random property with `random_enchant_id` (0 = no rewrite)
    /// and applying `PlayerbotFactory::EnchantItem` after a successful
    /// equip. Mirrors the atomic equip-and-enchant tail at the bottom of
    /// `InitEquipment`'s per-slot loop:
    ///
    /// ```text
    /// if (CanEquipUnseenItem(..., eDest, ...) == EQUIP_ERR_OK) {
    ///     if (oldItem) bot->DestroyItem(...);
    ///     Item* pItem = bot->EquipNewItem(eDest, newItemId, true);
    ///     if (pItem) {
    ///         if (randomEnchBestId) SetItemRandomProperties(...);
    ///         if (apply_enchants) EnchantItem(pItem);
    ///     }
    /// }
    /// ```
    ///
    /// The C++ side is responsible for destroying any existing item in
    /// the same slot before equipping the new one. Returns `true` when
    /// the equip succeeded (`pItem != nullptr`).
    fn factory_equip_new_item_in_slot(
        &mut self,
        _slot: u8,
        _item_id: u32,
        _random_enchant_id: u32,
        _apply_enchants: bool,
    ) -> bool {
        false
    }

    /// `Player::InitStatsForLevel(true)` + `Player::UpdateAllStats()` —
    /// the stat-refresh tail of `InitEquipment` so newly-equipped items
    /// actually contribute to the bot's stat block.
    fn factory_init_stats_for_level_and_update(&mut self) {}

    /// `ai->GetMaster()->GetEquipGearScore(..)` — the master's current
    /// gear score, or `None` when the bot has no master. Used by
    /// `InitEquipment` when `syncWithMaster` is set.
    fn factory_master_equip_gear_score(&self) -> Option<u32> {
        None
    }

    /// `ai->TellPlayerNoFacing(ai->GetMaster(), msg)` — broadcast a
    /// human-readable message to the bot's master. Silent no-op when
    /// the bot has no master. Used by the master-sync tail of
    /// `InitEquipment`.
    fn factory_tell_master(&mut self, _msg: &str) {}

    /* ── Factory: pet ────────────────────────────────────────────────── */

    /// `bot->GetPet() != nullptr` — does this bot currently have an
    /// active pet? Used by both `InitPet` (to decide whether to create
    /// one) and `InitPetSpells` (which short-circuits when there is no
    /// pet). Mirrors `PlayerbotFactory.cpp:320` / `:450`.
    fn factory_bot_has_pet(&self) -> bool {
        false
    }

    /// `bot->GetPet()->GetEntry()` — creature template id for the
    /// active pet, or `0` when the bot has no pet. Used by
    /// `InitPetSpells` to fan out to per-pet warlock tables and to
    /// decode the hunter pet family.
    fn factory_pet_entry(&self) -> u32 {
        0
    }

    /// `sObjectMgr.GetCreatureTemplate(pet_entry)->Family` — the
    /// CreatureFamily bucket (1=Wolf, 2=Cat, 3=Spider, …). Drives the
    /// hunter pet spell dispatch on vanilla. Returns `0` when the bot
    /// has no pet or the template lookup fails.
    fn factory_pet_family(&self) -> u32 {
        0
    }

    /// `bot->GetPet()->GetLevel()` — the pet's current level. Usually
    /// matches the bot (InitPet sets it that way) but we re-query
    /// rather than depending on the assumption. Returns `0` when the
    /// bot has no pet.
    fn factory_pet_level(&self) -> u32 {
        0
    }

    /// `pet->HasSpell(spell_id)` — is this spell already in the pet's
    /// spellbook? Used to avoid double-learning in `InitPetSpells`.
    fn factory_pet_has_spell(&self, _spell_id: u32) -> bool {
        false
    }

    /// Non-passive, non-removed spell IDs from the pet's current
    /// `PetSpellMap`. Used at the end of `InitPet` to mass-toggle
    /// autocast. The C++ side filters out `PETSPELL_REMOVED` entries
    /// and spells where `IsPassiveSpell` returns true, matching
    /// `PlayerbotFactory.cpp:425-435`.
    fn factory_pet_autocast_candidate_spells(&self) -> BotSpellList {
        OwnedList::empty()
    }

    /// Tameable creature ids whose `MinLevel <= bot_level`. One-shot
    /// enumeration used by `InitPet` to pick a random hunter pet;
    /// mirrors the `sCreatureStorage.LookupEntry<CreatureInfo>` walk
    /// at `PlayerbotFactory.cpp:327-345`. On WotLK the C++ side
    /// additionally gates on `CanTameExoticPets`.
    fn factory_tameable_creatures_for_bot_level(&self) -> BotSpellList {
        OwnedList::empty()
    }

    /// Atomic hunter-pet creation. Mirrors the body of the
    /// 100-iteration retry loop in `PlayerbotFactory::InitPet` minus
    /// the retry itself — the Rust caller owns the retry policy so the
    /// callback runs the whole `Pet::Create` → `AIM_Initialize` →
    /// `SavePetToDB` sequence in one shot. Returns `true` on success.
    fn factory_create_hunter_pet(&mut self, _creature_entry: u32) -> bool {
        false
    }

    /// Re-run the pet refresh block that lives at the tail of
    /// `PlayerbotFactory::InitPet`:
    ///
    /// ```text
    /// pet->InitStatsForLevel(bot->GetLevel());
    /// pet->SetLevel(bot->GetLevel());
    /// pet->SetLoyaltyLevel(BEST_FRIEND);        // non-WotLK only
    /// pet->SetPower(POWER_HAPPINESS, HAPPINESS_LEVEL_SIZE * 2);
    /// pet->SetHealth(pet->GetMaxHealth());
    /// pet->SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED);
    /// pet->AI()->SetReactState(REACT_DEFENSIVE);
    /// ```
    ///
    /// No-op when the bot has no pet.
    fn factory_pet_refresh_stats(&mut self) {}

    /// `pet->learnSpell(spell_id)` — add a spell to the pet's
    /// spellbook. No-op when the bot has no pet.
    fn factory_pet_learn_spell(&mut self, _spell_id: u32) {}

    /// `pet->ToggleAutocast(spell_id, enable)` — flip the autocast bit
    /// on a pet spell. Used by `InitPet` for the mass-on pass and by
    /// `InitPetSpells` to switch Cower off per-spell.
    fn factory_pet_toggle_autocast(&mut self, _spell_id: u32, _enable: bool) {}

    /// `pet->SetDeathState(JUST_DIED)` — the "force dismiss pet to fix
    /// missing flags" workaround at the end of `InitPet`. The Rust
    /// caller only invokes this when the pet is currently alive.
    fn factory_pet_force_dismiss(&mut self) {}

    /* ── Random item picks ───────────────────────────────────────────── */

    /// Wraps `sRandomItemMgr.GetRandomTrade(level)`. Returns 0 when no
    /// suitable trade good exists.
    fn factory_pick_trade_for_level(&self, _level: u32) -> u32 {
        0
    }

    /* ── Config list queries ─────────────────────────────────────────── */

    /// Snapshot of `sPlayerbotAIConfig.randomBotSpellIds` — the list of spell
    /// IDs handed to every bot by `InitSpecialSpells`. Returns an empty vec
    /// when the config list is empty.
    fn get_random_bot_spell_ids(&self) -> BotSpellList {
        OwnedList::empty()
    }

    /* ── Taxi nodes ──────────────────────────────────────────────────── */

    /// Overworld taxi nodes filtered for the bot's team (0=Alliance, 1=Horde).
    /// Caller gets `(node_index, map_id)` pairs; the factory picks which ones
    /// to flag on the bot via `bot_set_taxi_node`.
    fn get_overworld_taxi_nodes(&self, _team: u8) -> TaxiNodeList {
        OwnedList::empty()
    }

    /// Mark `node_index` as discovered on this bot's taxi mask.
    fn bot_set_taxi_node(&mut self, _node_index: u32) {}

    /// Position of the nearest taxi node (flight master) to the bot. `None`
    /// when the bot's map has no taxi network. The bot walks here, then calls
    /// [`Self::take_taxi_toward`].
    fn nearest_taxi_node_pos(&self) -> Option<BotPosition> {
        None
    }

    /// Returns `true` when the bot has a discovered flight-path route from its nearest taxi node
    /// to a different taxi node closer to `(dest_map, x, y, z)`.
    fn has_taxi_route_to(&self, _dest_map: u32, _x: f32, _y: f32, _z: f32) -> bool {
        false
    }

    /// Drive the bot across a capital-city elevator (Undercity / Thunder Bluff) toward
    /// `(x, y, z)` on this map. Returns `(state, landing)`: `0` = not needed, `1` = disembarked,
    /// `2` = riding, `3` = waiting at landing, `4` = walk to `Some(landing)`.
    fn city_elevator_travel(&mut self, _x: f32, _y: f32, _z: f32) -> (u8, Option<BotPosition>) {
        (0, None)
    }

    /// Take a flight from the flight master the bot is standing at toward the
    /// destination (nearest node to it), computing the multi-hop route.
    /// Returns false if not at a flight master, unreachable by flight, or the
    /// bot can't afford the fare.
    fn take_taxi_toward(&mut self, _dest_map: u32, _x: f32, _y: f32, _z: f32) -> bool {
        false
    }

    /// Request the CORE travel executor to route the bot to `(map, x, y, z)`. Movement to a point /
    /// to a master is core, not a behaviour-tree decision: this only *sets the destination*; the
    /// executor plans the route once and drives it leg-by-leg each tick (walk / taxi / boat), never
    /// re-deciding mid-crossing. A repeat call with the same target keeps the running plan. Only the
    /// `follow`/`come` leaves (human-mastered followers) call this.
    fn set_travel_target(&mut self, _map: u32, _x: f32, _y: f32, _z: f32) {}

    /// Drop the bot's active core travel job — called once the master is close enough to resume plain
    /// formation follow. A no-op when there is no job.
    fn clear_travel_target(&mut self) {}

    /// Whether the bot currently has an active core travel job, so the `follow` leaf clears a stale
    /// job only when one exists.
    fn travel_target_active(&self) -> bool {
        false
    }

    /// The bot's active core travel route — destination, the point each planned leg heads for, and
    /// the leg cursor — or `None` without a travel job. Read-only, for the inspection overlay
    /// (design D32). `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    fn travel_route(&self) -> Option<crate::BotTravelRoute> {
        None
    }

    /// The remaining waypoints of `unit`'s in-flight movement spline, live position first. Empty
    /// when no leg is in flight. Read-only, for the inspection overlay (design D32). `bot-debug`
    /// builds only.
    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, _unit: UnitHandle) -> Vec<(f32, f32, f32)> {
        Vec::new()
    }

    /// Whether the core travel executor could actually route this bot to `map` — its own map, a map a
    /// transport crossing reaches, or one with an instance entrance on this map. The `follow` leaf
    /// checks this before setting a target so it never asks for a route to an unreachable map.
    fn travel_route_exists(&self, _map: u32) -> bool {
        true
    }

    /// Cross-continent travel via boats/zeppelins toward `dest_map`. Returns a
    /// `(state, dock)` pair: state `0` = no transport route, `1` = disembarked
    /// (arrived), `2` = riding, `3` = just boarded, `4` = walk to `dock` and
    /// wait for the transport. `dock` is `Some` only for state `4`.
    fn cross_continent_travel(&mut self, _dest_map: u32) -> (u8, Option<BotPosition>) {
        (0, None)
    }

    /* ── Talents ─────────────────────────────────────────────────────── */

    /// All `TalentEntry` rows belonging to `spec_no` (0..2) that match the
    /// bot's class mask. Returned as owned data — the FFI malloc is freed
    /// inside the wrapper.
    fn get_class_talents(&self, _spec_no: u8) -> TalentList {
        OwnedList::empty()
    }

    /// Current `Player::GetFreeTalentPoints()`.
    fn bot_free_talent_points(&self) -> u32 {
        0
    }

    /// Wraps `Player::UpdateFreeTalentPoints(false)`. Recomputes the free
    /// talent point count after a talent spell has been learned.
    fn bot_update_free_talent_points(&mut self) {}

    /// Wipe the bot's talents when it holds more than its level allows (`UpdateFreeTalentPoints(true)`).
    fn bot_reset_talents_if_over_budget(&mut self) {}

    /// Whether this bot plays a player's own character (always-online) rather than a random bot.
    /// Its owner chooses its talents: the bot never spends or resets them.
    fn self_is_owned_character(&self) -> bool {
        false
    }

    /// The buy price of `item_id` at `vendor` when it sells it without limit or condition.
    fn vendor_item_price(&self, _vendor: UnitHandle, _item_id: u32) -> Option<u32> {
        None
    }

    /// The bot's bag slots: `(empty equipped-bag slots, smallest equipped plain bag's size (0 =
    /// none), spare bags in the backpack)`.
    fn bag_slots(&self) -> (u8, u8, u8) {
        (0, 0, 0)
    }

    /// Pick (or recall) the bot's talent spec tab (0..=2). See the matching
    /// doc comment on `bot_pick_spec_no` in `botffi.h` for the full policy.
    fn bot_pick_spec_no(&mut self, _incremental: bool) -> u32 {
        0
    }

    /// Returns the bot's dominant talent tab (0/1/2) by examining actual
    /// talent point investment. Mirrors PlayerBots' `AiFactory::GetPlayerSpecTab`.
    ///
    /// `None` = the bot is not readable right now (mid map-transfer, e.g. zoning into an instance).
    /// That is NOT tab 0 — tab 0 is a real answer (warrior ARMS, priest DISCIPLINE), and conflating
    /// the two re-specced every bot that stepped into an instance. Callers must skip on `None`.
    fn bot_get_spec_tab(&self) -> Option<u32> {
        None
    }

    /* ── Chat-command helpers (Wave 2) ───────────────────────────────── */

    /// Make the bot jump in place (vertical knockback).
    fn bot_jump(&mut self) -> bool {
        false
    }

    /// Play the bot's mount special animation for nearby observers (`SMSG_MOUNTSPECIAL_ANIM`).
    /// Default no-op; the in-map native impl broadcasts it.
    fn bot_mount_special_anim(&mut self) -> bool {
        false
    }

    /// Use a hearthstone if the bot has one in its bags.
    fn bot_use_hearthstone(&mut self) -> bool {
        false
    }

    /// Snapshot every faction the bot has an entry for.
    fn bot_get_reputation_list(&self) -> ReputationList {
        OwnedList::empty()
    }

    /// Snapshot every skill the bot has learned (skill id + current/max).
    fn bot_get_learned_skills(&self) -> SkillList {
        OwnedList::empty()
    }

    /// Accept every quest the given NPC offers.
    fn bot_quest_accept_from(&mut self, _npc: UnitHandle) -> bool {
        false
    }

    /// Abandon an in-progress quest (removes it from the log).
    fn bot_quest_abandon(&mut self, _quest_id: u32) -> bool {
        false
    }

    /// True if the quest is grey (trivial / no meaningful XP) for the bot.
    fn bot_quest_is_grey(&self, _quest_id: u32) -> bool {
        false
    }

    /* ── Chat-command helpers (Wave 3: mail + guild) ─────────────────── */

    /// Mailbox summary — totals only, no per-mail details.
    fn bot_mail_summary(&self) -> BotMailSummary {
        BotMailSummary {
            total_mails: 0,
            mails_with_money: 0,
            mails_with_items: 0,
            total_money: 0,
        }
    }

    /// Take all money and items from every mail in the inbox. Requires the
    /// bot to be next to a mailbox `GameObject`.
    fn bot_mail_take_all(&mut self) -> bool {
        false
    }

    /// The nearest mailbox gameobject (raw handle) within `range` of the bot, or `None`. Reaches
    /// across a whole city so the mailbox chore can walk the bot to it before collecting mail.
    fn nearest_mailbox(&self, _range: f32) -> Option<u64> {
        None
    }

    /// Return every item-bearing player-to-player mail in the inbox to its
    /// real-player sender (the "you mailed me an item by mistake" courtesy a
    /// random bot performs). Mail from other bots and auction mail is left
    /// alone. No mailbox is required. upstream: playerbot `CheckMailAction`.
    fn bot_mail_return_to_sender(&mut self) -> bool {
        false
    }

    /// Leave the bot's current guild. Returns false if not in a guild or
    /// if the bot is the guild master.
    fn bot_guild_leave(&mut self) -> bool {
        false
    }

    /* ── RTSC / file I/O helpers ─────────────────────────────────────── */

    /// Summon a temporary marker creature (used for RTSC waypoints).
    fn bot_summon_marker_creature(
        &mut self,
        _entry: u32,
        _x: f32,
        _y: f32,
        _z: f32,
        _o: f32,
        _despawn_ms: u32,
        _scale: f32,
    ) {
    }

    /// Write a string body to a bot-data file under the server logs dir.
    fn bot_write_log_file(&self, _name: &str, _body: &str) -> bool {
        false
    }

    /// Read the contents of a bot-data file written via `bot_write_log_file`.
    fn bot_read_log_file(&self, _name: &str) -> Option<String> {
        None
    }

    /* ── Loot rolling ───────────────────────────────────────────────── */

    /// Number of pending loot rolls the bot hasn't voted on.
    fn get_pending_roll_count(&self) -> u32 {
        0
    }

    /// Auto-roll on the next pending item (need/greed/pass based on item value).
    fn auto_loot_roll(&mut self) -> bool {
        false
    }

    /// Cast a specific roll vote on the next pending item.
    /// 0 = pass, 1 = need, 2 = greed.
    fn cast_loot_roll(&mut self, _vote: u8) -> bool {
        false
    }

    /// Every group loot roll awaiting the bot's vote, as `(corpse_guid, slot, item_id)`.
    fn bot_pending_roll_items(&self) -> OwnedList<BotPendingRoll> {
        OwnedList::empty()
    }

    /// Cast `vote` (0 pass / 1 need / 2 greed) on the single loot roll `(corpse_guid, slot)`.
    fn vote_loot_roll(&mut self, _corpse_guid: u64, _slot: u8, _vote: u8) -> bool {
        false
    }

    /* ── Travel destination queries ─────────────────────────────────── */

    /// Find nearby travel destinations matching `purpose_flags`.
    /// Returns up to `max_results` sorted by distance.
    fn find_travel_dests(
        &self,
        _purpose_flags: u32,
        _max_range: f32,
        _max_results: u32,
    ) -> TravelDestList {
        OwnedList::empty()
    }

    /// [`find_travel_dests`](World::find_travel_dests), but fitted to `level` instead of the bot's
    /// own level — a struggling bot asks for an easier area. The default ignores `level`.
    fn find_travel_dests_at_level(
        &self,
        purpose_flags: u32,
        max_range: f32,
        max_results: u32,
        _level: u8,
    ) -> TravelDestList {
        self.find_travel_dests(purpose_flags, max_range, max_results)
    }

    /* ── World buffs ────────────────────────────────────────────────── */

    /// Directly apply aura `spell_id` to the bot (bypasses normal casting).
    fn add_aura(&mut self, _spell_id: u32) -> bool {
        false
    }

    /* ── Heal interrupt ─────────────────────────────────────────────── */

    /// Interrupt the bot's own current cast. Returns true if a cast was cancelled.
    fn interrupt_own_cast(&mut self) -> bool {
        false
    }

    /* ── NPC interaction (gossip) ────────────────────────────────────── */

    /// Gossip-hello with a nearby NPC matching `entry`.
    fn gossip_hello(&mut self, _npc_entry: u32) -> bool {
        false
    }

    /// Buy `qty` of `item_id` from a nearby vendor.
    /// List one stack of `item_id` from the bags at the auctioneer in reach: an 8-hour auction at
    /// `start_bid` / `buyout`, the deposit charged as for a player. upstream: `AhAction::PostItem`.
    fn auction_post(&mut self, _item_id: u32, _start_bid: u32, _buyout: u32) -> bool {
        false
    }

    /// How many live listings of `item_id` the auction house `house` holds (0 Alliance, 1 Horde,
    /// 2 neutral), from the market snapshot the manager republishes every minute.
    fn ah_listings_of(&self, _item_id: u32, _house: u8) -> usize {
        0
    }

    /// Affordable live buyout listings at `house` (excluding this bot's own listings) up to
    /// `max_price` copper, sorted cheapest-first, read lock-free from the market snapshot.
    fn ah_house_listings(&self, _house: u8, _max_price: u32) -> Vec<BotAhListing> {
        Vec::new()
    }

    /// Buy out `auction_id` at a nearby auctioneer for `buyout` copper (deducts real copper and
    /// settles item + proceeds by mail through the real player auction handler).
    fn auction_buy(&mut self, _auction_id: u32, _buyout: u32) -> bool {
        false
    }

    fn buy_from_vendor(&mut self, _item_id: u32, _qty: u32) -> bool {
        false
    }

    /// Buy any still-needed quest items a nearby vendor sells (e.g. Coarse
    /// Thread). Returns true if anything was bought.
    fn buy_quest_items(&mut self) -> bool {
        false
    }

    /* ── Mail ────────────────────────────────────────────────────────── */

    /// Send an item from the bot's bags to the master.
    fn mail_item_to_master(&mut self) -> bool {
        false
    }

    /// Mail the bot's instance of `item_id` (0 = none) and/or `money` copper to character
    /// `receiver_guid`, standing at a mailbox. A soulbound/bound attachment is refused. Returns
    /// whether the mail was sent. Drives the `sendmail` command. upstream: playerbot
    /// `SendMailAction`.
    fn send_mail_item(&mut self, _receiver_guid: u64, _item_id: u32, _money: u32) -> bool {
        false
    }

    /* ── Bank ────────────────────────────────────────────────────────── */

    /// Deposit excess items into the bank.
    fn bank_deposit(&mut self) -> bool {
        false
    }

    /// Withdraw useful items from the bank.
    fn bank_withdraw(&mut self) -> bool {
        false
    }

    /* ── EngBags: inventory enumeration ────────────────────────────── */

    /// Return the bot's bag contents (backpack + equipped bags).
    fn bot_get_inventory(&self) -> InventoryList {
        OwnedList::empty()
    }

    /// Return the bot's equipped items.
    fn bot_get_equipped(&self) -> InventoryList {
        OwnedList::empty()
    }

    /// Return items in the bot's bank slots. Requires banker proximity.
    fn bot_get_bank_items(&self) -> InventoryList {
        OwnedList::empty()
    }

    /// Return items attached to mails in the bot's inbox.
    fn bot_get_mail_items(&self) -> InventoryList {
        OwnedList::empty()
    }

    /// Sell a specific item by ID (adds sell price to gold, destroys item).
    fn sell_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Deposit a specific item (by ID) from bags into bank.
    fn bank_deposit_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Withdraw a specific item (by ID) from bank into bags.
    fn bank_withdraw_item(&mut self, _item_id: ItemId) -> bool {
        false
    }

    /// Take items + money from a specific mail (1-based index).
    fn bot_mail_take_index(&mut self, _mail_index: u32) -> bool {
        false
    }

    /// Add an item to the bot's trade window. count=0 means 1 stack.
    fn trade_add_item(&mut self, _item_id: ItemId, _count: u32) -> bool {
        false
    }

    /// Look up the item ID created by a tradeskill spell.
    fn get_spell_craft_item(&self, _spell_id: u32) -> u32 {
        0
    }

    /// Look up item name and quality by ID. Returns `(name, quality)` or None.
    fn get_item_info(&self, _item_id: u32) -> Option<(String, u8)> {
        None
    }

    /* ── Auction house ───────────────────────────────────────────────── */

    /* ── Fishing ─────────────────────────────────────────────────────── */

    /// Start fishing: equip a pole if needed, find nearby water, face it and
    /// cast. Returns false if the bot has no pole or no water is in reach.
    fn start_fishing(&mut self) -> bool {
        false
    }

    /// Service an in-progress fishing cast's bobber. Returns the fishing
    /// status: 0 = no bobber (cast finished / never started), 1 = bobber out
    /// and still waiting for a bite, 2 = a bite was caught this call (the
    /// skill-up + loot resolved — the caller should recast).
    fn update_fishing(&mut self) -> u32 {
        0
    }

    /// Nearest hand-placed fishing spot on the bot's map within `max_range`
    /// yards (open, fishable water the fishing spell accepts), or `None` if
    /// there isn't one in range. Bots travel here to fish reliably.
    fn nearest_fishing_spot(&self, _max_range: f32) -> Option<BotPosition> {
        None
    }

    /* ── BG/Arena ────────────────────────────────────────────────────── */

    /// Accept a pending BG invitation.
    fn accept_bg_invite(&mut self) -> bool {
        false
    }

    /* ── LFG / get a group (design D26) ───────────────────────────────── */

    /// Every dungeon meeting stone (loaded once at boot). Empty by default.
    /// upstream: `LFGQueue::m_MeetingStonesMap`.
    fn meeting_stones(&self) -> std::sync::Arc<[crate::MeetingStone]> {
        std::sync::Arc::from(Vec::new())
    }

    /// The random-bot manager's last read of the meeting-stone queue. Empty by default.
    fn lfg_board(&self) -> std::sync::Arc<crate::LfgBoard> {
        std::sync::Arc::default()
    }

    /// Queue the bot for the meeting-stone dungeon `area_id` from where it stands. upstream:
    /// `LfgJoinAction::JoinLFG` → `sLFGMgr.AddToQueue(bot, area)`.
    fn lfg_join(&mut self, _area_id: u32) -> bool {
        false
    }

    /// Take the bot out of the meeting-stone queue. upstream: `LfgLeaveAction::Execute`.
    fn lfg_leave(&mut self) -> bool {
        false
    }

    /// Have `leader` invite the bot into `leader`'s group (turning it into a raid first when
    /// `convert_to_raid`) and the bot accept. upstream: `InviteToGroupAction::Invite(requester,
    /// bot)` (+ its `ConvertToRaid`) + `AcceptInvitationAction`.
    fn join_group_of(&mut self, _leader: UnitHandle, _convert_to_raid: bool) -> bool {
        false
    }

    /// Ask the population manager to log in a bot for `need` (design D26 "spawn on demand").
    fn request_group_need(&mut self, _need: crate::GroupNeedRequest) -> bool {
        false
    }

    /// Select `summonee` and use the meeting stone the bot stands at, starting its summon.
    /// Whether a stone was in reach. upstream: `GameObject::Use` (`GAMEOBJECT_TYPE_MEETINGSTONE`).
    fn meeting_stone_summon(&mut self, _summonee: UnitHandle) -> bool {
        false
    }

    /// `player`'s party, `None` when ungrouped or not on this map. upstream: `Player::GetGroup`.
    fn player_party(&self, _player: UnitHandle) -> Option<crate::PartyView> {
        None
    }

    /// The dominant talent tab of any player on the bot's map, `None` when unreadable.
    /// upstream: `AiFactory::GetPlayerSpecTab(player)`.
    fn unit_spec_tab(&self, _unit: UnitHandle) -> Option<u32> {
        None
    }

    /// Whether `unit` is a server-side bot rather than a human. upstream: `Player::GetPlayerbotAI`.
    fn unit_is_bot(&self, _unit: UnitHandle) -> bool {
        false
    }

    /// Accept a pending LFG proposal (`WotLK` only).
    fn lfg_accept(&mut self) -> bool {
        false
    }

    /* ── Dungeon awareness ───────────────────────────────────────────── */

    /// Check if the given target has an active CC.
    fn is_unit_cc(&self, _target: UnitHandle) -> bool {
        false
    }

    /* ── Debug ───────────────────────────────────────────────────────── */
}
