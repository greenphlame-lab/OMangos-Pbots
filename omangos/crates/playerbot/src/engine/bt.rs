/// Behavior tree — enum-based, declarative, zero closures.
///
/// All bot behavior (encounters, world, reactive combat) is expressed as a tree
/// of `Bt` variants. Built once at init, ticked every update. Pure data — no
/// `Box<dyn>` closures, no vtable dispatch (except through `TickContext`).
///
/// # Design
///
/// Leaf nodes are either **conditions** (return Success/Failure) or **actions**
/// (issue commands via `ctx.interface`, return Success/Failure/Running).
/// Composition uses `Seq`, `Sel`, `Not`, and `Throttle`.
///
/// # Example
/// ```ignore
/// use Bt::*;
///
/// Sel(vec![
///     Seq(vec![Bt::self_has(LIVING_BOMB), MoveAwayFromRaid(40.0)]),
///     Seq(vec![Not(Box::new(InCombat)), Follow]),
/// ])
/// ```
use crate::bot::settings::{BehaviorMode, Reactivity, StrategyFlags};
use crate::bot::state::PlayerClass;
#[cfg(test)]
use crate::engine::blackboard::{Key as BbKey, Value as BbValue};
use crate::engine::bt_nodes::{BtNode, BtResult};
use crate::engine::context::TickContext;
use crate::engine::throttles::ThrottleKey;
use crate::noncombat::buffing::GroupBuff;
use playerbot_world::{ItemId, MoveClass, SpellId, UnitHandle, World};

mod build;
pub use build::BehaviorLeaf;
mod values;
pub use values::{
    AuraKey, AuraPred, AuraUnit, DispelSchool, Op, ReputationRank, Resource, Setting, WeaponType,
};
mod interpreter;
mod trace;
pub(crate) use interpreter::ok;
mod cast;
pub(crate) use cast::cast;
mod guards;
#[cfg(test)]
pub(crate) use guards::{DISENGAGE_GIVE_UP_MS, FLEE_GIVE_UP_MS, FLEE_RETRY_MS};
pub(crate) use guards::{HUMANOID_BOUNDING_RADIUS, RECOVERING_FRESH_MS, REFOLLOW_THRESHOLD};
#[cfg(test)]
use spells::SILENCING_SHOT;
mod spells;
pub(crate) use spells::{
    ABOLISH_POISON, ANCESTRAL_SPIRIT, CLEANSE, CURE_DISEASE_PRIEST, CURE_DISEASE_SHAMAN,
    CURE_POISON, DISPEL_MAGIC, FADE, FEIGN_DEATH, REBIRTH, REDEMPTION, REMOVE_CURSE,
    REMOVE_CURSE_DRUID, RESURRECTION, SOULSHATTER, SPELL_LOCK_R1, SPELL_LOCK_R2, VANISH,
    class_interrupt_spells, is_melee_class, mage_conjure_spell, pick_rez_target_by_priority,
};
mod chores;
pub(crate) use chores::{
    GRIND_ATTACKED, GRIND_CALLS, GRIND_HAD_NEARBY, GRIND_HAD_TARGET, can_fight_elite, chore_dest,
    maybe_flush_grind_stats, start_walk_to_chore,
};

mod combat_engage;
#[cfg(test)]
pub(crate) use combat_engage::cc_spell_targets_type;
pub(crate) use combat_engage::{
    NPC_INTERACT_DWELL_MS, NPC_INTERACT_STOP, approach_and_interact, first_reachable_npc,
    grind_mob_underfoot, interaction_dwell_done, npc_blacklisted, tick_attack_rti_priority,
    tick_cc_cast_on_nearest, tick_cc_cast_on_rti, tick_close_to_target, tick_engage_target,
    tick_grind, tick_heal_interrupt, tick_kite_from_target, tick_preheal, tick_pull,
    tick_use_potion, tick_wait_for_attack,
};
pub(crate) use combat_engage::{effective_combat_level, grind_pick_ok, wild_solo};

mod misc;
pub(crate) use misc::{
    MAX_ACTIVE_QUESTS, NPC_FLAG_QUESTGIVER, NPC_FLAG_REPAIR, NPC_FLAG_VENDOR, SKILL_FISHING,
    say_quest_done, tick_attack_least_hp, tick_protect,
};

mod gathering;
pub(crate) use gathering::{
    is_gather_or_cast_busy, tick_fish_continue, tick_gather, tick_go_fishing, tick_skin,
};

mod battleground;
pub(crate) use battleground::{
    tick_accept_bg_invite, tick_bg_attack, tick_bg_capture, tick_bg_escort_flag_carrier,
    tick_bg_move_to_av_objective, tick_bg_move_to_node, tick_carry_flag_to_base, tick_lfg_accept,
};

mod rpg_behavior;
pub(crate) use rpg_behavior::{
    ChoreKind, ERRAND_RANGE, emotes_squelched, is_self_bot, is_traced_bot, qtrace, tick_rpg_emote,
    tick_rpg_errands, tick_rpg_heal, tick_rpg_town_chore, tick_rpg_wander,
};

mod rpg_economy;
pub(crate) use rpg_economy::{
    tick_accept_trade_request, tick_bank_deposit, tick_bank_withdraw, tick_mail_item,
    tick_random_emote,
};

pub(crate) mod travel_select;
pub(crate) use travel_select::{tick_apply_world_buffs, tick_choose_travel_target};

mod travel;
pub(crate) use travel::{
    blacklist_dest, dest_blacklisted, dest_blacklisted_within, tick_cross_continent,
    tick_take_taxi, tick_travel,
};

mod quest;
pub(crate) use quest::{tick_abandon_grey_quests, tick_accept_quests, tick_attack_quest_mob};

mod town;
#[cfg(test)]
pub(crate) use town::ammo_restock_plan;
pub(crate) use town::{ammo_fill_for, ammo_plan_for, ammo_trip_due};
pub(crate) use town::{
    tick_check_mail, tick_repair, tick_restock_ammo, tick_smart_destroy, tick_turn_in_quest,
    tick_vendor, turn_in_on_cooldown,
};

mod loot;
pub(crate) use loot::{tick_auto_loot_roll, tick_loot, tick_loot_quest_container, tick_loot_roll};

mod threat;
#[cfg(test)]
pub(crate) use threat::{aoe_threat_pct, high_threat_holds, relative_threat_pct};
pub(crate) use threat::{
    aoe_threat_suppressed, tick_assist_leader, tick_focus_attack, tick_has_tank_focus_target,
    tick_high_threat, tick_lose_aggro, tick_pulling_aggro, tick_tank_assist,
    tick_target_of_attacker, tick_threat_dump,
};

mod combat_control;
#[cfg(test)]
pub(crate) use combat_control::class_snare;
pub(crate) use combat_control::{
    tick_debuff_off_target_attacker, tick_dispel, tick_interrupt, tick_interrupt_enemy_healer,
    tick_resurrect, tick_snare_fleeing_target,
};

mod pvp;
pub(crate) use pvp::{has_nearby_enemy_player, tick_attack_enemy_player};

mod social;
pub(crate) use social::{tick_say_bark, tick_tell_target};

mod buffs;
#[cfg(test)]
#[cfg(test)]
pub(crate) use buffs::find_buff_target;
pub(crate) use buffs::tick_buff;

mod party_support;
pub(crate) use party_support::{
    tick_conjure_for_party, tick_fear_ward_incoming, tick_fear_ward_party, tick_free_rooted_ally,
    tick_give_conjured, tick_protect_low_ally,
};

mod world_leave;
pub(crate) use world_leave::{
    tick_leave_far_away_afk, tick_leave_far_away_seldom, tick_rebind_home_at_inn,
};

mod hazard;
pub(crate) use hazard::{
    aoe_cluster_count, move_to_safe, retreat_dest, tick_move_away_from_hazard,
    tick_register_go_hazards, tick_use_emergency_potion,
};

mod follow;
pub(crate) use follow::{pick_follow_target, tick_follow, tick_guard_return};

mod coordination;
pub(crate) use coordination::{
    tick_attack_released_cc, tick_coordinator_cc, tick_coordinator_hold, tick_dungeon_death_order,
    tick_hold_behind_tank, tick_lead_the_way,
};

mod death;
pub(crate) use death::{corpse_run_give_up, healer_forced};

pub(crate) mod self_sustain;
pub(crate) use self_sustain::{
    tick_cannibalize, tick_conjure_mana_gem, tick_consumables, tick_create_soulstone,
    tick_soulstone_ally, tick_use_mana_gem,
};

/// Terse constructor for [`Bt::Seq`]. Accepts a comma-separated list of
/// child nodes (trailing comma allowed). `PascalCase` matches the variant
/// name for readability — Rust allows this since macros live in their own
/// namespace and there is no `snake_case` lint on macro identifiers.
///
/// ```ignore
/// Seq!(Bt::self_missing(SLICE_AND_DICE), CastOnSelf(SLICE_AND_DICE))
/// // expands to
/// Bt::Seq(vec![Bt::self_missing(SLICE_AND_DICE), CastOnSelf(SLICE_AND_DICE)])
/// ```
#[macro_export]
macro_rules! Seq {
    ($($x:expr),* $(,)?) => {
        $crate::engine::bt::Bt::Seq(vec![$($x),*])
    };
}

/// Terse constructor for [`Bt::Sel`]. See [`Seq!`] for rationale.
#[macro_export]
macro_rules! Sel {
    ($($x:expr),* $(,)?) => {
        $crate::engine::bt::Bt::Sel(vec![$($x),*])
    };
}

#[derive(strum::IntoStaticStr)]
#[cfg_attr(test, derive_where::derive_where(Debug))]
pub enum Bt<W: World + 'static> {
    // ── Compositors ──────────────────────────────────────────────────────
    /// All children must succeed in order. Fails on first failure.
    Seq(Vec<Bt<W>>),
    /// First child that succeeds wins. Fails if all children fail.
    Sel(Vec<Bt<W>>),
    /// Inverts Success ↔ Failure (Running unchanged).
    Not(Box<Bt<W>>),
    /// Run child but always return Success. Used to make a subtree
    /// non-blocking in a Seq — the child's result (including Running)
    /// is discarded so the Seq continues to the next step.
    Optional(Box<Bt<W>>),
    /// Run child at most once per `interval_ms`. Returns Failure when throttled.
    ///
    /// The tree itself is stateless — last-fire timestamps live on the bot in
    /// [`crate::engine::throttles::Throttles`], keyed by the construction
    /// site's `(file, line)` via [`Bt::throttle`]'s `#[track_caller]` capture.
    /// This lets the same `Bt` be safely shared between bots or returned as
    /// `&'static Bt` from encounter `phase_bt()`.
    Throttle {
        key: ThrottleKey,
        interval_ms: u64,
        child: Box<Bt<W>>,
    },
    /// Tick `child` with every movement op it issues stamped as `class` for the per-tick movement
    /// arbiter (`playerbot_world::movement`): the strongest class's request is the one applied at
    /// the end of the tick. Transparent otherwise — returns the child's result. Build it with
    /// [`Bt::move_class`]; leaves never see the arbiter.
    MoveClass(playerbot_world::MoveClass, Box<Bt<W>>),
    /// A registered behaviour (design D31): the child is the behaviour's node, the name its registry
    /// name. Transparent — ticks the child and returns its result; the legacy monitor path skips it
    /// like [`Bt::MoveClass`]. In a traced tick (design D32) it is the decision-trace entry labelled
    /// with the behaviour's name. Built by `behaviours::assemble`, never by hand.
    Named(&'static str, Box<Bt<W>>),

    // ── Conditions — encounter ───────────────────────────────────────────
    /// Unified aura state check. Use the `Bt::self_missing` / `self_has`
    /// / `target_has` / `target_missing` / `self_missing_any_rank` /
    /// `target_missing_any_rank` / `target_aura_stacks_below` helper
    /// constructors on `Bt` for ergonomic call-site construction — this
    /// struct variant is the underlying data model.
    Aura {
        unit: AuraUnit,
        key: AuraKey,
        pred: AuraPred,
    },
    /// Bot has learned `spell_id` (`Player::HasSpell`). Use to gate
    /// talented or optional abilities like Hemorrhage, Stormstrike, or
    /// Metamorphosis before attempting to cast them.
    KnowsSpell(SpellId),
    /// Current target is casting any spell (not necessarily interruptible).
    TargetIsCasting,
    /// This bot is the specified class.
    IsClass(PlayerClass),
    /// This bot has the TANK role.
    IsTank,
    /// This bot is ranged DPS or healer.
    IsRanged,
    /// This bot is melee DPS (not tank, not ranged).
    IsMeleeDps,
    /// At least `count` group members (including self) are below `threshold` HP fraction.
    GroupMembersBelow(u8, f32),

    // ── Conditions — general ─────────────────────────────────────────────
    /// No-op: always succeeds, consumes the tick.
    Noop,
    /// Bot is currently in combat (server flag only — does NOT account for
    /// engagement via attackers list). For FSM-aware combat checks, use
    /// `InCombatFsm` which is true whenever the tick's `ActiveFsm` is Combat.
    InCombat,
    /// Bot is mid-cast or channeling a spell. Used to suppress repositioning
    /// (chase/face/maintain-range) while a cast-time spell is in progress —
    /// re-issuing a movement order cancels the cast server-side.
    IsCasting,
    /// Bot has line of sight to its current target. `.not()` lets a caster
    /// walk closer to clear an obstacle instead of standing unable to cast.
    TargetInLos,
    /// True when the bot's active FSM state is `Combat`. Unlike `InCombat`
    /// (which only checks the server combat flag), this also covers cases
    /// where the bot has attackers but the server hasn't set the flag yet.
    InCombatFsm,
    /// True when the bot's default kit is the design-strict [`KitContext::HumanGroup`] one — it is
    /// in a real player's group, so nothing self-directed (quest / grind / rpg / fishing) may run.
    ///
    /// [`KitContext::HumanGroup`]: crate::bot::settings::KitContext::HumanGroup
    ServesHumanGroup,
    /// True while the bot is purposefully eating/drinking (`Consumables` refreshed
    /// `Key::RecoverActiveMs` within the last [`RECOVERING_FRESH_MS`]). Gates movement that would
    /// stand the bot up mid-meal — the maintenance follow fallback.
    Recovering,
    /// True when the bot is inside a dungeon/raid instance (`instance_id != 0`).
    /// Used to suppress world-map travel — a bot in an instance can't path to a
    /// world destination, so it would just walk to the entrance and back.
    InInstance,
    /// Bot is alive (not dead/ghost).
    IsAlive,
    /// Bot is a ghost (released spirit, corpse running).
    IsGhost,
    /// Bot is on a taxi flight path.
    OnTaxi,
    /// Bot is mounted.
    IsMounted,
    /// Bot is indoors.
    IsIndoor,
    /// Bot is currently moving.
    IsMoving,
    /// Bot's current behavior mode matches.
    ModeIs(BehaviorMode),
    /// Bot's strategy flags contain all of these. Use to gate opt-in
    /// subtrees (RPG branches, RTSC, grind extras, CC management,
    /// combat-order targeting like tank/assist/protect, boost, etc.).
    StrategyEnabled(StrategyFlags),
    /// Bot's reactivity level matches.
    ReactivityIs(Reactivity),
    /// Bot uses mana (not rage/energy/runic power).
    UsesMana,
    /// Compare a numeric resource (HP / mana / rage / energy / combo points /
    /// target HP) against a threshold. Unified replacement for the
    /// proliferating per-resource variants. Reads cleanly as
    /// `Cmp(SelfEnergy, Above(60))`.
    Cmp(Resource, Op),
    /// Bot is positioned in the current target's rear arc
    /// (Backstab / Shred requirement).
    IsBehindTarget,
    /// Bot's main-hand weapon is of the given type.
    MainHandIs(WeaponType),
    /// Bot's off-hand weapon is of the given type.
    OffHandIs(WeaponType),
    /// Bot's ranged slot holds a weapon of the given type.
    RangedIs(WeaponType),
    /// Bot is in the given shapeshift form / warrior stance
    /// (`ShapeshiftForm` enum id — 0=none, 1=cat, 5=bear, 17=battle stance,
    /// 18=defensive stance, 19=berserker stance, 31=moonkin, …).
    InShapeshift(u8),
    /// Bot has at least `n` of `ITEM_ID_SOUL_SHARD` (6265) in inventory.
    /// Warlock shard-cost gate (Summon Imp, Healthstone, Soulstone).
    SoulShardsAtLeast(u8),
    /// Shaman has an active totem in `slot` (0=fire, 1=earth, 2=water, 3=air).
    HasTotem(u8),
    /// Main-hand has a temporary enchant applied (shaman weapon buff,
    /// rogue poison, warrior sharpening stone).
    MainHandEnchanted,
    /// Off-hand has a temporary enchant applied.
    OffHandEnchanted,
    /// At least `n` death-knight rune slots are ready to use (`WotLK` only).
    /// Always fails on Classic/TBC.
    RunesReady(u8),
    /// A boolean setting is enabled.
    SettingEnabled(Setting),
    /// Bot has a focus target set.
    HasFocusTarget,
    /// Bot has a focus target that is a player's explicit order (`attack` / `pull` / RTSC), not the
    /// policy's own defend / assist pick — see `BotSettings::focus_commanded`.
    HasCommandedFocus,
    /// Bot has at least one RTI icon assigned in
    /// `GroupCoordination::tank_focus_targets` that resolves to a live
    /// attackable unit on the server. Used by the combat gate so bots
    /// auto-engage marked mobs without needing an explicit pull — after
    /// `@all tank skull` + marker paint, they charge in and pick up the
    /// marked mob via `AttackRtiPriority`. The field name is legacy —
    /// these assignments are available to every class, not just tanks.
    HasTankFocusTarget,
    /// Bot has a protect target set.
    HasProtectTarget,
    /// There are units attacking this bot.
    HasAttackers,
    /// There are hostile units nearby.
    HasNearby,
    /// Blackboard has a travel destination set.
    HasTravelDest,
    /// Bot has items to sell.
    HasSellableItems,
    /// Equipment durability (average across equipped gear) is below this fraction.
    DurabilityBelow(f32),
    /// The single worst equipped item's durability is below this fraction — the per-item repair
    /// trigger that catches a near-broken weapon the average hides.
    LowestItemDurabilityBelow(f32),
    /// Current target is casting an interruptible spell.
    TargetCastingInterruptible,
    /// Bot is about to pull aggro (threat > 90% of tank).
    PullingAggro,
    /// `lose aggro`: the current target's victim is not the bot (nor, for a tank, another tank) —
    /// the gate on a tank's taunt (`threat::tick_lose_aggro`).
    LoseAggro,
    /// `target of attacker`: a living attacker has the bot as its victim — the trigger behind a
    /// priest's Power Word: Shield (`threat::tick_target_of_attacker`).
    TargetOfAttacker,
    /// `threat` strategy: the bot's relative threat on its current target has
    /// reached the high-threat band (≥80% of the tank's threat) and, projecting
    /// its threat 5s forward, it would overtake the tank. Success → the caller
    /// suppresses the bot's damage rotation for the tick (the proactive
    /// threat-hold). upstream: `HighThreatTrigger` + `ThreatMultiplier` zeroing
    /// threat-generating actions. Failure when ungrouped, below the band, or the
    /// projection shows it won't overtake — so a wrapping `Seq` falls through to
    /// the normal rotation.
    HighThreat,
    /// Bot is Hunter or Warlock (pet classes).
    IsPetClass,
    /// Bot has a pet (alive or dead).
    HasPet,
    /// Bot's pet is alive.
    PetAlive,
    /// Bot's living pet is below `pct`% health — the gate for a pet heal
    /// (Mend Pet). upstream: `PlayerBots` `CastMendPetAction`'s `pet health` check.
    PetHealthBelow(u8),
    /// Bot's pet is not yet Happy (happiness < 3) and should be fed. upstream:
    /// `PetIsHappyValue` (StatsValues.cpp) — the feed trigger fires whenever the
    /// pet is below the Happy band, not only when it is Unhappy.
    PetUnhappy,
    /// Bot should proactively engage based on reactivity + attackers/nearby.
    ShouldEngage,
    /// A hostile enemy PLAYER is within PvP aggro range (or the bot is in a live duel). The gate for
    /// the `pvp` strategy: it makes a bot engage an enemy player regardless of reactivity, matching
    /// upstream `AttackEnemyPlayersStrategy`'s emergency `EnemyPlayerNear` trigger.
    EnemyPlayerNear,
    /// PvP target selection (the `pvp` strategy's emergency "attack enemy player" action): pick the
    /// best nearby enemy player and engage it. upstream `EnemyPlayerValue::Calculate` — duel
    /// opponent first, then a BG flag carrier, then nearest (melee) / lowest-HP (ranged). Fails when
    /// no enemy player is near, so it is transparent and PvE targeting takes over.
    AttackEnemyPlayer,
    /// Bot should flee: an explicit flee command is active
    /// (`BotSettings::flee_override_until_ms` not yet expired), or — under the `flee` strategy —
    /// upstream's `PanicTrigger` (critical HP, out of mana) or `OutNumberedTrigger` (losing on
    /// level-scaled power; never in a dungeon/raid, a raid group or a real player's group), or the
    /// command-set `flee_hp_pct` backstop. A flight that has not shaken the attackers off after
    /// [`FLEE_GIVE_UP_MS`] is abandoned for [`FLEE_RETRY_MS`] so a bot that cannot escape fights back
    /// instead of fleeing until it dies. See `tick_should_flee`.
    ShouldFlee,
    /// Run from the fight to a safe point `[playerbots.distance] flee` yards out (the configured
    /// `fleeDistance`, read live), classified as a flee for the movement arbiter.
    /// upstream: `FleeAction` → `MovementAction::Flee` with `sPlayerbotAIConfig.fleeDistance`.
    FleeFromCombat,
    /// The combat leash: a grouped bot that has strayed beyond its leash (`max_combat_range`
    /// yards) from its master drops what it is doing and runs back toward the master until it is
    /// within half of that, overriding combat positioning. `Failure` (transparent) inside the leash
    /// and for a bot with no master of its own. See `tick_combat_leash`.
    CombatLeash,
    /// The bot is out of its free-move range of its master: further than its follow distance plus a
    /// formation slack. Out of combat this outranks eating/drinking, so a resting bot gets up and
    /// follows a master who walks away instead of sitting while it leaves. `Failure` with no master,
    /// a master on another map, or outside Follow mode. See `tick_out_of_free_move_range`.
    OutOfFreeMoveRange,
    /// The dungeon coordinator's hold on the target just chosen (design D5): while the tank has
    /// no safe lead on it — or the bot's threat has reached its cap under the tank — the bot stops
    /// its swing / auto-shot and `Failure` ends the combat pipeline for the tick. A bot something
    /// is hitting turns on that attacker instead. Transparent (`Success`) without such a hold. See
    /// `engine::bt::coordination::tick_coordinator_hold`.
    CoordinatorHold,
    /// Keep the bot's coordinator crowd-control duty (design D10 / D14): (re)apply its CC on the
    /// assigned mob when it is missing or about to run out — walking into range, laying a hunter's
    /// trap, a rogue's stealth-and-sap. Transparent (`Failure`) while the CC holds or without a duty.
    /// See `engine::bt::coordination::tick_coordinator_cc`.
    CoordinatorCc,
    /// Engage a crowd-controlled mob the coordinator released for the kill, or one wearing skull
    /// (the kill order overriding the CC). Transparent when there is none. See
    /// `engine::bt::coordination::tick_attack_released_cc`.
    AttackReleasedCc,
    /// Between pulls, walk to and hold this bot's spot behind the tank, as coordinator positioning
    /// (design D14). Always `Failure` — it only claims the movement. See
    /// `engine::bt::coordination::tick_hold_behind_tank`.
    HoldBehindTank,
    /// Lead the group through the dungeon route (design §16 D27): walk to and hold the
    /// coordinator's lead spot, as coordinator positioning. Always `Failure` — it only claims the
    /// movement. See `engine::bt::coordination::tick_lead_the_way`.
    LeadTheWay,
    /// Carry out a dead bot's coordinator death order in a bot-led run (design §16 D27): release,
    /// or hold still for a groupmate's rez. See `engine::bt::coordination::tick_dungeon_death_order`.
    DungeonDeathOrder,
    /// A ghost whose body lies on another map (released out of an instance): travel back to it —
    /// the entrance revives it on the way in. See `engine::bt::death::tick_run_back_to_corpse`.
    RunBackToCorpse,

    // ── Conditions — target / location / group state ───────────────
    /// Current target is actively casting the given spell id
    /// (`MockUnit::is_casting && casting_spell_id == spell`). Use
    /// as an interrupt gate when a specific breakable cast is required
    /// (`PlayerBots`' `TargetCastingSpellTrigger`).
    TargetCastingSpell(SpellId),
    /// Succeeds with `pct` chance (0..=100). Deterministic per `(tick,
    /// bot)` — rerolled each tick from `(server_time_ms, bot_handle)`.
    /// Good enough for jitter / random-emote / jump gating; strategies
    /// that need cryptographic entropy should draw from a real RNG on
    /// `BotState`. `pct == 0` always fails, `pct >= 100` always succeeds.
    RandomChance(u8),
    /// Bot's current world zone matches (`MockBot::zone_id`).
    InZone(u32),
    /// Bot's current world map matches
    /// (`MockBot::self_.pos.map_id`).
    InMap(u32),
    /// Group exists and has a marked unit for the bot's preferred assist
    /// raid target icon (`BotSettings::preferred_rti_icon`, default
    /// skull=7). Looks up `MockBot::group_raid_target_icons`.
    RtiAssistTargetValid,
    /// Group exists and has a marked unit for the bot's preferred CC
    /// raid target icon (`BotSettings::preferred_cc_rti_icon`, default
    /// square=5).
    RtiCcTargetValid,
    /// Bot is in a group with no tank assigned.
    PartyNoTank,
    /// Bot is in a group with no healer assigned.
    PartyNoHealer,
    /// Bot's master is mounted. Fails when no master is set.
    MasterIsMounted,
    /// Bot's master is within line of sight (`has_los`). Fails when no
    /// master is set.
    InLosOfMaster,
    /// Bot's master is within the configured react distance (`[playerbots.distance] react`,
    /// upstream `aiReactDistance`, default 150y). Fails when no master is set.
    InReactRangeOfMaster,
    /// Bot's mode is `Follow` and a master guid is set. Use as a cheap
    /// precondition to formation/positioning leaves that only make
    /// sense while actively following a player.
    IsFollowingMaster,
    /// A human master guid is set (regardless of mode). `.not()` identifies a
    /// bot with no human commanding it — e.g. an old-raid bot orphaned when its
    /// leader left the group.
    HasMaster,
    /// A master other than the bot itself is set. A player's own character on Auto (`.bot self`)
    /// is its own master, so `.not()` holds for it and for a masterless bot alike: the gate for
    /// errands that a commanded or grouped bot leaves alone but a character on Auto still runs,
    /// as Silvermoon's Auto mode did.
    HasOtherMaster,
    /// The bot's committed out-of-combat purpose (see `bot::purpose`) is `Town`.
    /// Reads the `BotPurpose` blackboard discriminant. Used to let an autonomous
    /// bot hanging around town act like a real tradeskiller (craft) even when the
    /// `rpg craft` strategy flag is off.
    PurposeIsTown,
    /// Bot's mode is `Follow` and the group has a tank that isn't this
    /// bot. Used by DPS/healer-specific follow-the-tank subtrees.
    IsFollowingTank,
    /// Bot has a configured protect target (`BotSettings::protect_target`)
    /// that is alive and below full HP. Gate for the protect-target
    /// reactive path.
    HasProtectTargetDamaged,

    // ── Conditions — target type discrimination ─────────────────────
    /// Current target is a player character. Decided from the target
    /// guid's high bits via `World::unit_kind` — no live Unit
    /// lookup, so this is cheap enough to gate PvP-only subtrees on
    /// every tick. Fails when no target is set.
    TargetIsPlayer,
    /// Current target is a pet (hunter/warlock pet, etc.). Same cheap
    /// guid-bit check as `TargetIsPlayer`. Used by pet-cleanup subtrees
    /// so CC/kill priority lists can deprioritize or skip pets.
    TargetIsPet,
    /// Current target is a critter (`Creature::IsCritter`). Unlike the
    /// player/pet variants, this requires resolving the live Creature
    /// on the bot's map, so prefer gating expensive subtrees with a
    /// cheaper check (target exists, is attackable) first. Used to
    /// suppress bot aggression on ambient wildlife.
    TargetIsCritter,

    // ── Conditions — party / dispel / res / consumables ────────────
    /// Some nearby party member carries a debuff the bot can dispel from
    /// the requested `DispelSchool`. Wraps
    /// `World::find_dispellable_target` with the school filter —
    /// pass `DispelSchool::Any` to match any school. Succeeds whenever a
    /// candidate exists (the actual spell pick lives in the dispel
    /// action leaf).
    PartyMemberNeedsDispel(DispelSchool),
    /// Some nearby party member is dead and can be resurrected. Wraps
    /// `World::find_dead_party_member`. Does not distinguish
    /// combat vs out-of-combat — class-specific res leaves (Rebirth
    /// vs Resurrection) handle that gating themselves.
    PartyMemberNeedsRes,
    /// Some party member (including self) has HP strictly below
    /// `threshold` (0.0..=1.0). Delegates to
    /// `crate::combat::targeting::find_heal_target`, so the scan order
    /// matches what the heal action leaves will actually cast on.
    /// `threshold = 1.0` succeeds as soon as anyone is off full HP.
    PartyMemberNeedsHeal(f32),
    /// Bot has at least one usable buff potion in bags (stat/damage
    /// elixir, e.g. Mongoose, Greater Arcane Elixir). Used as a gate
    /// before `UseBuffPotion` / `UseUtilityPotion` leaves. Calls
    /// `World::find_potion_in_bags(0)` which returns the item
    /// id of the first match (0 if none).
    HasBuffPotionAvailable,
    /// Bot's shared potion item cooldown (category 4) is ready. Pair
    /// with `HasBuffPotionAvailable` in a `Seq` to avoid wasting cast
    /// cycles on a potion that is still on cooldown.
    PotionCooldownReady,

    // ── Conditions — 11d: PvP / duel / reputation ───────────────────────
    /// Bot is currently PvP-flagged (`Player::IsPvP`). Gate for
    /// PvP-only strategies (battleground stay-on-target, world-PvP
    /// opportunistic aggression).
    PvpFlagged,
    /// Bot is in an active duel (`duel_state` == 2 — countdown has
    /// finished and the fight has started). Used to switch into
    /// dueling combat mode and suppress party-support reactions.
    InDuel,
    /// Bot has an open duel request / countdown (`duel_state` == 1 —
    /// `Player::duel` is set but `startTime == 0`). Gate for the
    /// auto-accept / decline decision layered on top of the `accept
    /// duel` setting.
    DuelRequested,
    /// Bot's reputation rank with `faction_id` is strictly below
    /// `rank`. Matches `PlayerBots`' `RepWithFactionBelowTrigger` — used to
    /// pick faction-appropriate quests / vendors only while standing
    /// has room to grow. `ReputationRank::Neutral` is the default
    /// return when the bot has no record for the faction, so a
    /// `RepWithFactionBelow(f, Neutral)` always fails on an unknown
    /// faction (which is the correct `PlayerBots` behaviour — neutral isn't
    /// "below" neutral).
    RepWithFactionBelow(u32, ReputationRank),

    // ── Conditions — 11e: quest / recipe / item ─────────────────────────
    /// Bot's bags hold at least `n` copies of `item_id`. Wraps
    /// `World::bot_item_count` (backpack + equipped bags, not
    /// bank). Used by the reagent-availability gate in buff / enchant /
    /// consumable strategies that need to skip themselves when the bot
    /// is out of stock (e.g. priest Inner Fire without Holy Candles,
    /// mage Arcane Intellect without Arcane Powder). `n == 0` always
    /// succeeds — the count is compared with `>=`.
    ItemInBagsCount(ItemId, u32),
    /// Bot has learned `spell_id` as a recipe / ability. `PlayerBots` treats
    /// recipes and spells identically at the trigger layer (both live
    /// in the player's spell book), so this is just a `knows_spell`
    /// forwarder. Used by professions strategies that switch between
    /// "learn recipe" and "craft recipe" branches. Note that the
    /// `World::knows_spell` trait default returns `true` — the
    /// `BtTestWorld` test stub overrides it to check an explicit
    /// `known_spells` set so the negative branch is testable; custom
    /// mocks that exercise this variant should do the same.
    HasRecipe(SpellId),
    /// Quest with `quest_id` is currently accepted (entry present in
    /// the bot's quest log, regardless of completion state). `PlayerBots`'
    /// `QuestInLogTrigger` — used by grind / travel strategies that
    /// only enable themselves while the corresponding quest is active,
    /// so the bot doesn't wander out to a quest zone for a quest it
    /// never picked up.
    QuestInLogActive(u32),
    /// Quest with `quest_id` is in the log AND is marked complete
    /// (objectives done, ready to turn in). `PlayerBots`'
    /// `QuestCompletedTrigger` — gates the "head back to the quest
    /// giver" branch of travel strategies. A quest that isn't in the
    /// log at all returns Failure (use `QuestInLogActive` to
    /// distinguish "not started" from "in progress").
    QuestInLogComplete(u32),

    /// Drink a health/mana potion from bags when hp/mana is critical.
    UseEmergencyPotion,
    /// Equip larger bags sitting in the backpack into bag slots.
    EquipBetterBags,
    // ── Movement — encounter ─────────────────────────────────────────────
    /// Register every gameobject of `entry` the bot can see as a hazard of `radius` yards, remembered
    /// for `duration_ms`, and report whether the bot is standing inside one. `Success` when inside a
    /// hazard (so `MoveAwayFromHazard` then runs), `Failure` otherwise — but the hazards are cached
    /// either way, so the bot keeps avoiding them for their whole duration even after they despawn.
    /// `(entry, radius, duration_ms)`. upstream: `CloseToGameObjectHazardTrigger`.
    RegisterGoHazards(u32, f32, u64),
    /// Step out of the remembered hazard the bot is standing in, to a point clear of EVERY hazard and
    /// reachable — trying 10 directions around the hazard (biased perpendicular to the current target
    /// so a melee bot keeps the boss in arc). `Running` while relocating; `Failure` when not inside
    /// any hazard or no safe exit is found. upstream: `MoveAwayFromHazard` consuming `HazardsValue`.
    MoveAwayFromHazard,
    /// Dodge an area effect — move to nearest safe position.
    FleeToSafe(f32),
    /// Move away from allies (exploding debuff).
    MoveAwayFromRaid(f32),
    /// Keep at least this distance from current target.
    MaintainRange(f32),
    /// Stay within a distance band from current target (min, max).
    /// If too close (< min), backpedal away. If too far (> max), approach.
    /// Returns Failure when already in band (lets tree continue to casts).
    MaintainRangeBand(f32, f32),
    /// Back out of the current target's model: when the bot is standing inside the target's
    /// bounding radius (clipped into a large mob), step to its edge. Failure when not inside, so
    /// melee positioning falls through to the normal stick/behind. upstream:
    /// `MoveOutOfEnemyContactAction` / `InsideTargetValue`.
    MoveOutOfContact,
    /// Step off a friendly unit the bot is standing inside (idle bot piles at vendors / quest hubs /
    /// flight masters): when within a nearby friendly's bounding radius, move to a reachable point
    /// nearby. Failure when not crowded. Hostile overlap is melee positioning's job
    /// ([`Bt::MoveOutOfContact`]). upstream: `CollisionTrigger` → `MoveOutOfCollisionAction`.
    MoveOutOfCollision,
    /// Cosmetic bunny-hop: an in-place jump, but only while the bot is actually moving, so a real
    /// player's running-jump habit shows without a standing bot twitching. Gate the cadence with
    /// [`Bt::RandomChance`] + a throttle. Failure when standing still. upstream: `RpgJumpStrategy` /
    /// `FollowJumpStrategy` (`jump::random`).
    Jump,
    /// Cosmetic mount special animation (rearing/flip): plays the bot's mount-special anim for
    /// nearby observers, but only while mounted and standing still. Gate the cadence with
    /// [`Bt::RandomChance`] + a throttle (the `emote` strategy's "random" trigger). Failure when not
    /// mounted or moving. upstream: `MountAnimAction` (`EmoteStrategy`).
    MountAnim,
    /// Leave the group because its leader is AFK: an autonomous (no-real-master) bot whose group
    /// leader is flagged AFK leaves, but only if `LeaveFarAwayAction::isUseful` also holds (the same
    /// staleness/death/level/grouper gate as the periodic [`Bt::LeaveFarAwaySeldom`]). Failure when
    /// the bot has a real master, isn't grouped, the leader isn't AFK, or `isUseful` is false.
    /// upstream: `GroupStrategy` "leader is afk" trigger → `LeaveFarAwayAction`.
    LeaveFarAwayAfk,
    /// Periodically leave a drifted group: the `seldom` random trigger fires `LeaveFarAwayAction`,
    /// which leaves only when `isUseful` holds — the bot is a solo grouper, has died too often, is far
    /// off the leader's level, or has made no XP/honor progress for 15 min. Failure otherwise.
    /// upstream: `GroupStrategy` "seldom" trigger → `LeaveFarAwayAction`.
    LeaveFarAwaySeldom,
    /// Move behind current target (avoid cleave/tail).
    MoveBehind(f32),
    /// Move to current target's flank — outside both the front cleave/breath
    /// cone and the rear arc. For tail-sweeping dragons (Onyxia, Nefarian, …)
    /// where "behind" is the tail-sweep zone, so melee must attack from the
    /// side. Returns Failure when already at the flank (lets the rotation run).
    MoveToFlank(f32),
    /// Stop all movement.
    HoldPosition,
    /// Move to encounter safe zone (Heigan dance).
    MoveToSafeZone,

    // ── Movement — world ─────────────────────────────────────────────────
    /// Stop bot movement.
    StopMoving,
    /// Follow group leader/tank at follow distance.
    Follow,
    /// Return to guard position.
    GuardReturn,

    // ── Combat — encounter ───────────────────────────────────────────────
    /// Cast a spell on self (GCD + cooldown gated).
    CastOnSelf(SpellId),
    /// Cast a spell on current target (GCD + cooldown gated).
    CastOnTarget(SpellId),
    /// Cast a ground-targeted `AoE` at the current target's position.
    /// Used for channeled/placed `AoEs` like Blizzard, Flamestrike, Rain of Fire.
    CastAoEOnTarget(SpellId),
    /// Cancel one of the bot's own auras — the bot-side `CMSG_CANCEL_AURA` a player sends by
    /// right-clicking a buff. It is what leaves a form the way a player leaves one: a form aura is
    /// never dropped by casting through it, so a rotation that needs a spell its own form forbids
    /// must cancel the form first. Off the global cooldown, and Success even when the aura is
    /// absent — put it behind an aura check when the distinction matters.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModShapeshift` (a form is
    /// left by removing its aura), driven by `WorldSession::HandleCancelAuraOpcode`.
    CancelSelfAura(SpellId),
    /// Cast a heal on the lowest-HP group member (including self) below threshold.
    HealLowest(SpellId, f32),
    /// Cast a heal on the lowest-HP party member (not self) below threshold.
    HealInjuredParty(SpellId, f32),
    /// Move toward current target if farther than the specified distance.
    StickToTarget(f32),
    /// Attack nearest hostile unit (add phases).
    AttackNearest,
    /// Focus-fire the lowest-current-HP creature among the bot's attackers — the DPS default
    /// after RTI marks, securing kills. PvE only (players skipped). upstream:
    /// `DpsTargetValue` / `LeastHpTargetValue` (`FindLeastHpTargetStrategy`).
    AttackLeastHp,
    /// Interrupt a nearby enemy (other than the current target) casting a positive spell — an
    /// enemy healer — with the bot's class interrupt (Kick/Bash/Pummel/Silence). Failure when
    /// none is in interrupt range. upstream: `InterruptEnemyHealerTrigger` / `EnemyHealerTargetValue`.
    InterruptEnemyHealer,
    /// Mage: conjure a mana gem when the bag holds none, so one is ready before combat. Failure
    /// when a gem is already carried or no conjure rank is known. upstream: `NoManaGemTrigger` →
    /// `CastConjureManaGemAction`.
    ConjureManaGem,
    /// Mage: use the best mana gem in the bag to restore mana. Failure when none is carried or it is
    /// on cooldown. upstream: `UseManaGemAction` (the "mana gem" low-mana action).
    UseManaGem,
    /// Mage: hand a conjured food (`true`) or water (`false`) stack to a nearby party member that
    /// has none. Failure when the mage carries none or every member already has some. upstream:
    /// `GiveFoodAction` / `GiveWaterAction` (`PartyMemberWithoutItemValue`).
    GiveConjured(bool),
    /// Mage: conjure a food (`true`) or water (`false`) stack *for the party* — when a nearby member
    /// has none and the mage isn't already carrying a shareable stack, so `GiveConjured` then has
    /// something to hand over. Failure for non-mages, when no member needs it, when a stack is already
    /// carried, or when no conjure rank is known. upstream: `PartyMemberWithoutFood/Water` trigger →
    /// `CastConjureFood/WaterAction`.
    ConjureForParty(bool),
    /// Warlock: create a soulstone when the bag holds none, so one is ready to hand out. Failure
    /// when one is already carried or no rank is known. upstream: the "no soulstone" →
    /// `CastCreateSoulstoneAction`.
    CreateSoulstone,
    /// Warlock: use a carried soulstone on a healer/tank party member that lacks the resurrection
    /// buff (res insurance). Failure when no soulstone is carried or no eligible ally is in range.
    /// upstream: `SoulstoneTrigger` / `CastSoulstoneAction` (`PartyMemberToSoulstone`).
    SoulstoneAlly,
    /// Paladin: Blessing of Protection a low-HP party member that an enemy is attacking, as an
    /// emergency physical-damage immunity. Knows-gated; skips allies with Forbearance. Failure when
    /// not known or no eligible ally. upstream: `ProtectPartyMemberTrigger` (`PartyMemberToProtect`).
    ProtectLowAlly,
    /// Forsaken: Cannibalize a nearby humanoid/undead corpse to recover HP/mana out of combat.
    /// Knows-gated; Failure when at near-full health or no corpse is in reach. upstream:
    /// `CannibalizeTrigger` / `CastCannibalizeAction`.
    Cannibalize,
    /// Rebind the hearthstone at a nearby innkeeper when the current home is far away, so the bot
    /// recalls near where it operates. Out-of-combat; the seam Fails when not at an inn or already
    /// bound nearby. upstream: `RpgHomeBindTrigger` → `SetHomeAction`.
    RebindHomeAtInn,
    /// Fire a non-teleport DBC area trigger the bot just walked into — earning exploration credit and
    /// tavern rest a real player would get from crossing it (a bot has no client to send
    /// `CMSG_AREATRIGGER`). Teleport portals are skipped. Success when one fired. upstream:
    /// `AreaTriggerAction`.
    ActivateAreaTrigger,
    /// Grouped bot: ping the party minimap and say a heads-up when a gathering node its own
    /// profession can work is in sight. Pure social callout (the bot still gathers via the gather
    /// subtree). Success when it called one out. upstream: `RevealGatheringItemAction`.
    RevealGatheringNode,
    /// Untick the at-war flag on factions the bot is needlessly flagged at-war with, so
    /// neutral/unfriendly factions stop treating it as an enemy. Success when it cleared any.
    /// upstream: `AtWarTrigger` → `NoWarStrategy` (opt-in upstream; run as always-on upkeep here,
    /// like the server's own standing-driven `auto_toggle_at_war`).
    ClearNeedlessWar,
    /// Dwarf priest: keep Fear Ward up on a party member (self included) that lacks it — anti-fear
    /// insurance. Knows-gated (only dwarf priests learn it), single rank. Failure when not known or
    /// everyone in range is already warded. upstream: `FearWardTrigger` / `CastFearWardAction`.
    FearWardParty,
    /// Dwarf-priest reactive: pre-ward an unwarded ally the instant an enemy starts a fear cast
    /// (bypasses the proactive `FearWardParty` throttle). Failure when no fear is incoming or all
    /// allies are already warded. upstream: `TargetOfFearCastTrigger` → `CastFearWardAction`.
    FearWardIncoming,
    /// Paladin: Blessing of Freedom a rooted or snared group member (self included) to free them.
    /// Failure for non-paladins, when nobody is rooted, or when it's already up. upstream:
    /// `PartyMemberRootedTrigger` → `CastBlessingOfFreedomOnPartyAction`.
    FreeRootedAlly,
    /// Spread a debuff: cast `.0` on an attacker *other than the current target* that lacks every
    /// rank in `.1` (a second mob without the bot's Hunter's Mark / sting / dot), so it isn't only
    /// applied to the focus target. Failure when every attacker already has it or none is castable.
    /// upstream: `DebuffOnAttackerTrigger` / `AttackerWithoutAuraTargetValue`.
    DebuffOffTargetAttacker(SpellId, &'static [SpellId]),
    /// Snare a fleeing or chasing attacker: cast the bot's class snare (Hunter Concussive Shot,
    /// Druid Entangling Roots, Paladin Hammer of Justice, Warlock Curse of Exhaustion) on the first
    /// in-range attacker that is fleeing or actively chasing and doesn't already have the snare.
    /// Failure for classes without a snare, or when no runner/chaser is in reach.
    /// upstream: `SnareTargetTrigger` / `SnareTargetValue`.
    SnareFleeingTarget,
    /// Focus-fire the nearest hostile with this NPC entry id (add phases:
    /// Sons of Flame, Onyxian Whelps, Spawn of Mar'li, Jin'do's totems, …).
    /// Success when one is found and attacked, Failure when none are nearby.
    FocusNearestEntry(u32),
    /// Freeze completely: stop moving AND stop auto-attacking, and (by
    /// returning Success) suppress the rotation so no new casts go out. For
    /// "do nothing or die" mechanics like Mandokir's Threatening Gaze.
    FreezeActions,
    /// Taunt current target.
    Taunt,

    // ── Combat — reactive ────────────────────────────────────────────────
    /// Class-appropriate interrupt on current target.
    Interrupt,
    /// Find and dispel a debuff on a party member.
    DispelParty,
    /// Resurrect a dead party member (class-appropriate).
    ResurrectParty,
    /// Dump threat with class-appropriate ability.
    ThreatDump,
    /// Attack the focus target.
    FocusAttack,
    /// `tank assist`: switch to the group attacker the tank holds least threat on, when that mob is
    /// not already on it (`threat::tick_tank_assist`).
    TankAssist,
    /// Assist: attack leader/tank's target.
    AssistLeader,
    /// Protect: attack mobs hitting the protect target.
    ProtectAttacker,

    // ── World actions ────────────────────────────────────────────────────
    /// Accept a pending resurrect from another player.
    AcceptResurrect,
    /// Release the spirit (become a ghost at the graveyard) so the bot can
    /// corpse-run. Success when it releases this tick, Failure if already a
    /// ghost (so the death tree falls through to the corpse run).
    ReleaseSpirit,
    /// Reclaim the corpse — resurrect when the ghost is standing on its body.
    /// Failure when not yet there, so the corpse run keeps moving.
    ReclaimCorpse,
    /// Move toward corpse position (ghost run).
    CorpseRun,
    /// Move the ghost toward the nearest graveyard (where a spirit healer stands). The revive path
    /// when the bot must spirit-heal but no spirit healer is in interaction range — e.g. a ghost that
    /// was relocated away from its graveyard, or whose corpse has expired. Returns Running while
    /// walking, Failure when there is no graveyard to head to. Once at the graveyard [`UseSpiritHealer`]
    /// resurrects it.
    MoveToGraveyard,
    /// Use spirit healer as last resort.
    UseSpiritHealer,
    /// Condition: the dead bot should revive at the spirit healer instead of running back to its
    /// corpse — it's dying in a loop (death count over the threshold), has no corpse or one too far
    /// off, has been dead too long, or mobs camp the body. Broken gear is no reason: the healer's
    /// durability loss and sickness kept broke bots dying (Silvermoon). A bot under a real player's command waits for the
    /// master instead. upstream: `ShouldSpiritHealerValue` (the durability/ress-sickness/death-count
    /// gates).
    ShouldSpiritHealer,
    /// Check if any group member is alive (for waiting for rez).
    HasAliveGroupMember,
    /// Record death timestamp if not already set (use in Seq with `IsAlive.not()`).
    RecordDeathTime,
    /// Check if the bot has been dead for less than N milliseconds.
    DeadForLessThan(u64),
    /// Mount up for travel.
    MountUp,
    /// Dismount.
    Dismount,
    /// Find and loot nearby corpses.
    LootNearest,
    /// Walk to and loot a nearby gameobject container (chest/box) that holds a
    /// still-needed quest item — e.g. Scavenging Deathknell's Equipment Boxes.
    LootQuestContainer,
    /// Buy still-needed quest items a nearby vendor sells (e.g. Coarse Thread).
    BuyQuestItems,
    /// Find vendor NPC, approach, sell grey items.
    VendorSellGrey,
    /// When bags are critically full, destroy the most expendable items by item-usage priority
    /// (junk first, then cheap sellables, then trade-skill/use). upstream: `SmartDestroyItemAction`.
    SmartDestroyJunk,
    /// Find repair NPC, approach, repair equipment.
    RepairEquipment,
    /// When low on ammo, find a vendor that stocks the right ammo, approach,
    /// buy enough to top up, and equip it. No-op for non-ammo classes / when
    /// already stocked / when no vendor is nearby.
    RestockAmmo,
    /// Turn in a completed quest to nearby NPC.
    TurnInQuest,
    /// Accept available quests from nearby NPC.
    AcceptQuests,
    /// Drop grey (trivial / no-XP) quests from the log so the bot stops
    /// carrying and trying to work quests that no longer reward anything.
    AbandonGreyQuests,
    /// Attack a quest-relevant mob.
    AttackQuestMob,
    /// Use a nearby gameobject that satisfies a "use object" quest objective.
    UseQuestObject,
    /// Talk to a nearby friendly NPC that satisfies a "speak to" quest
    /// objective (grants the talk credit). Failure when none is in reach.
    TalkToQuestNpc,
    /// Follow the NPC currently escorting the bot (escort quests), so the
    /// escort keeps progressing. Failure when no escort is active.
    EscortQuestNpc,
    /// For a far blackboard travel destination, walk to the nearest flight
    /// master and take a taxi toward it (faster + safer than walking). Falls
    /// through (Failure) for near destinations so walking handles them.
    TakeTaxi,
    /// For a travel destination on a different continent (map), board a
    /// boat/zeppelin toward it. Falls through (Failure) when the destination
    /// is on the bot's current map.
    CrossContinentTravel,
    /// Move toward blackboard travel destination, clear on arrival.
    TravelToBlackboard,
    /// Select a travel destination based on the bot's current goals and
    /// write it to the blackboard. Used by quest/grind/wbuff modes to
    /// pick a destination before `TravelToBlackboard` navigates there.
    ChooseTravelTarget,
    /// Revive a dead pet.
    RevivePet,
    /// Heal a wounded pet (Hunter Mend Pet). upstream: `PlayerBots` `CastMendPetAction`.
    MendPet,
    /// Summon pet if none exists.
    SummonPet,
    /// Feed unhappy pet (Hunter).
    FeedPet,
    /// Command the pet to attack the bot's current target (`PlayerBots`
    /// `AttackAction`). Without this a defensive pet ignores a fresh pull.
    PetAttack,
    /// Find and attack a level-appropriate mob for grinding.
    GrindTarget,
    /// Condition: a grindable mob is right underfoot (within a short radius),
    /// so a bot that is merely travelling somewhere should kill it first
    /// rather than walk past it. Success when such a mob is in reach, Failure
    /// otherwise — used to seed an opportunistic grind ahead of travel.
    GrindMobUnderfoot,

    // ── Actions — 11f: generic movement / positioning ───────────────────
    /// Kite away from the current target: if the bot is within `dist`
    /// yards of its target, move to a point on the line *target→bot*
    /// extended out to `dist * 2` yards. Mirrors `PlayerBots`' kite behaviour
    /// for ranged classes (mage frost kite, warlock drain kite,
    /// hunter concussive kite). Returns `Failure` when there is no
    /// target, the bot is already outside `dist`, or pathing fails;
    /// returns `Running` while walking out. Strategies usually gate
    /// this on an attacker-in-melee condition so it doesn't fire
    /// while the bot is at a safe range already.
    KiteFromTarget(f32),
    /// Close to melee range on the current target: if the bot is
    /// farther than `dist` yards, move to the target's position.
    /// Counterpart to `KiteFromTarget` for melee engagers — mirrors
    /// the `PlayerBots` "close to target" reach leaves woven through the
    /// warrior / rogue / feral / DK rotations. Semantically
    /// equivalent to `StickToTarget(dist)` but kept as its own
    /// variant for strategy readability. Returns `Running` while
    /// moving, `Failure` when there is no target or the bot is
    /// already inside `dist`.
    CloseToTarget(f32),
    /// Ensure auto-attack / auto-shoot is engaged on the current target.
    /// Called each tick in the combat wrapper after targeting resolves.
    /// For ranged-equipped bots, calls `auto_shoot` to start/maintain
    /// Auto Shot (bow/gun/crossbow) or Shoot (wand). For melee bots
    /// (or when `auto_shoot` fails), calls `auto_attack(true)` to engage
    /// melee swings. Always returns Success so it doesn't block the
    /// combat pipeline Seq.
    EngageTarget,
    /// Face the current target. After move_to-based positioning (retreat,
    /// kite, etc.) the bot faces the movement direction, not its target.
    /// This leaf issues a chase(target, `current_dist`, 0) so the server's
    /// `MoveChase` generator rotates the bot toward the target. Always
    /// returns Success (fire-and-forget) so it doesn't block the pipeline.
    FaceTarget,
    /// Face 180 degrees away from the current target. Stops movement and
    /// sets the bot's orientation to point directly away from the target.
    /// Used before Blink or other directional abilities so the bot runs/
    /// teleports away from the mob instead of through it. Returns Success
    /// after setting facing, Failure if no target.
    FaceAwayFromTarget,
    /// Stop auto-attack and disengage. Used when entering Passive mode
    /// so previously-engaged auto-attack doesn't keep swinging.
    Disengage,
    /// Make the bot's pull while it has one — walk into the class pull action's range, stop, fire
    /// it, hold or walk back, end it — answering `Running` throughout so nothing else moves or
    /// retargets the bot; transparent (`Failure`) without a pull. See `combat::pull` and
    /// `tick_pull`. upstream: `PullStrategy` + `PullActions.cpp` + `PullEndTrigger`.
    Pull,

    // ── Actions — 11g: RTI / CC targeting ───────────────────────────────
    /// Mark the current target with the bot's `preferred_rti_icon` setting.
    /// Returns Failure when the setting is `None` (user ran `rti clear`),
    /// so the throttle parent doesn't block subsequent ticks. This allows
    /// users to disable RTI marking at runtime without rebuilding the tree.
    MarkRtiPreferred,
    /// Cast `spell` on the unit currently wearing the bot's
    /// `BotSettings::preferred_cc_rti_icon` (default square=5).
    /// Falls through to Failure when no mob wears the icon, the
    /// spell is on cooldown, or `can_cast` rejects the pairing.
    /// Used by CC-assignment strategies where the lead calls a
    /// target and each CC'er's tree picks its own icon.
    CcCastOnRti(SpellId),
    /// Cast `spell` on the nearest attackable unit that is NOT the
    /// bot's current target and does NOT already carry `spell`'s
    /// aura. Mirrors the `PlayerBots` trigger vocabulary ("cc near" vs
    /// "cc rti").
    CcCastOnNearest(SpellId),
    /// Unified RTI target acquisition for every class/role. Runs three
    /// phases in order:
    ///
    /// 1. **Assigned multi-select** — if the bot has one or more RTI
    ///    icons assigned via `GroupCoordination::tank_focus_targets`
    ///    (set by `@<bot> tank <icon>` / `@all tank <icon>` or a pull
    ///    command), walk them in canonical kill order and engage the
    ///    first live attackable mob. Tank-flagged bots additionally run
    ///    cooperation/taunt logic so multiple tanks on the same mark
    ///    don't steal threat from each other.
    /// 2. **Preferred icon** — fall back to the bot's
    ///    `preferred_rti_icon` (configured via `rti <icon>` or the
    ///    addon's "Mark current target" button) when there are no
    ///    assignments.
    /// 3. **Canonical kill order** — if nothing above matched, walk
    ///    skull → cross → square → moon → triangle → diamond → circle
    ///    → star and engage the first marked mob found.
    ///
    /// Returns `Failure` when no RTI-marked mob exists or the attack
    /// call is refused, letting the parent `Sel` fall through to
    /// `AssistLeader` / `AttackNearest`.
    AttackRtiPriority,

    // ── Actions — cross-class reactive combat ─────────────────
    /// Wait for a pulled mob to reach melee range before engaging.
    /// Prevents the bot from charging out to meet the mob mid-pull,
    /// which would defeat the purpose of pulling back. Returns
    /// Running while waiting, Success once an attacker is in melee
    /// range (≤ 8 yards), Failure if no target exists.
    WaitForAttack,
    /// Pre-heal: cast a heal on the pull target / tank just before
    /// or as combat starts. Used by healer specs to front-load
    /// healing. Failure for non-healer roles or when no injured
    /// party member exists.
    PreHeal,
    /// Interrupt the bot's own cast-in-progress to react to an
    /// emergency (e.g. cancel a long heal to counterspell an enemy).
    /// Returns Success if a cast was interrupted, Failure if the bot
    /// was not casting.
    HealInterrupt,

    // ── Actions — 11h: consumables / racials / trinkets ────────────────
    /// Use a stat/damage buff elixir from the bot's bags. Looks up the
    /// first buff potion via `find_potion_in_bags(0)`, gates on
    /// `potion_cooldown_ready`, and consumes it via `use_item` on self.
    /// Strategies pair this with `HasBuffPotionAvailable` and
    /// `PotionCooldownReady` conditions so the BT short-circuits cheaply
    /// before hitting the use path.
    UseBuffPotion,
    /// Use a utility potion (Free Action, Swiftness, Invulnerability)
    /// from the bot's bags. Same path as `UseBuffPotion` but with
    /// `find_potion_in_bags(1)`. Utility potions share the potion
    /// category-4 cooldown.
    UseUtilityPotion,
    /// Cast a racial ability on self. Wraps `CastOnSelf` with an
    /// additional `knows_spell` gate so strategy files can
    /// unconditionally list racials without worrying about the bot's
    /// actual race. Example: Stoneform (20594), Berserking (20554),
    /// Arcane Torrent (28730), War Stomp (20549). Failure when the
    /// spell is unknown, on cooldown, or the GCD is active.
    UseRacial(SpellId),

    // ── Actions — 11i: social / group ──────────────────────────────────
    /// Leave the bot's current group/raid. Failure when not grouped.
    LeaveGroup,
    /// Accept a pending ready check. Failure when no check is active.
    AcceptReadyCheck,
    /// React to a real player opening a trade and pressing Accept: accept a fair gold gift
    /// (`trader_money` ≥ the bot's own offered gold) and fold the surplus into the persistent
    /// trade-familiarity discount with that player — the discount `HireAction` later reads. Item-
    /// bearing trades are left to the trade-give/enchant flows. Failure when no fair offer is
    /// pending. upstream: the `TRADE_STATUS_TRADE_ACCEPT` money branch of `TradeStatusAction` +
    /// `RandomPlayerbotMgr::AddTradeDiscount`.
    AcceptTradeRequest,
    /// Accept an incoming duel request. Failure when `duel_state` != 1.
    AcceptDuelRequest,
    /// Decline an incoming duel request. Failure when `duel_state` != 1.
    DeclineDuelRequest,
    /// Accept a pending warlock/meeting-stone summon.
    AcceptSummon,
    /// Interact with a nearby meeting stone to queue for summoning.
    UseMeetingStone,

    // ── Actions — 11j: world interaction / economy ─────────────────────
    /// Mail an item to the master.
    MailItem,
    /// Check the bot's mailbox.
    CheckMail,
    /// Deposit items into the bank.
    BankDeposit,
    /// Withdraw items from the bank.
    BankWithdraw,
    /// Roll on a loot item (need/greed/pass).
    LootRoll,
    /// Automatically roll on loot based on settings.
    AutoLootRoll,
    /// Share a quest with party members.
    ShareQuest,
    /// Keep an in-progress fishing cast going: reel in a bite (skill-up) and
    /// recast. Running while a bobber is out, Failure when not fishing. Placed
    /// ahead of other idle behaviour so a fishing bot isn't yanked off mid-cast.
    ContinueFishing,
    /// Walk to the nearest known fishing spot and fish there. Random shoreline
    /// doesn't satisfy the fishing spell; the hand-placed `FISH_LOCATION` spots
    /// are real open water. Running while travelling/casting, Failure if the bot
    /// can't fish or no spot is in range.
    GoFishing,
    /// Play a random emote (non-RPG context — e.g. idle chatter).
    RandomEmote,
    /// Broadcast a random idle suggestion in the bot's General chat channel
    /// (`PlayerBots` `BroadcastHelper`). Gives the joined chat channels a voice.
    BroadcastChatter,
    /// Greet a nearby real (non-bot) player with a `/say` hello (`PlayerBots`
    /// `EnableGreet`). Failure when no ungreeted player is nearby.
    GreetNearbyPlayer,
    /// Announce a level-up ("Ding!") in `/say` the tick the bot gains a level
    /// through normal play. Reads the one-tick `just_leveled` snapshot flag;
    /// Failure on every other tick.
    AnnounceLevelUp,
    /// Use a hearthstone (teleport to the home inn). Used to get an orphaned
    /// masterless bot out of a dungeon/raid it has no business being in.
    UseHearthstone,
    /// Apply all missing world buffs from config (`AddAura` for each).
    ApplyWorldBuffs,
    /// Accept LFG proposal (`WotLK` only).
    LfgAccept,
    /// Accept a pending battleground invite.
    AcceptBgInvite,
    /// Capture a BG flag.
    CaptureFlag,

    // ── Battleground ─────────────────────────────────────────────────────
    /// True if the bot is in a battleground.
    InBattleground,
    /// In a node battleground (Arathi Basin / Alterac Valley), head to the node this bot's team+role
    /// should contest or defend (rather than the nearest one) — `Running` while travelling, `Failure`
    /// once in capture range (so `BgCaptureObjective` then assaults the banner) or in a non-node BG.
    /// upstream: `BGTactics::selectObjective` (AB/AV node-rotation).
    BgMoveToNode,
    /// In Alterac Valley, head to the bot's highest-priority endgame objective — rush the enemy
    /// general once its towers are down, rally on / attack the enemy captain (non-supporters), or
    /// contest a nearby Snowfall graveyard (supporters) — `Running` while closing, `Success` on
    /// station (combat then engages the boss/captain), `Failure` when there is no endgame objective
    /// (so the bot falls through to the node rotation) or outside AV. upstream:
    /// `BGTactics::SelectAvObjective{Alliance,Horde}`.
    BgMoveToAvObjective,
    /// In Warsong Gulch, escort our own flag carrier or hunt the enemy carrier (per the bot's role) —
    /// `Running` while closing, `Success` when on station, `Failure` when there's no carrier to
    /// escort/hunt (so the bot falls through to grabbing the flag) or outside WSG. upstream: the WSG
    /// supporter/non-supporter flag-carrier branches of `BGTactics::selectObjective`.
    BgEscortFlagCarrier,
    /// Capture a nearby BG objective (flag, base).
    BgCaptureObjective,
    /// Attack a nearby enemy player in BG.
    BgAttackEnemy,
    /// Carry a held Warsong Gulch enemy flag toward the position the `bot_wsg_carry_home` seam picks:
    /// the bot's own base flag stand to score, or — when our own flag is *also* taken (so a cap can't
    /// register) — a hide spot to hold it at until our flag returns. `Running` while moving, `Success`
    /// when parked (at the stand the `ActivateAreaTrigger` upkeep then fires the capture; at a hide
    /// spot it just waits), `Failure` when not carrying (so the rest of the BG tree runs). upstream:
    /// `FlagCarrierValue` + the carrier's run to `WS_FLAG_POS_*` / retreat to `WS_FLAG_HIDE_*`.
    CarryFlagToBase,

    // ── RPG ──────────────────────────────────────────────────────────────
    /// Wander to a random nearby point.
    RpgWander,
    /// Play a random emote.
    RpgEmote,
    /// Useful local town errands — walk to a nearby vendor/repairer/quest
    /// giver and do business (sell junk, repair, hand in finished quests),
    /// like a player passing through town. Returns Running while travelling,
    /// Success after an errand, Failure when there's nothing useful nearby.
    RpgErrands,
    /// Work a value-weighted town-errand loop: walk to the highest-value town
    /// node in reach — auctioneer (+ mail) first, then bank, then a profession
    /// trainer, then the inn — dwell there like a real player, then move on to a
    /// different node. This is the believable idle behaviour that replaces the
    /// aimless `RpgWander` hop for a bot standing around a town with nothing
    /// urgent to do. Returns Running while walking / dwelling, Success when a
    /// dwell completes, Failure when no town node is in reach (so the tree falls
    /// through to visit/wander). Commits the destination to the blackboard so the
    /// walk is one smooth leg, not a per-tick dither.
    RpgTownChore,
    /// Idle out-of-combat heal: a healer bot tops up its party with the
    /// mana-efficient class heal when a hurt friendly NPC is wandering nearby.
    /// upstream: `RpgHealTrigger` + `RpgHealAction` (casts `<heal> on party`).
    /// Returns Failure (transparent to a wrapping throttle) for non-healers or
    /// when nothing nearby triggers it.
    RpgHeal,

    // ── Gathering ────────────────────────────────────────────────────────
    /// True if the bot has a gathering profession.
    HasGatheringSkill,
    /// Find and gather a nearby node (herb, ore).
    GatherNode,
    /// Find and skin a nearby skinnable corpse (from the bot's own kills).
    SkinCorpse,

    // ── Noncombat ────────────────────────────────────────────────────────
    /// Eat/drink to recover HP/mana (returns Running while recovering).
    Consumables,
    /// Apply missing buffs to self/party from the given buff list.
    Buff(&'static [GroupBuff]),
    /// Combat bark — say a line for this trigger when its condition holds (the `say` strategy).
    /// Returns Failure when the trigger condition is inactive (so a wrapping `Throttle` doesn't arm).
    SayBark(crate::say::SayBark),
    /// Whisper the master `"Attacking <target>"` when the bot's current target changes (the
    /// `tell target` strategy). Failure when there's no master, no target, or no change.
    TellTarget,

    // ── Class preferences (data lives on BotSettings::class_prefs) ───────
    /// Rogue: apply the configured weapon poisons (main and off hand) if
    /// missing. Reads `ClassPrefs::Rogue`. No-op on non-rogues or when no
    /// rank of the configured poison is known.
    ApplyPoisons,
    /// Shaman: drop the configured totem set — one per school, only for
    /// slots the player has filled. Reads `ClassPrefs::Shaman`. No-op on
    /// non-shamans or when no rank of the configured totem is known.
    DropConfiguredTotems,
    /// Shaman: apply the configured weapon imbues (Rockbiter / Flametongue
    /// / Frostbrand / Windfury / Earthliving) to main- and off-hand.
    ApplyShamanImbues,
    /// Paladin: maintain the configured self-aura (Devotion / Retribution
    /// / Concentration / …). Re-cast whenever the current aura differs.
    MaintainPaladinAura,
    /// Paladin: cast the configured Blessing on any party member missing
    /// it. Prefers the Greater variant when the player opted in and the
    /// bot knows it.
    ApplyConfiguredBlessings,
    /// Hunter: maintain the configured Aspect (Hawk / Viper / …). Re-cast
    /// whenever the current Aspect differs from the configured one.
    MaintainHunterAspect,
    /// Warlock: keep the configured Curse on the current target.
    MaintainConfiguredCurse,
    /// Warrior: if `forced_stance` is set and not already active, swap
    /// into it. No-op when no stance is forced.
    EnforceWarriorStance,

    // ── Instance / sub-area gating ───────────────────────────────────────
    /// Succeeds iff the bot's current `area_id` (from `MockBot`)
    /// matches. Used by instance FSMs to scope zone-wide behaviors to a
    /// specific sub-area (e.g. BWL suppression corridor).
    InArea(u32),
    /// Succeeds iff the bot's current `area_id` is contained in the slice.
    /// Use for behaviors that span several adjacent sub-areas (e.g. the
    /// MC rune rooms before Majordomo).
    InAnyArea(&'static [u32]),

    // ── Generic escape hatch ─────────────────────────────────────────────
    /// Invokes a [`BehaviorLeaf`] as a BT leaf. This is the plugin point
    /// that lets instance-specific gameplay logic (BWL suppression
    /// disarm, MC rune dousing, Karazhan Chess moves, …) live inside
    /// its own instance module without adding a new `Bt` variant for
    /// every case. `BehaviorLeaf` is `Copy`, so this variant preserves
    /// the enum's derives.
    Custom(BehaviorLeaf<W>),
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod stay_with_group_tests;

#[cfg(test)]
mod tests;
