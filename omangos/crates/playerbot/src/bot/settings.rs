/// Per-bot runtime settings — modified by chat commands, read by the BT.
///
/// Stored on `BotState`, passed into `TickContext` as `&BotSettings`.
/// Commands mutate settings between ticks (never during BT execution).
use std::collections::{HashMap, HashSet};

use crate::bot::class_prefs::ClassPrefs;
use crate::bot::encounter_prefs::EncounterPrefs;
use playerbot_world::{ItemId, SpellId, UnitHandle};

/// What the bot does when not given a specific order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BehaviorMode {
    /// Follow the master, assist in combat.
    #[default]
    Follow,
    /// Stay at current position, fight if attacked.
    Stay,
    /// Kill nearby mobs autonomously.
    Grind,
    /// Work on active quests.
    Quest,
    /// Do nothing unless directly commanded.
    Passive,
    /// Stay near a position, fight hostiles in range.
    Guard,
    /// Wander town, interact with NPCs.
    Rpg,
    /// Battleground autonomous behavior.
    Bg,
}

/// `PlayerBots` has four independent strategy engines per bot, one per `BotState`.
/// Each engine owns its own strategy list, toggled by a separate chat
/// command: `co` → combat, `nc` → non-combat, `react` → reaction, `de` →
/// dead. The `StrategyChatFilter` and every `HasStrategy(name, state)`
/// call key on this enum.
///
/// Reference: `PlayerBots` `PlayerbotAI.h` `BotState` enum and
/// `PlayerbotAI::HasStrategy(const string&, BotState)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotStateKind {
    /// Strategies that run while the bot is fighting. Addon command: `co`.
    Combat = 0,
    /// Strategies that run while the bot is out of combat. Addon command: `nc`.
    NonCombat = 1,
    /// Reactive / always-on strategies layered over the active state engine.
    /// Addon command: `react` (when used with signed `+/-` args).
    Reaction = 2,
    /// Strategies that run while the bot is dead. Addon command: `de`.
    Dead = 3,
}

impl BotStateKind {
    /// The four slots in canonical order, used for per-state iteration.
    pub const ALL: [Self; 4] = [Self::Combat, Self::NonCombat, Self::Reaction, Self::Dead];

    /// Short name used in the addon command vocabulary.
    #[must_use]
    pub fn addon_command(self) -> &'static str {
        match self {
            Self::Combat => "co",
            Self::NonCombat => "nc",
            Self::Reaction => "react",
            Self::Dead => "de",
        }
    }

    /// Human label used in reply strings. Mangosbot's `OnWhisper` parser
    /// keys on these exact prefixes (`Mangosbot.lua:3358, 3362, 3366` …).
    #[must_use]
    pub fn reply_prefix(self) -> &'static str {
        match self {
            Self::Combat => "Combat Strategies",
            Self::NonCombat => "Non Combat Strategies",
            Self::Reaction => "Reaction Strategies",
            Self::Dead => "Dead Strategies",
        }
    }
}

/// Named strategies the bot can toggle at runtime via `nc +x,-y` commands.
///
/// Mirrors the C++ "strategies" vocabulary the `RaidControl` addon sends.
/// Each flag gates one optional subtree in the root BT. Core behavior
/// (combat rotations, reactive layer, mode dispatch) is NOT a strategy —
/// strategies are the knobs a raid leader turns during a pull.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StrategyFlags(pub u128, pub u128);

impl StrategyFlags {
    /// Helper: build a single-bit flag at position `n` (0..127) in the
    /// first u128 word.
    const fn bit(n: u32) -> Self {
        Self(1u128 << n, 0)
    }

    /// Helper: build a single-bit flag at position `n` (0..127) in the
    /// second u128 word (for bits 128+).
    const fn bit2(n: u32) -> Self {
        Self(0, 1u128 << n)
    }

    pub const NONE: Self = Self(0, 0);

    // ── Bits 0–15: original RPG / RTSC / Grind / Flee / CC set.
    pub const RPG: Self = Self::bit(0);
    pub const RPG_BG: Self = Self::bit(1);
    pub const RPG_EXPLORE: Self = Self::bit(2);
    pub const RPG_GUILD: Self = Self::bit(3);
    pub const RPG_MAINTENANCE: Self = Self::bit(4);
    pub const RPG_PLAYER: Self = Self::bit(5);
    pub const RPG_QUEST: Self = Self::bit(6);
    pub const RPG_VENDOR: Self = Self::bit(7);
    pub const RTSC: Self = Self::bit(8);
    pub const WBUFF: Self = Self::bit(9);
    pub const GRIND: Self = Self::bit(10);
    pub const FLEE: Self = Self::bit(11);
    pub const EMOTE: Self = Self::bit(12);
    pub const CC: Self = Self::bit(13);
    /// `PlayerBots` `ReturnStrategy` — when the bot drifts away from its marked
    /// "return position" (set by `stay` / `guard` or encounter scripts),
    /// walk back. One of `PlayerBots`' two non-combat defaults from
    /// `PlayerbotAIConfig.cpp` (`nonCombatStrategies = "+return,+delayed roll"`).
    /// The BT leaves that consume this flag land later —
    /// for now the flag parses/describes so chat filters and `nc ?`
    /// reports are byte-correct.
    pub const RETURN: Self = Self::bit(14);
    /// `PlayerBots` `DelayedRollStrategy` — hold Need/Greed/Pass roll decisions
    /// for a short window so master/party policy can override. The
    /// second `PlayerBots` non-combat default. Consumer lands later
    /// alongside the loot FSM; the flag is present now so `@nc=delayed roll`
    /// filters and `nc ?` queries match `PlayerBots`.
    pub const DELAYED_ROLL: Self = Self::bit(15);

    // ── Bits 16–30: PlayerBots all-bot / generic combat base (§3.1 & §3.3).
    //
    // These are the single source of truth: `co` commands read/write the
    // Combat strategy slot directly, and BT nodes gate on `StrategyEnabled`.
    // The old `CombatOrder` bitfield has been removed.
    pub const MOUNT: Self = Self::bit(16);
    pub const AVOID_MOBS: Self = Self::bit(17);
    pub const RACIALS: Self = Self::bit(18);
    pub const DEFAULT: Self = Self::bit(19);
    pub const DUEL: Self = Self::bit(20);
    pub const PVP: Self = Self::bit(21);
    pub const AI_CHAT: Self = Self::bit(22);
    pub const TANK_ASSIST: Self = Self::bit(23);
    pub const DPS_ASSIST: Self = Self::bit(24);
    pub const PULL: Self = Self::bit(25);
    pub const PULL_BACK: Self = Self::bit(26);
    pub const CLOSE: Self = Self::bit(27);
    pub const AOE: Self = Self::bit(28);
    pub const RANGED: Self = Self::bit(29);
    pub const BEHIND: Self = Self::bit(30);
    pub const BUFF: Self = Self::bit(31);
    pub const CURE: Self = Self::bit(32);
    pub const BOOST: Self = Self::bit(33);

    // ── Bits 34–45: class-feature strategies (§3.3 class-feature rows).
    pub const OFFHEAL: Self = Self::bit(34);
    pub const OFFDPS: Self = Self::bit(35);
    pub const POISONS: Self = Self::bit(36);
    pub const STEALTH: Self = Self::bit(37);
    pub const TOTEMS: Self = Self::bit(38);
    pub const AURA: Self = Self::bit(39);
    pub const BLESSING: Self = Self::bit(40);
    pub const ASPECT: Self = Self::bit(41);
    pub const STING: Self = Self::bit(42);
    pub const PET: Self = Self::bit(43);
    pub const CURSE: Self = Self::bit(44);
    pub const DKSQUEST: Self = Self::bit(45);

    // ── Bits 46–47: druid feral hints.
    pub const TANK_FERAL: Self = Self::bit(46);
    pub const DPS_FERAL: Self = Self::bit(47);

    // ── Bits 48–75: spec-name strategies (§3.2). Names are shared across
    // classes where PlayerBots reuses the string ("holy" = priest Holy AND
    // paladin Holy; "protection" = warrior AND paladin; "restoration" =
    // druid AND shaman; "frost" = mage AND DK). The consumer (rotation
    // or chat filter) dispatches on the bot's class to interpret the
    // flag — we do NOT duplicate the bit per class.
    pub const ARMS: Self = Self::bit(48);
    pub const FURY: Self = Self::bit(49);
    pub const PROTECTION: Self = Self::bit(50);
    pub const DISCIPLINE: Self = Self::bit(51);
    pub const HOLY: Self = Self::bit(52);
    pub const SHADOW: Self = Self::bit(53);
    pub const ARCANE: Self = Self::bit(54);
    pub const FIRE: Self = Self::bit(55);
    pub const FROST: Self = Self::bit(56);
    pub const AFFLICTION: Self = Self::bit(57);
    pub const DEMONOLOGY: Self = Self::bit(58);
    pub const DESTRUCTION: Self = Self::bit(59);
    pub const RETRIBUTION: Self = Self::bit(60);
    pub const ELEMENTAL: Self = Self::bit(61);
    pub const ENHANCEMENT: Self = Self::bit(62);
    pub const RESTORATION: Self = Self::bit(63);
    pub const BALANCE: Self = Self::bit(64);
    pub const BEAST_MASTERY: Self = Self::bit(65);
    pub const MARKSMANSHIP: Self = Self::bit(66);
    pub const SURVIVAL: Self = Self::bit(67);
    pub const ASSASSINATION: Self = Self::bit(68);
    /// Rogue "combat" spec. Named `ROGUE_COMBAT` in Rust to avoid
    /// collision with the module-level `Combat` `BotStateKind` variant.
    /// The addon name is still `"combat"`; only the Rust identifier
    /// differs.
    pub const ROGUE_COMBAT: Self = Self::bit(69);
    pub const SUBTLETY: Self = Self::bit(70);
    pub const BLOOD: Self = Self::bit(71);
    pub const UNHOLY: Self = Self::bit(72);
    pub const FROST_AOE: Self = Self::bit(73);
    pub const UNHOLY_AOE: Self = Self::bit(74);

    /// `PlayerBots` `rtsc jump` sub-strategy — set by the `rtsc jump` command
    /// and stripped by `rtsc jump reset` / auto-cancel on stale state.
    /// Referenced by `PlayerBots` `RtscAction.cpp:329` and `:349`. The BT
    /// consumer that actually fires the two-stage jump rotation lands
    /// with the RTSC module; this bit exists so `@nc=rtsc jump`
    /// filters and `nc ?` queries reflect the current state byte-
    /// accurately.
    pub const RTSC_JUMP: Self = Self::bit(75);

    /// `PlayerBots` `TravelStrategy` — non-combat destination selection and
    /// navigation (quest, vendor, repair, grind, explore). Gated by
    /// `nc +travel` / `nc -travel`. Consumer: the `travel` behaviour (`behaviours/free_time/travel.rs`).
    pub const TRAVEL: Self = Self::bit(76);

    // ── Bits 77–127: additional PlayerBots generic strategies.
    pub const LOOT: Self = Self::bit(77);
    pub const GATHER: Self = Self::bit(78);
    pub const ROLL: Self = Self::bit(79);
    pub const PASSIVE: Self = Self::bit(80);
    pub const CONSERVE_MANA: Self = Self::bit(81);
    pub const FOOD: Self = Self::bit(82);
    pub const CONSUMABLES: Self = Self::bit(83);
    pub const READY_CHECK: Self = Self::bit(84);
    pub const DEAD: Self = Self::bit(85);
    pub const POTIONS: Self = Self::bit(86);
    pub const CAST_TIME: Self = Self::bit(87);
    pub const THREAT: Self = Self::bit(88);
    pub const TELL_TARGET: Self = Self::bit(89);
    pub const LFG: Self = Self::bit(90);
    pub const CUSTOM: Self = Self::bit(91);
    pub const REVEAL: Self = Self::bit(92);
    pub const COLLISION: Self = Self::bit(93);
    pub const MARK_RTI: Self = Self::bit(94);
    pub const ADS: Self = Self::bit(95);
    pub const ATTACK_TAGGED: Self = Self::bit(96);
    pub const DEBUG: Self = Self::bit(97);
    pub const BG: Self = Self::bit(98);
    pub const BATTLEGROUND: Self = Self::bit(99);
    pub const WARSONG: Self = Self::bit(100);
    pub const ALTERAC: Self = Self::bit(101);
    pub const ARATHI: Self = Self::bit(102);
    pub const EYE: Self = Self::bit(103);
    pub const ISLE: Self = Self::bit(104);
    pub const ARENA: Self = Self::bit(105);
    pub const MAINTENANCE: Self = Self::bit(106);
    pub const GROUP: Self = Self::bit(107);
    pub const SIT: Self = Self::bit(109);
    pub const WBUFF_TRAVEL: Self = Self::bit(110);
    pub const SILENT: Self = Self::bit(111);
    pub const NOWAR: Self = Self::bit(112);
    pub const GLYPH: Self = Self::bit(113);
    pub const EXPLORE: Self = Self::bit(114);
    pub const TRAVEL_ONCE: Self = Self::bit(115);
    pub const MAP: Self = Self::bit(116);
    pub const MAP_FULL: Self = Self::bit(117);
    pub const KITE: Self = Self::bit(118);
    pub const START_DUEL: Self = Self::bit(119);
    pub const FOCUS_HEAL_TARGETS: Self = Self::bit(120);
    pub const FOCUS_RTI_TARGETS: Self = Self::bit(121);
    pub const HEAL_INTERRUPT: Self = Self::bit(122);
    pub const PREHEAL: Self = Self::bit(123);
    pub const FLEE_FROM_ADDS: Self = Self::bit(124);
    pub const FOLLOW_JUMP: Self = Self::bit(125);
    pub const CHASE_JUMP: Self = Self::bit(126);
    pub const DPS_AOE: Self = Self::bit(127);

    // ── Movement strategies (registered in PlayerBots MovementStrategyContext)
    pub const STAY: Self = Self::bit2(0);
    pub const RUNAWAY: Self = Self::bit2(1);
    pub const GUARD: Self = Self::bit2(2);
    pub const WANDER: Self = Self::bit2(3);
    pub const FOLLOW: Self = Self::bit2(4);
    pub const FREE: Self = Self::bit2(5);

    // ── Quest / fish strategies
    pub const QUEST: Self = Self::bit2(6);
    pub const ACCEPT_ALL_QUESTS: Self = Self::bit2(7);
    pub const FISH: Self = Self::bit2(8);

    // ── Misc PlayerBots strategies
    pub const AVOID_AOE: Self = Self::bit2(9);
    pub const WAIT_FOR_ATTACK: Self = Self::bit2(10);
    pub const POWERSHIFT: Self = Self::bit2(11);
    pub const STEALTHED: Self = Self::bit2(12);

    // ── Class alias strategies (PlayerBots registers "tank", "heal", "dps" etc.)
    pub const TANK: Self = Self::bit2(13);
    pub const HEAL: Self = Self::bit2(14);
    pub const DPS: Self = Self::bit2(15);
    pub const BEAR: Self = Self::bit2(16);
    pub const CAT: Self = Self::bit2(17);

    // ── Combat-order targeting flags (formerly on `CombatOrder`, now
    // unified into the Combat strategy slot so `co` commands, BT gates,
    // and addon queries all read the same bitfield).
    pub const ASSIST: Self = Self::bit2(18);
    pub const PROTECT: Self = Self::bit2(19);
    pub const FERAL: Self = Self::bit2(20);

    /// `PlayerBots` `SayStrategy` (`"say"`) — combat barks on health/mana/aoe triggers. Off by default
    /// (random bots seed `+custom::say`, not `+say`). Consumer: the `say_bark` behaviour (`behaviours/combat_reactions/say_bark.rs`).
    pub const SAY: Self = Self::bit2(22);
    /// `PlayerBots` `AvoidSpecificCreaturesStrategy` (`"avoid specific creatures"`) — step away from
    /// any creature on the bot's `avoid creature` list that comes within 8 yards. Consumer: the
    /// `avoid_specific_creatures` behaviour.
    pub const AVOID_SPECIFIC_CREATURES: Self = Self::bit2(23);
    /// `PlayerBots` fetch (`"fetch"`) — walk to the object a `get <link>` named, loot it and come
    /// back. Turned on by `get`, off again when the fetch ends. Consumer: the `fetch` behaviour.
    pub const FETCH: Self = Self::bit2(21);
    /// `PlayerBots` `RpgJumpStrategy` (`"rpg jump"`) — a moving bot hops now and then while a real
    /// player is near. Consumer: the `rpg_jump` behaviour.
    pub const RPG_JUMP: Self = Self::bit2(24);
    /// `PlayerBots` `RpgBankStrategy` (`"rpg bank"`) — a free bot keeps items for its near future in
    /// the bank (item usage `Bank`) and moves them in and out at a banker. Consumer: the `rpg_bank`
    /// behaviour and the BANK arm of item usage.
    pub const RPG_BANK: Self = Self::bit2(25);

    /// Mutually-exclusive targeting flags. Bare `co <mode>` clears these
    /// before inserting the new one, preserving all other Combat slot flags.
    pub const TARGETING_EXCLUSIVE: Self = Self(
        Self::ASSIST.0 | Self::PROTECT.0 | Self::TANK.0,
        Self::ASSIST.1 | Self::PROTECT.1 | Self::TANK.1,
    );

    /// All spec-name flags OR'd together. Used by `spec_exclusive_group`
    /// to detect when a spec flag is being added.
    pub const ALL_SPEC_FLAGS: Self = Self(
        Self::ARMS.0
            | Self::FURY.0
            | Self::PROTECTION.0
            | Self::DISCIPLINE.0
            | Self::HOLY.0
            | Self::SHADOW.0
            | Self::ARCANE.0
            | Self::FIRE.0
            | Self::FROST.0
            | Self::AFFLICTION.0
            | Self::DEMONOLOGY.0
            | Self::DESTRUCTION.0
            | Self::RETRIBUTION.0
            | Self::ELEMENTAL.0
            | Self::ENHANCEMENT.0
            | Self::RESTORATION.0
            | Self::BALANCE.0
            | Self::BEAST_MASTERY.0
            | Self::MARKSMANSHIP.0
            | Self::SURVIVAL.0
            | Self::ASSASSINATION.0
            | Self::ROGUE_COMBAT.0
            | Self::SUBTLETY.0
            | Self::BLOOD.0
            | Self::UNHOLY.0
            | Self::TANK_FERAL.0
            | Self::DPS_FERAL.0,
        Self::ARMS.1
            | Self::FURY.1
            | Self::PROTECTION.1
            | Self::DISCIPLINE.1
            | Self::HOLY.1
            | Self::SHADOW.1
            | Self::ARCANE.1
            | Self::FIRE.1
            | Self::FROST.1
            | Self::AFFLICTION.1
            | Self::DEMONOLOGY.1
            | Self::DESTRUCTION.1
            | Self::RETRIBUTION.1
            | Self::ELEMENTAL.1
            | Self::ENHANCEMENT.1
            | Self::RESTORATION.1
            | Self::BALANCE.1
            | Self::BEAST_MASTERY.1
            | Self::MARKSMANSHIP.1
            | Self::SURVIVAL.1
            | Self::ASSASSINATION.1
            | Self::ROGUE_COMBAT.1
            | Self::SUBTLETY.1
            | Self::BLOOD.1
            | Self::UNHOLY.1
            | Self::TANK_FERAL.1
            | Self::DPS_FERAL.1,
    );

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0 && (self.1 & other.1) == other.1
    }
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
        self.1 |= other.1;
    }
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
        self.1 &= !other.1;
    }

    /// Canonical flag → addon-name table. Single source of truth used by
    /// both `parse_name` (reverse-lookup) and `describe` (forward-lookup)
    /// so the two can never drift out of sync when a new flag is added.
    /// Order here is the order `describe()` emits; match `PlayerBots`'
    /// `AiFactory`/`aiplayerbot.conf.dist.in` presentation where possible.
    const NAME_TABLE: &'static [(Self, &'static str)] = &[
        // RPG / RTSC / grind family.
        (Self::RPG, "rpg"),
        (Self::RPG_BG, "rpg bg"),
        (Self::RPG_EXPLORE, "rpg explore"),
        (Self::RPG_GUILD, "rpg guild"),
        (Self::RPG_MAINTENANCE, "rpg maintenance"),
        (Self::RPG_PLAYER, "rpg player"),
        (Self::RPG_QUEST, "rpg quest"),
        (Self::RPG_VENDOR, "rpg vendor"),
        (Self::RTSC, "rtsc"),
        (Self::RTSC_JUMP, "rtsc jump"),
        (Self::WBUFF, "wbuff"),
        (Self::GRIND, "grind"),
        (Self::FLEE, "flee"),
        (Self::EMOTE, "emote"),
        (Self::CC, "cc"),
        (Self::RETURN, "return"),
        (Self::DELAYED_ROLL, "delayed roll"),
        // All-bot base.
        (Self::MOUNT, "mount"),
        (Self::AVOID_MOBS, "avoid mobs"),
        (Self::RACIALS, "racials"),
        (Self::DEFAULT, "default"),
        (Self::DUEL, "duel"),
        (Self::PVP, "pvp"),
        (Self::AI_CHAT, "ai chat"),
        // Combat-role hints.
        (Self::TANK_ASSIST, "tank assist"),
        (Self::DPS_ASSIST, "dps assist"),
        (Self::PULL, "pull"),
        (Self::PULL_BACK, "pull back"),
        (Self::CLOSE, "close"),
        (Self::AOE, "aoe"),
        (Self::RANGED, "ranged"),
        (Self::BEHIND, "behind"),
        (Self::BUFF, "buff"),
        (Self::CURE, "cure"),
        (Self::BOOST, "boost"),
        // Class-feature strategies.
        (Self::OFFHEAL, "offheal"),
        (Self::OFFDPS, "offdps"),
        (Self::POISONS, "poisons"),
        (Self::STEALTH, "stealth"),
        (Self::TOTEMS, "totems"),
        (Self::AURA, "aura"),
        (Self::BLESSING, "blessing"),
        (Self::ASPECT, "aspect"),
        (Self::STING, "sting"),
        (Self::PET, "pet"),
        (Self::CURSE, "curse"),
        (Self::DKSQUEST, "dksquest"),
        // Druid feral hints.
        (Self::TANK_FERAL, "tank feral"),
        (Self::DPS_FERAL, "dps feral"),
        // Spec-name strategies.
        (Self::ARMS, "arms"),
        (Self::FURY, "fury"),
        (Self::PROTECTION, "protection"),
        (Self::DISCIPLINE, "discipline"),
        (Self::HOLY, "holy"),
        (Self::SHADOW, "shadow"),
        (Self::ARCANE, "arcane"),
        (Self::FIRE, "fire"),
        (Self::FROST, "frost"),
        (Self::AFFLICTION, "affliction"),
        (Self::DEMONOLOGY, "demonology"),
        (Self::DESTRUCTION, "destruction"),
        (Self::RETRIBUTION, "retribution"),
        (Self::ELEMENTAL, "elemental"),
        (Self::ENHANCEMENT, "enhancement"),
        (Self::RESTORATION, "restoration"),
        (Self::BALANCE, "balance"),
        (Self::BEAST_MASTERY, "beast mastery"),
        (Self::MARKSMANSHIP, "marksmanship"),
        (Self::SURVIVAL, "survival"),
        (Self::ASSASSINATION, "assassination"),
        (Self::ROGUE_COMBAT, "combat"),
        (Self::SUBTLETY, "subtlety"),
        (Self::BLOOD, "blood"),
        (Self::UNHOLY, "unholy"),
        (Self::FROST_AOE, "frost aoe"),
        (Self::UNHOLY_AOE, "unholy aoe"),
        // Travel strategy.
        (Self::TRAVEL, "travel"),
        // Additional PlayerBots generic strategies.
        (Self::LOOT, "loot"),
        (Self::GATHER, "gather"),
        (Self::ROLL, "roll"),
        (Self::PASSIVE, "passive"),
        (Self::CONSERVE_MANA, "conserve mana"),
        (Self::FOOD, "food"),
        (Self::CONSUMABLES, "consumables"),
        (Self::READY_CHECK, "ready check"),
        (Self::DEAD, "dead"),
        (Self::POTIONS, "potions"),
        (Self::CAST_TIME, "cast time"),
        (Self::THREAT, "threat"),
        (Self::TELL_TARGET, "tell target"),
        (Self::LFG, "lfg"),
        (Self::CUSTOM, "custom"),
        (Self::REVEAL, "reveal"),
        (Self::COLLISION, "collision"),
        (Self::MARK_RTI, "mark rti"),
        (Self::ADS, "ads"),
        (Self::ATTACK_TAGGED, "attack tagged"),
        (Self::DEBUG, "debug"),
        (Self::BG, "bg"),
        (Self::BATTLEGROUND, "battleground"),
        (Self::WARSONG, "warsong"),
        (Self::ALTERAC, "alterac"),
        (Self::ARATHI, "arathi"),
        (Self::EYE, "eye"),
        (Self::ISLE, "isle"),
        (Self::ARENA, "arena"),
        (Self::MAINTENANCE, "maintenance"),
        (Self::GROUP, "group"),
        (Self::SIT, "sit"),
        (Self::WBUFF_TRAVEL, "wbuff travel"),
        (Self::SILENT, "silent"),
        (Self::NOWAR, "nowar"),
        (Self::GLYPH, "glyph"),
        (Self::EXPLORE, "explore"),
        (Self::TRAVEL_ONCE, "travel once"),
        (Self::MAP, "map"),
        (Self::MAP_FULL, "map full"),
        (Self::KITE, "kite"),
        (Self::START_DUEL, "start duel"),
        (Self::FOCUS_HEAL_TARGETS, "focus heal targets"),
        (Self::FOCUS_RTI_TARGETS, "focus rti targets"),
        (Self::HEAL_INTERRUPT, "heal interrupt"),
        (Self::PREHEAL, "preheal"),
        (Self::FLEE_FROM_ADDS, "flee from adds"),
        (Self::FOLLOW_JUMP, "follow jump"),
        (Self::CHASE_JUMP, "chase jump"),
        (Self::DPS_AOE, "dps aoe"),
        // Movement strategies.
        (Self::STAY, "stay"),
        (Self::RUNAWAY, "runaway"),
        (Self::GUARD, "guard"),
        (Self::WANDER, "wander"),
        (Self::FOLLOW, "follow"),
        (Self::FREE, "free"),
        // Quest / fish.
        (Self::QUEST, "quest"),
        (Self::ACCEPT_ALL_QUESTS, "accept all quests"),
        (Self::FISH, "fish"),
        // Misc.
        (Self::AVOID_AOE, "avoid aoe"),
        (Self::WAIT_FOR_ATTACK, "wait for attack"),
        (Self::POWERSHIFT, "powershift"),
        (Self::STEALTHED, "stealthed"),
        // Class aliases.
        (Self::TANK, "tank"),
        (Self::HEAL, "heal"),
        (Self::DPS, "dps"),
        (Self::BEAR, "bear"),
        (Self::CAT, "cat"),
        // Combat-order targeting flags.
        (Self::ASSIST, "assist"),
        (Self::PROTECT, "protect"),
        (Self::FERAL, "feral"),
        (Self::SAY, "say"),
        (Self::AVOID_SPECIFIC_CREATURES, "avoid specific creatures"),
        (Self::FETCH, "fetch"),
        (Self::RPG_JUMP, "rpg jump"),
        (Self::RPG_BANK, "rpg bank"),
    ];

    /// Look up a flag by the name the addon sends. Multi-word names are
    /// joined with a space ("rpg bg", "rpg maintenance", "tank assist").
    ///
    /// First tries an exact match in `NAME_TABLE`. If that fails, tries to
    /// decompose compound `PlayerBots` strategy names (e.g. `aoe frost pvp` →
    /// `AOE | FROST | PVP`, `totem earth strength` → `TOTEMS`) by matching
    /// each word individually. This mirrors `PlayerBots`' `AiObjectContext` where
    /// compound strategies combine a tactic + spec + situation.
    #[must_use]
    pub fn parse_name(name: &str) -> Option<Self> {
        let trimmed = name.trim();

        // 1. Exact match — handles all single-word and known multi-word names.
        if let Some((f, _)) = Self::NAME_TABLE.iter().find(|(_, n)| *n == trimmed) {
            return Some(*f);
        }
        // 1b. Aliases not in NAME_TABLE (kept out of describe() output).
        match trimmed {
            "i" => return Some(Self::BOOST),        // Mangosbot keybind alias
            "threath" => return Some(Self::THREAT), // RaidControl typo
            "range" => return Some(Self::RANGED),   // short form
            "resto" => return Some(Self::RESTORATION),
            "healer" => return Some(Self::HEAL),
            _ => {}
        }

        // 2. Compound decomposition — split into words and combine flags.
        //    PlayerBots situations ("pve", "pvp", "raid") are context modifiers that
        //    PlayerBots uses to select different trigger/action sets. The Rust BT
        //    doesn't branch on situation, so we accept them without a flag.
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() < 2 {
            return None;
        }

        let mut combined = Self::NONE;
        let mut matched_any = false;
        for word in &words {
            // Try known situation modifiers (no flag needed, just accept).
            if matches!(*word, "pve" | "pvp" | "raid") {
                matched_any = true;
                continue;
            }
            // Try single-word exact match in NAME_TABLE.
            if let Some((f, _)) = Self::NAME_TABLE.iter().find(|(_, n)| *n == *word) {
                combined.insert(*f);
                matched_any = true;
            }
            // Also try two-word combos for entries like "tank feral", "beast mastery", etc.
            // (handled by the initial exact match above for the full string)
        }

        // Also try known two-word sub-phrases within the compound name.
        // E.g. "aoe beast mastery pvp" should match "beast mastery" as a unit.
        let joined = words.join(" ");
        for (f, n) in Self::NAME_TABLE {
            if n.contains(' ') && joined.contains(n) {
                combined.insert(*f);
                matched_any = true;
            }
        }

        if matched_any { Some(combined) } else { None }
    }

    /// Render as a comma-separated string for query responses.
    #[must_use]
    pub fn describe(self) -> String {
        if self.0 == 0 && self.1 == 0 {
            return "none".to_string();
        }
        let mut parts: Vec<&str> = Vec::new();
        for (flag, name) in Self::NAME_TABLE {
            if self.contains(*flag) {
                parts.push(name);
            }
        }
        parts.join(", ")
    }
}

/// Four independent `StrategyFlags` slots — one per `PlayerBots` `BotState`.
///
/// Each slot is toggled by its own chat command (`co`/`nc`/`react`/`de`)
/// and queried independently. The `StrategyChatFilter` at `PlayerBots`
/// `ChatFilter.cpp:22–148` resolves `@nc=<name>`, `@co=<name>`,
/// `@react=<name>`, `@dead=<name>` (plus negated `@noco=` etc.) against
/// whichever slot the filter names. See
/// `PlayerbotAI::HasStrategy(name, BotState)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StrategySet {
    slots: [StrategyFlags; 4],
}

impl StrategySet {
    /// Per-state defaults matching `PlayerBots` `PlayerbotAIConfig.cpp` exactly
    /// (the global baseline before `AiFactory::kit` layers per-class
    /// strategies on top):
    ///
    /// - `combatStrategies       = ""`                        → empty
    /// - `nonCombatStrategies    = "+return,+delayed roll"`  → RETURN | `DELAYED_ROLL`
    /// - `reactStrategies        = ""`                        → empty
    /// - `deadStrategies         = ""`                        → empty
    ///
    /// Per-class layering (warrior+`mount avoid mobs racials default
    /// duel`, priest+`discipline dps assist flee …`, etc., all documented
    /// in `PARITY_PLAN` §3.2) happens at `AiFactory::kit` time and is NOT
    /// in this baseline. This matches `PlayerBots`' two-layer composition where
    /// `AiFactory::AddDefaultCombatStrategies` runs after the config
    /// string is parsed.
    ///
    /// Random-bot overrides (`randomBotCombatStrategies = "-threat,+custom::say"`,
    /// `randomBotNonCombatStrategies = "+custom::say"`) are a separate
    /// code path — not applied here because the Rust port doesn't yet
    /// model `RandomPlayerbotMgr`. They will land alongside the random-bot
    /// population module.
    #[must_use]
    pub fn playerbots_defaults() -> Self {
        let mut s = Self::default();
        // TRAVEL is on by default so a masterless bot will walk to a purpose —
        // quest givers / objectives / turn-ins (and repair/vendor/grind spots) —
        // via the travel planner, instead of only acting on whatever happens to
        // be within 15-60y. This is what lets idle bots actually quest and level.
        if let Some(slot) = s.slots.get_mut(BotStateKind::NonCombat as usize) {
            *slot = StrategyFlags(StrategyFlags::RETURN.0 | StrategyFlags::DELAYED_ROLL.0, 0)
                | StrategyFlags::TRAVEL;
        }
        s
    }

    #[must_use]
    pub fn get(&self, kind: BotStateKind) -> StrategyFlags {
        self.slots.get(kind as usize).copied().unwrap_or_default()
    }

    /// Mutable access to the strategy slot for `kind`.
    ///
    /// # Panics
    /// Never panics for a valid `BotStateKind`: the slot array is sized to the
    /// full enum, so every discriminant is in range.
    pub fn get_mut(&mut self, kind: BotStateKind) -> &mut StrategyFlags {
        self.slots
            .get_mut(kind as usize)
            .expect("BotStateKind discriminant < slot count")
    }

    pub fn set(&mut self, kind: BotStateKind, flags: StrategyFlags) {
        if let Some(slot) = self.slots.get_mut(kind as usize) {
            *slot = flags;
        }
    }

    /// `HasStrategy(name, state)` equivalent — does the named state's
    /// engine have this flag set?
    #[must_use]
    pub fn has(&self, kind: BotStateKind, flag: StrategyFlags) -> bool {
        self.slots
            .get(kind as usize)
            .is_some_and(|s| s.contains(flag))
    }

    /// True if any state slot has `flag` set. Used when the caller does
    /// not care which engine owns the flag (cross-state UI queries,
    /// blanket runtime gates).
    #[must_use]
    pub fn has_any(&self, flag: StrategyFlags) -> bool {
        self.slots.iter().any(|s| s.contains(flag))
    }

    /// Reset every slot to `PlayerBots` defaults (`reset ai` / `reset strats`).
    pub fn reset_to_defaults(&mut self, init: &StrategySet) {
        *self = *init;
    }

    /// Reset a single slot back to its `PlayerBots` default.
    pub fn reset_slot(&mut self, kind: BotStateKind, init: &StrategySet) {
        if let Some(slot) = self.slots.get_mut(kind as usize) {
            *slot = init.slots.get(kind as usize).copied().unwrap_or_default();
        }
    }
}

/// Loot-policy bitfield driven by the Mangosbot `ll` command. Each flag is
/// a class of items the bot is allowed to auto-loot; the autoloot module
/// consults the active set on kills and on inventory sorting.
///
/// Addon vocabulary: `ll +equip`, `ll -equip`, `ll ~equip` (toggle),
/// `ll ?` (query).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LootPolicy(pub u32);

impl LootPolicy {
    pub const NONE: Self = Self(0);
    /// Items the bot can equip (armor/weapon upgrades).
    pub const EQUIP: Self = Self(1 << 0);
    /// Quest items and objective drops.
    pub const QUEST: Self = Self(1 << 1);
    /// Tradeskill materials the bot's professions can use.
    pub const SKILL: Self = Self(1 << 2);
    /// Items worth disenchanting (for enchanters).
    pub const DISENCHANT: Self = Self(1 << 3);
    /// Consumable / useful items (potions, scrolls, reagents).
    pub const USE: Self = Self(1 << 4);
    /// Grey / junk items worth selling to vendor.
    pub const VENDOR: Self = Self(1 << 5);
    /// Anything else — trash. Bots typically keep this off.
    pub const TRASH: Self = Self(1 << 6);

    /// Default loot policy: the "useful" categories enabled.
    #[must_use]
    pub const fn defaults() -> Self {
        Self(Self::EQUIP.0 | Self::QUEST.0 | Self::SKILL.0 | Self::USE.0 | Self::VENDOR.0)
    }

    /// All known loot categories (the set of every bit above).
    #[must_use]
    pub const fn all_categories() -> Self {
        Self(
            Self::EQUIP.0
                | Self::QUEST.0
                | Self::SKILL.0
                | Self::DISENCHANT.0
                | Self::USE.0
                | Self::VENDOR.0
                | Self::TRASH.0,
        )
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
    pub fn toggle(&mut self, other: Self) {
        self.0 ^= other.0;
    }
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub fn parse_name(name: &str) -> Option<Self> {
        Some(match name.trim() {
            "equip" => Self::EQUIP,
            "quest" => Self::QUEST,
            "skill" => Self::SKILL,
            "disenchant" | "de" => Self::DISENCHANT,
            "use" => Self::USE,
            "vendor" => Self::VENDOR,
            "trash" => Self::TRASH,
            _ => return None,
        })
    }

    #[must_use]
    pub fn describe(self) -> String {
        if self.is_empty() {
            return "none".to_string();
        }
        let mut parts: Vec<&str> = Vec::new();
        let pairs: &[(Self, &str)] = &[
            (Self::EQUIP, "equip"),
            (Self::QUEST, "quest"),
            (Self::SKILL, "skill"),
            (Self::DISENCHANT, "disenchant"),
            (Self::USE, "use"),
            (Self::VENDOR, "vendor"),
            (Self::TRASH, "trash"),
        ];
        for (flag, name) in pairs {
            if self.contains(*flag) {
                parts.push(name);
            }
        }
        parts.join(", ")
    }
}

impl std::ops::Sub for LootPolicy {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 & !rhs.0)
    }
}

impl Default for StrategyFlags {
    fn default() -> Self {
        Self::NONE
    }
}

impl std::ops::BitOr for StrategyFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0, self.1 | rhs.1)
    }
}

/// Positioning stance — the Mangosbot addon's `stance` toolbar.
///
/// These correspond to the addon's stance buttons: `stance near`,
/// `stance behind`, `stance tank`, `stance turnback`. Each maps to
/// a set of strategy flags that gate reactive positioning subtrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PositionStance {
    /// Default positioning — no special positioning flags added.
    #[default]
    Near,
    /// Attack from behind (melee DPS). Enables BEHIND strategy flag.
    Behind,
    /// Off-tank stance. Enables CLOSE strategy flag.
    Tank,
    /// Tank positions so the mob's back faces the raid. Enables CLOSE + BEHIND.
    Turnback,
}

impl PositionStance {
    #[expect(clippy::should_implement_trait)]
    #[must_use]
    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "near" | "default" | "none" => Self::Near,
            "behind" => Self::Behind,
            "tank" => Self::Tank,
            "turnback" => Self::Turnback,
            _ => return None,
        })
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Near => "near",
            Self::Behind => "behind",
            Self::Tank => "tank",
            Self::Turnback => "turnback",
        }
    }

    /// Strategy flags to add for this positioning stance.
    #[must_use]
    pub fn strategy_flags(self) -> StrategyFlags {
        match self {
            Self::Near => StrategyFlags::NONE,
            Self::Behind => StrategyFlags::BEHIND,
            Self::Tank => StrategyFlags::CLOSE,
            Self::Turnback => StrategyFlags::CLOSE | StrategyFlags::BEHIND,
        }
    }

    /// All positioning-related strategy flags that should be cleared
    /// when switching stances.
    #[must_use]
    pub fn all_position_flags() -> StrategyFlags {
        StrategyFlags::BEHIND | StrategyFlags::CLOSE
    }
}

/// How followers arrange themselves around the master when in Follow mode.
///
/// Exact 1:1 mirror of `PlayerBots`' 11 formations registered in
/// `PlayerBots/playerbot/strategy/values/Formations.cpp::FormationValue::Load`
/// (lines 543–600). Chat commands must accept these names verbatim
/// because `RaidControl` and PlayerBots-compatible addons speak this vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FollowFormation {
    /// Cluster tightly near the leader using follow-angle slot (default).
    #[default]
    Near,
    /// Tight melee range (follow-angle slot, offset = follow range).
    Melee,
    /// Single-file queue directly behind leader (angle = π).
    Queue,
    /// Near + random jitter, re-rolled every 3 seconds.
    Chaos,
    /// Circle around the current combat target (or follow target).
    Circle,
    /// Group-wide single line perpendicular to leader's facing.
    Line,
    /// Two lines — tanks front, DPS/healers back — of leader's facing.
    Shield,
    /// Arrow/V wedge behind leader; group roster placed symmetrically.
    Arrow,
    /// Raid blocks: lines of 5 with depth offset.
    Raid,
    /// Maintain a far angle relative to leader's facing.
    Far,
    /// Fixed offset relative to leader, saved in per-bot position map.
    Custom,
}

impl FollowFormation {
    #[expect(clippy::should_implement_trait)]
    #[must_use]
    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "near" | "default" => Self::Near,
            "melee" => Self::Melee,
            "queue" => Self::Queue,
            "chaos" => Self::Chaos,
            "circle" => Self::Circle,
            "line" => Self::Line,
            "shield" => Self::Shield,
            "arrow" => Self::Arrow,
            "raid" => Self::Raid,
            "far" => Self::Far,
            "custom" => Self::Custom,
            _ => return None,
        })
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Near => "near",
            Self::Melee => "melee",
            Self::Queue => "queue",
            Self::Chaos => "chaos",
            Self::Circle => "circle",
            Self::Line => "line",
            Self::Shield => "shield",
            Self::Arrow => "arrow",
            Self::Raid => "raid",
            Self::Far => "far",
            Self::Custom => "custom",
        }
    }
}

/// Reactivity level for autonomous combat engagement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reactivity {
    /// Never engage unless ordered.
    Passive,
    /// Fight back when attacked.
    #[default]
    Defensive,
    /// Engage any hostile in range.
    Aggressive,
}

impl Reactivity {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passive => "passive",
            Self::Defensive => "defensive",
            Self::Aggressive => "aggressive",
        }
    }
}

// ── Raid target icons ────────────────────────────────────────────────────
//
// One numbering, 1..=8, used everywhere a raid target is *named*: `parse_rti` stores it,
// `rti_icon_name` prints it, `RTI_KILL_ORDER` walks it, and `get_unit_with_raid_icon` takes it.
// The only 0-based form is `group_set_target_icon`'s raw `Group::SetTargetIcon` index, which
// translates at that call. Treating a stored icon as 0-based shifted every choice by one mark and
// lost the skull off the end of the 8-slot array.

/// Star (icon 1) — the lowest raid target icon.
pub const RTI_STAR: u8 = 1;
/// Moon (icon 5) — the conventional crowd-control mark (the one you sheep).
pub const RTI_MOON: u8 = 5;
/// Skull (icon 8) — the conventional kill-first / tank mark, and top of the kill order.
pub const RTI_SKULL: u8 = 8;

/// Which of upstream's `AiFactory` group branches a bot's default strategy kit was built for —
/// recomputed by the `ResetStrategies` port (`bot::init::rebuild_strategies`) whenever the bot's
/// master or group changes.
///
/// upstream: `AiFactory::AddDefaultCombatStrategies` / `AddDefaultNonCombatStrategies` branch on
/// `player->GetGroup()`, `IsGroupLeader()` and `GetMaster()->GetPlayerbotAI()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KitContext {
    /// Not in a group: the free-bot kit (`flee`, `boost`, travel / grind / rpg / guild …).
    #[default]
    Ungrouped,
    /// Leads a bot-only group (or is a self-botting player's own character): upstream's
    /// `!GetGroup() || IsGroupLeader()` free-bot branch.
    Leader,
    /// A follower in a bot-led, bot-only group: upstream's `master->GetPlayerbotAI()` branch.
    BotMaster,
    /// A member of a group with a real player in it. DESIGN-STRICT (deliberate deviation from
    /// upstream, which still runs the random-bot extras here): the bot exists for that human —
    /// follow / formation, role combat, self-preservation, buffs / heals, human-first loot, and
    /// nothing self-directed (no quest / grind / gather / rpg wander / guild / auction / travel).
    /// See `docs/design/bot-role-and-raid-coordination.md` §1-§2.
    HumanGroup,
}

/// A standing `resist <school>` order: the school, the resist outfit put on for it (if any), and the
/// class preferences it replaced, restored when the order is cleared or changed. upstream: the
/// `resist order` (`school[:outfit]`) and `resist order strategies` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResistOrder {
    pub school: &'static str,
    pub outfit: Option<String>,
    pub restore: crate::bot::class_prefs::ClassPrefs,
}

/// A `get <object>` order: the object to loot, its name for the replies, who asked (the bot comes
/// back to them), and when it started (it gives up after a while). upstream: the `fetch target`,
/// `fetch requester` and `fetch start time` values of `GetObjectAction` / `FetchObjectAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchOrder {
    pub object: u64,
    pub name: String,
    pub requester: UnitHandle,
    pub started_ms: u64,
}

/// A commanded auction-house pass (`ah vendor` / `ah bid vendor`): list or buy, for whom, and when
/// it was ordered (the pass runs once per order). upstream: `AhAction` / `AhBidAction` with `vendor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AhOrder {
    pub buy: bool,
    pub requester: UnitHandle,
    pub issued_ms: u64,
}

/// What a commanded vendor pass sells. upstream: `SellAction::Execute`'s item text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SellScope {
    /// Everything the bot can spare (`s *`, `sell all`). upstream: `SellAllLegacy`.
    Junk,
    /// Grey items only (`vendor`, `s gray`). upstream: the `"gray"` item text.
    Grey,
    /// Every stack of one item (`s <item>`). upstream: an item link or name.
    Item(u32),
}

/// A commanded vendor pass (`s …` / `sell …` / `vendor`): what to sell, for whom, on which channel
/// to answer, and when it was ordered (the pass runs once per order). upstream: `SellAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SellOrder {
    pub scope: SellScope,
    pub requester: UnitHandle,
    /// Answer on the addon channel rather than by whisper.
    pub addon: bool,
    pub issued_ms: u64,
}

/// A named combat order. upstream: `CombatOrderTargetValue` (`"assist:<name>"` /
/// `"protect:<name>"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatOrder {
    /// `protect` (fight what attacks `member`) rather than `assist` (fight `member`'s target).
    pub protect: bool,
    /// The groupmate.
    pub member: UnitHandle,
}

/// Per-bot runtime settings. Modified by chat commands.
// Settings record: the toggles are independent named knobs read by-name and
// interleaved with ranges/enums/handles, not a homogeneous flag set.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct BotSettings {
    // -- Behavior --
    pub mode: BehaviorMode,
    pub reactivity: Reactivity,
    /// Per-state strategy engines — `PlayerBots` has four independent engines
    /// per bot (combat / non-combat / reaction / dead), each with its
    /// own strategy list toggled by `co` / `nc` / `react` / `de`.
    pub strategies: StrategySet,
    /// Per-class init strategies snapshot (set once in `create_bot`).
    /// `Reset` / `ResetStrategies` restore `strategies` to this instead
    /// of the empty `playerbots_defaults()` baseline so per-class defaults survive.
    pub init_strategies: StrategySet,
    /// The group branch `init_strategies` was built for (see [`KitContext`]).
    pub kit: KitContext,
    /// Whether this bot is a random bot (vs a player's own alt bot) — which of the configured
    /// `[playerbots.strategies]` edit strings its kit takes (`random_bot_*` or the player-bot ones).
    /// upstream: `sRandomPlayerbotMgr.IsRandomBot(player)` in `AiFactory`.
    pub random_bot: bool,

    // -- Combat tuning --
    pub focus_target: Option<UnitHandle>,
    /// Whether `focus_target` is a player's explicit order (`attack` / `pull` / RTSC — a live
    /// `forced_intention`) rather than the policy's own pick (defend self / defend group / assist).
    /// Only an order outranks the targeting priority (PvP emergency, raid marks, tank add pickup,
    /// DPS assist); the policy's pick is the fallback beneath them. Refreshed each tick by
    /// `policy::apply`.
    pub focus_commanded: bool,
    /// The dungeon coordinator's standing orders for this bot (threat gates, …), replaced whole by
    /// each `OrdersAssigned` event. Empty outside a coordinated dungeon. design: D1 / D5.
    pub coordinator: crate::bot::coordination::CoordinatorOrders,
    pub protect_target: Option<UnitHandle>,
    /// `order assist|protect <name>` — the groupmate whose fight this bot joins (assist: their
    /// target; protect: whatever is hitting them). upstream: the `combat order target` value.
    pub combat_order: Option<CombatOrder>,
    /// `avoid creature <id|name>,…` — the creature entries the `avoid specific creatures` strategy
    /// keeps the bot away from. upstream: the `avoid creature list` value.
    pub avoid_creatures: Vec<u32>,
    /// `resist <school>` — the standing resistance order, if any. upstream: the `resist order` and
    /// `resist order strategies` values.
    pub resist: Option<ResistOrder>,
    /// `get <object>` — the object being fetched, if any. upstream: the `fetch target` value.
    pub fetch: Option<FetchOrder>,
    /// `ah vendor` / `ah bid vendor` — the last commanded auction-house pass.
    pub ah_order: Option<AhOrder>,
    /// `s …` / `sell …` / `vendor` — the last commanded vendor pass.
    pub sell_order: Option<SellOrder>,
    pub spell_blacklist: HashSet<SpellId>,
    pub max_combat_range: f32,
    pub flee_hp_pct: f32,

    // -- Healing priorities --
    pub heal_self_threshold: f32,
    pub heal_party_threshold: f32,

    // -- Movement --
    pub follow_distance: f32,
    pub follow_distance_raid: f32,
    pub attack_range: f32,
    pub spell_range: f32,
    pub heal_range: f32,
    pub shoot_range: f32,
    pub flee_range: f32,
    /// `range loot <yards>` / `collect distance:<yards>` — the bot's own loot range, overriding
    /// the configured one; `0` = unset. upstream: the `range`/`loot` value read by
    /// `AddAllLootAction::AddLoot` (`customLootDistance`).
    pub loot_range: f32,
    pub follow_formation: FollowFormation,
    pub guard_position: Option<(f32, f32, f32)>,
    /// Set when a `flee` / `runaway` / `panic` command arrives. Cleared
    /// when the flee reaches its destination or after ~5 seconds.
    pub flee_override_until_ms: u64,

    // -- Economy --
    pub auto_repair: bool,
    pub auto_vendor: bool,

    // -- Features --
    pub auto_loot: bool,
    pub auto_mount: bool,
    pub auto_resurrect: bool,
    pub auto_accept_quest: bool,
    pub verbose: bool,

    // -- RTSC (Real-Time Strategy Control) --
    /// Whether this bot is currently selected for RTSC commands.
    pub rtsc_selected: bool,
    /// Pending action for the next spell-target position. Stored with the
    /// server-time ms when it was queued so a stale pending action (master
    /// queued the action but never cast Aedm) is auto-cleared after
    /// `RTSC_PENDING_TTL_MS` — otherwise the next unrelated Aedm cast would
    /// be misinterpreted as fulfilling the queued command.
    pub rtsc_pending_action: Option<(RtscAction, u64)>,
    /// Named waypoints saved via RTSC. `PlayerBots` stores these as per-bot
    /// `"RTSC saved location::<name>"` blackboard entries
    /// (`RtscAction.cpp:83`). The reserved names `"jump"` and
    /// `"jump point"` are used by the two-stage jump recorder — see
    /// [`crate::rtsc`].
    pub rtsc_waypoints: HashMap<String, (f32, f32, f32)>,
    /// Last observed Aedm (spell 30758) cast position, consumed by
    /// `rtsc last`. `PlayerBots` stores this as the `"see spell location"`
    /// AI value (`RtscAction.cpp:310`).
    pub rtsc_last_seen: Option<(f32, f32, f32)>,

    // -- Misc tunables driven by chat commands --
    /// Warrior stance (0=none, 1=battle, 2=defensive, 3=berserker).
    /// Ignored by non-warrior classes.
    pub stance: u8,
    /// Positioning stance — the Mangosbot addon's `stance` toolbar
    /// (`stance near`, `stance behind`, `stance tank`, `stance turnback`).
    /// Controls which positioning strategy flags are active.
    pub position_stance: PositionStance,
    /// `save mana` toggle — when true, the bot prefers cheap casts and avoids
    /// full-cost rotation spells until mana is topped up.
    /// Save mana level: 0 = off, 1-5 = increasing conservation. `PlayerBots` uses
    /// levels 1-5; the Mangosbot addon buttons map to `save mana 1` through
    /// `save mana 5`. Level 0 disables mana conservation entirely.
    pub save_mana: u8,
    /// `move style wait` toggle (upstream `MoveStyleValue` holding `"wait"`). When set, a melee bot
    /// chasing a moving enemy that is approaching head-on holds position and lets it close instead
    /// of running at it. Set via the `move style wait` command; cleared by any other `move style`.
    /// (The `noedge` style has no consumer upstream, so only `wait` is modelled.)
    pub move_style_wait: bool,
    /// Loot-policy bitfield driven by the Mangosbot `ll` command.
    pub loot_policy: LootPolicy,
    /// `self res` toggle — when true, the bot will use a soulstone / ankh /
    /// reincarnation when it dies, instead of running back from graveyard.
    pub self_res: bool,
    /// `cheat <flags>` — dev-only bitfield. Specific flags are interpreted by
    /// the BT/world modules; zero means no cheats active.
    pub cheat_flags: u32,
    /// Items the bot should never sell, destroy, or disenchant. Populated by
    /// the `keep <itemid>` command.
    pub keep_items: HashSet<ItemId>,
    /// Which chat channels the bot should send verbose replies on. Bitfield
    /// matching [`ChatChannel`]. Default is none (silent).
    pub chat_channels: u32,
    /// Persistent raid-target-icon preference set by `rti <icon>`. When set,
    /// world/combat modules may use it as the bot's default focus icon.
    /// Icons are 1..=8 ([`RTI_STAR`]..[`RTI_SKULL`]) — the same numbering the `rti` command parses,
    /// `rti_icon_name` prints, and `get_unit_with_raid_icon` takes. Never 0-based.
    pub preferred_rti_icon: Option<u8>,
    /// Persistent CC raid-target-icon preference set by `rti cc <icon>`.
    /// Mangosbot's per-bot CC mark selector. When set, the reactive/CC
    /// subtree targets the mob bearing this icon with the class CC spell.
    pub preferred_cc_rti_icon: Option<u8>,

    /// Class-specific preferences (rogue weapon poisons, shaman totem
    /// loadout, etc). Only the variant matching the bot's class is ever
    /// populated — seeded at `BotState::new` time via
    /// `ClassPrefs::default_for`, mutated by chat commands.
    pub class_prefs: ClassPrefs,

    /// Cross-boss / instance-wide duty preferences (BWL suppression
    /// disarm, MC rune dousing). Class-agnostic — a raid leader
    /// whispers bots individually to designate carriers or opt bots
    /// out. Default: every field is [`DutyMode::Auto`], so any
    /// eligible bot participates.
    pub encounter_prefs: EncounterPrefs,

    /// `wait for attack <N>` — seconds to delay before engaging after pull.
    /// 0 = engage immediately (default).
    pub wait_for_attack_secs: u32,
    /// User-defined combat rotation priority list (`.bot pol rot Name:bits,...` from
    /// `SilvermoonBrain`). Evaluated ahead of the class's default rotation; empty = class default.
    pub custom_rotation: Vec<CustomRotationRule>,

    /// `blacklisted_spells` — spells the bot should never cast (from `ss`
    /// command). Different from `spell_blacklist` which is per-session; this
    /// one accumulates across commands.
    pub blacklisted_spells: HashSet<SpellId>,

    /// How chatty the bot's coordinator/raid narration is (set by the `verbosity` command). Cosmetic
    /// role/slot **self-announce** ("On it — tanking") is spoken ONLY at [`NarrationVerbosity::High`];
    /// at the default [`NarrationVerbosity::Normal`] it is silent, so a 40-bot raid isn't flooded with
    /// each bot announcing itself. Genuinely useful raid calls (leader plan, raid-warnings, ready
    /// checks) are unaffected. See `docs/design/bot-role-and-raid-coordination.md` D12.
    pub narration_verbosity: NarrationVerbosity,
}

/// Chat channel bitfield for `BotSettings::chat_channels`. Mirrors the `PlayerBots`
/// `chat` command verbosity toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ChatChannel {
    Say = 1 << 0,
    Party = 1 << 1,
    Raid = 1 << 2,
    Guild = 1 << 3,
    Whisper = 1 << 4,
}

impl ChatChannel {
    #[must_use]
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "say" | "s" => Self::Say,
            "party" | "p" => Self::Party,
            "raid" | "r" => Self::Raid,
            "guild" | "g" => Self::Guild,
            "whisper" | "w" => Self::Whisper,
            _ => return None,
        })
    }
}

/// How chatty a bot is (design D12). Three bands: the leader voice's **critical** calls (the ready
/// check, "Start DPS!", a warning to a human about to pull aggro) are spoken at every level; its
/// **tactical** calls (kill-order marks, crowd-control assignments, a back-off to a bot) from
/// [`Normal`](Self::Normal) up; and a bot's cosmetic role/slot **self-announce** ("On it —
/// tanking") only at [`High`](Self::High), so a 40-bot raid isn't flooded with every bot announcing
/// itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub enum NarrationVerbosity {
    /// Critical calls only.
    Quiet,
    /// Critical and tactical calls; silent on the self-announce (the default).
    #[default]
    Normal,
    /// Everything, including this bot's own role/slot, once per actual assignment change.
    High,
}

impl NarrationVerbosity {
    /// Parse a `verbosity <level>` argument. `quiet`/`low`/`off` → `Quiet`; `normal` → `Normal`;
    /// `high`/`loud`/`verbose`/`on` → `High`.
    #[must_use]
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "quiet" | "low" | "off" => Self::Quiet,
            "normal" => Self::Normal,
            "high" | "loud" | "verbose" | "on" => Self::High,
            _ => return None,
        })
    }

    /// The display word for a reply / query.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }
}

/// What to do with the next RTSC spell-target position.
#[derive(Debug, Clone, PartialEq)]
pub enum RtscAction {
    /// Move to the position. `exact` = skip formation offset.
    Move { exact: bool },
    /// Save the position as a named waypoint.
    Save { name: String },
    /// Two-stage jump recording. The spell-land consumer writes into
    /// `rtsc_waypoints["jump"]` first, then `rtsc_waypoints["jump point"]`
    /// on the second Aedm cast. `PlayerBots` reference: `RtscAction.cpp:315-344`.
    Jump,
}

/// One user-configured combat rotation rule (from `SilvermoonBrain` `.bot pol rot`).
/// Condition bitflags match `SilvermoonBrain.lua`:
/// - `1` = not active (debuff missing on target / buff missing on self)
/// - `2` = target below 20% health
/// - `4` = self below 50% health
/// - `8` = opener (target above 90% health)
/// - `32` = target is casting
/// - `64` = 2+ enemies attacking self
/// - `128` = target is humanoid
/// - `(cond / 256) % 8` = at least N combo points (1..=5)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomRotationRule {
    pub spell_id: u32,
    pub name: String,
    pub cond: u32,
}

impl Default for BotSettings {
    fn default() -> Self {
        Self {
            mode: BehaviorMode::Follow,
            reactivity: Reactivity::Defensive,
            strategies: StrategySet::playerbots_defaults(),
            init_strategies: StrategySet::playerbots_defaults(),
            kit: KitContext::Ungrouped,
            random_bot: false,
            focus_target: None,
            focus_commanded: false,
            coordinator: crate::bot::coordination::CoordinatorOrders::default(),
            protect_target: None,
            combat_order: None,
            avoid_creatures: Vec::new(),
            resist: None,
            fetch: None,
            ah_order: None,
            sell_order: None,
            spell_blacklist: HashSet::new(),
            max_combat_range: 40.0,
            flee_hp_pct: 0.0,
            heal_self_threshold: 0.60,
            heal_party_threshold: 0.80,
            follow_distance: 1.5,
            follow_distance_raid: 1.5,
            attack_range: 30.0,
            spell_range: 26.0,
            heal_range: 25.0,
            shoot_range: 26.0,
            flee_range: 20.0,
            loot_range: 0.0,
            follow_formation: FollowFormation::Near,
            guard_position: None,
            flee_override_until_ms: 0,
            auto_repair: true,
            auto_vendor: true,
            auto_loot: true,
            auto_mount: true,
            auto_resurrect: true,
            auto_accept_quest: true,
            verbose: false,
            rtsc_selected: false,
            rtsc_pending_action: None,
            rtsc_waypoints: HashMap::new(),
            rtsc_last_seen: None,
            stance: 0,
            position_stance: PositionStance::Near,
            save_mana: 0,
            move_style_wait: false,
            loot_policy: LootPolicy::defaults(),
            self_res: false,
            cheat_flags: 0,
            keep_items: HashSet::new(),
            chat_channels: 0,
            preferred_rti_icon: None,
            preferred_cc_rti_icon: None,
            class_prefs: ClassPrefs::None,
            encounter_prefs: EncounterPrefs::default(),
            wait_for_attack_secs: 0,
            custom_rotation: Vec::new(),
            blacklisted_spells: HashSet::new(),
            narration_verbosity: NarrationVerbosity::Normal,
        }
    }
}

impl BehaviorMode {
    #[expect(clippy::should_implement_trait)]
    #[must_use]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "follow" => Some(Self::Follow),
            "stay" => Some(Self::Stay),
            "grind" => Some(Self::Grind),
            "quest" => Some(Self::Quest),
            "passive" => Some(Self::Passive),
            "guard" => Some(Self::Guard),
            "rpg" | "wander" => Some(Self::Rpg),
            "bg" => Some(Self::Bg),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Follow => "follow",
            Self::Stay => "stay",
            Self::Grind => "grind",
            Self::Quest => "quest",
            Self::Passive => "passive",
            Self::Guard => "guard",
            Self::Rpg => "rpg",
            Self::Bg => "bg",
        }
    }
}

/// Server-global AI tuning constants mirrored from `PlayerBots`'
/// `PlayerbotAIConfig` (populated from `aiplayerbot*.conf.dist.in`). Every
/// value here is read at runtime by some trigger, value, or action — `PlayerBots`
/// exposes them as `sPlayerbotAIConfig.xxx`, and individual rotations
/// depend on the exact numbers matching (e.g. `sightDistance = 75` is the
/// sensor horizon, `spellDistance = 25` gates cast-gated kite leaves).
///
/// These are server-wide, not per-bot. The Rust port keeps one instance
/// alongside `BotSettings` for now (constructed via `playerbots_defaults()`) and
/// will later be loaded from the same config file. Per-bot overrides
/// (like `follow_distance`) still live on `BotSettings`, which read from
/// this struct at bot-init time.
///
/// All values come straight from `PlayerBots` `PlayerbotAIConfig.cpp`
/// defaults — change them together with any `PlayerBots` upstream change.
// Config record mirroring PlayerbotAIConfig: each bool is an independent
// named config knob read by-name alongside numeric/distance fields.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct BotAiConfig {
    // -- Timing (milliseconds) --
    pub global_cool_down_ms: u32,
    pub react_delay_ms: u32,
    pub max_wait_for_move_ms: u32,
    pub passive_delay_ms: u32,
    pub repeat_delay_ms: u32,
    pub error_delay_ms: u32,
    pub rpg_delay_ms: u32,
    pub sit_delay_ms: u32,
    pub return_delay_ms: u32,
    pub loot_delay_ms: u32,
    pub expire_action_time_ms: u32,
    pub dispel_aura_duration_ms: u32,

    // -- Distances (yards) --
    pub sight_distance: f32,
    pub spell_distance: f32,
    pub shoot_distance: f32,
    pub heal_distance: f32,
    pub react_distance: f32,
    pub grind_distance: f32,
    pub aggro_distance: f32,
    pub loot_distance: f32,
    pub group_member_loot_distance: f32,
    pub group_member_loot_distance_active_master: f32,
    pub gathering_distance: f32,
    pub gathering_distance_active_master: f32,
    pub flee_distance: f32,
    pub too_close_distance: f32,
    pub melee_distance: f32,
    pub follow_distance: f32,
    pub raid_follow_distance: f32,
    pub wander_min_distance: f32,
    pub wander_max_distance: f32,
    pub whisper_distance: f32,
    pub contact_distance: f32,
    pub aoe_radius: f32,
    pub rpg_distance: f32,
    pub proximity_distance: f32,
    pub far_distance: f32,
    pub max_free_move_distance: f32,
    pub free_move_delay: f32,

    // -- Health / mana thresholds (% of max, 0..=100) --
    pub critical_health: u8,
    pub low_health: u8,
    pub medium_health: u8,
    pub almost_full_health: u8,
    pub low_mana: u8,
    pub medium_mana: u8,

    // -- Jump mechanics --
    pub jump_no_combat_chance: f32,
    pub jump_melee_in_combat_chance: f32,
    pub jump_random_chance: f32,
    pub jump_in_place_chance: f32,
    pub jump_backward_chance: f32,
    pub jump_height_limit: f32,
    pub jump_v_speed: f32,
    pub jump_h_speed: f32,
    pub jump_in_bg: bool,
    pub jump_with_player: bool,
    pub jump_follow: bool,
    pub jump_chase: bool,

    // -- Formation / movement policy --
    pub default_formation: FollowFormation,
    pub use_wander_as_default_follow_strategy: bool,
}

impl BotAiConfig {
    /// Hard-coded `PlayerBots` defaults from `PlayerbotAIConfig.cpp`. These match
    /// `aiplayerbot*.conf.dist.in` — the server can later override by
    /// reading that config, but until the Rust port loads a config file
    /// this is the single source of truth.
    #[must_use]
    pub const fn playerbots_defaults() -> Self {
        Self {
            // Timing.
            global_cool_down_ms: 500,
            react_delay_ms: 100,
            max_wait_for_move_ms: 3000,
            passive_delay_ms: 4000,
            repeat_delay_ms: 5000,
            error_delay_ms: 5000,
            rpg_delay_ms: 3000,
            sit_delay_ms: 30000,
            return_delay_ms: 7000,
            loot_delay_ms: 750,
            expire_action_time_ms: 5000,
            dispel_aura_duration_ms: 2000,

            // Distances.
            sight_distance: 75.0,
            spell_distance: 25.0,
            shoot_distance: 25.0,
            heal_distance: 125.0,
            react_distance: 150.0,
            grind_distance: 75.0,
            aggro_distance: 22.0,
            loot_distance: 25.0,
            group_member_loot_distance: 15.0,
            group_member_loot_distance_active_master: 10.0,
            gathering_distance: 15.0,
            gathering_distance_active_master: 5.0,
            flee_distance: 8.0,
            too_close_distance: 5.0,
            melee_distance: 1.5,
            follow_distance: 1.5,
            raid_follow_distance: 5.0,
            wander_min_distance: 5.0,
            wander_max_distance: 50.0,
            whisper_distance: 6000.0,
            contact_distance: 0.5,
            aoe_radius: 5.0,
            rpg_distance: 80.0,
            proximity_distance: 20.0,
            far_distance: 20.0,
            max_free_move_distance: 150.0,
            free_move_delay: 30.0,

            // Thresholds.
            critical_health: 20,
            low_health: 50,
            medium_health: 70,
            almost_full_health: 90,
            low_mana: 15,
            medium_mana: 40,

            // Jump mechanics.
            jump_no_combat_chance: 0.5,
            jump_melee_in_combat_chance: 0.5,
            jump_random_chance: 0.20,
            jump_in_place_chance: 0.50,
            jump_backward_chance: 0.10,
            jump_height_limit: 60.0,
            jump_v_speed: 7.96,
            jump_h_speed: 7.0,
            jump_in_bg: false,
            jump_with_player: false,
            jump_follow: true,
            jump_chase: true,

            // Formation.
            default_formation: FollowFormation::Near,
            use_wander_as_default_follow_strategy: true,
        }
    }
}

impl Default for BotAiConfig {
    fn default() -> Self {
        Self::playerbots_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_sane() {
        let s = BotSettings::default();
        assert_eq!(s.mode, BehaviorMode::Follow);
        assert_eq!(s.reactivity, Reactivity::Defensive);
        assert!(s.spell_blacklist.is_empty());
        assert!(s.auto_loot);
        assert!(s.auto_repair);
    }

    #[test]
    fn playerbots_default_follow_distance_is_1_5() {
        // PlayerBots `followDistance = 1.5`; previous Rust default was 3.0,
        // which caused bots to string out too far in raids.
        let s = BotSettings::default();
        assert!((s.follow_distance - 1.5).abs() < f32::EPSILON);
        assert_eq!(s.follow_formation, FollowFormation::Near);
    }

    #[test]
    fn playerbots_default_strategies_match_aiconfig_cpp() {
        // PlayerBots AiFactory defaults: NonCombat has `+return,+delayed roll`, plus
        // TRAVEL (added so masterless bots quest/travel to a purpose by default).
        let s = StrategySet::playerbots_defaults();
        assert_eq!(s.get(BotStateKind::Combat), StrategyFlags::NONE);
        assert_eq!(
            s.get(BotStateKind::NonCombat),
            StrategyFlags(StrategyFlags::RETURN.0 | StrategyFlags::DELAYED_ROLL.0, 0)
                | StrategyFlags::TRAVEL
        );
        assert_eq!(s.get(BotStateKind::Reaction), StrategyFlags::NONE);
        assert_eq!(s.get(BotStateKind::Dead), StrategyFlags::NONE);
    }

    #[test]
    fn bot_ai_config_playerbots_defaults_match_playerbotaiconfig_cpp() {
        // Spot-check a cross-section of §3.1 values so upstream PlayerBots
        // changes (or accidental local edits) surface loudly.
        let c = BotAiConfig::playerbots_defaults();
        // Timing.
        assert_eq!(c.global_cool_down_ms, 500);
        assert_eq!(c.react_delay_ms, 100);
        assert_eq!(c.return_delay_ms, 7000);
        // Distances.
        assert!((c.sight_distance - 75.0).abs() < f32::EPSILON);
        assert!((c.spell_distance - 25.0).abs() < f32::EPSILON);
        assert!((c.flee_distance - 8.0).abs() < f32::EPSILON);
        assert!((c.follow_distance - 1.5).abs() < f32::EPSILON);
        assert!((c.melee_distance - 1.5).abs() < f32::EPSILON);
        // Thresholds.
        assert_eq!(c.critical_health, 20);
        assert_eq!(c.low_health, 50);
        assert_eq!(c.low_mana, 15);
        // Jump mechanics.
        assert!((c.jump_v_speed - 7.96).abs() < f32::EPSILON);
        assert!(c.jump_follow);
        assert!(!c.jump_in_bg);
        // Formation.
        assert_eq!(c.default_formation, FollowFormation::Near);
        assert!(c.use_wander_as_default_follow_strategy);
    }

    #[test]
    fn strategy_flags_fit_in_backing_store() {
        // Every named strategy in NAME_TABLE must be representable in
        // the backing store (two u128 words). If a future edit runs off
        // the end of the range, this test catches it immediately.
        for (flag, name) in StrategyFlags::NAME_TABLE {
            assert!(
                flag.0 != 0 || flag.1 != 0,
                "strategy `{name}` has zero bits — off the end of the backing store?"
            );
        }
    }

    #[test]
    fn strategy_name_table_is_bijective() {
        // NAME_TABLE is the single source of truth for parse_name /
        // describe. No duplicate flags, no duplicate names.
        let table = StrategyFlags::NAME_TABLE;
        for (i, a) in table.iter().enumerate() {
            for b in table.iter().skip(i + 1) {
                assert!(
                    a.0.0 != b.0.0 || a.0.1 != b.0.1,
                    "duplicate bit between `{}` and `{}`",
                    a.1,
                    b.1
                );
                assert_ne!(a.1, b.1, "duplicate name `{}`", a.1);
            }
        }
    }

    #[test]
    fn playerbots_step6_strategy_names_all_parse() {
        // Every §3.2 per-class / §3.1 all-bot name must round-trip
        // through parse_name → describe. Catches typos in NAME_TABLE
        // that would silently drop chat-filter / query coverage.
        let names = [
            // All-bot.
            "mount",
            "avoid mobs",
            "racials",
            "default",
            "duel",
            "pvp",
            "ai chat",
            "wbuff",
            // Combat-role hints.
            "tank assist",
            "dps assist",
            "pull",
            "pull back",
            "close",
            "aoe",
            "ranged",
            "behind",
            "buff",
            "cure",
            "boost",
            "cc",
            "flee",
            // Class features.
            "offheal",
            "offdps",
            "poisons",
            "stealth",
            "totems",
            "aura",
            "blessing",
            "aspect",
            "sting",
            "pet",
            "curse",
            "dksquest",
            "tank feral",
            "dps feral",
            // Spec names (warrior, priest, mage, warlock, paladin, shaman, druid,
            // hunter, rogue, dk).
            "arms",
            "fury",
            "protection",
            "discipline",
            "holy",
            "shadow",
            "arcane",
            "fire",
            "frost",
            "affliction",
            "demonology",
            "destruction",
            "retribution",
            "elemental",
            "enhancement",
            "restoration",
            "balance",
            "beast mastery",
            "marksmanship",
            "survival",
            "assassination",
            "combat",
            "subtlety",
            "blood",
            "unholy",
            "frost aoe",
            "unholy aoe",
            // The original set still resolves.
            "return",
            "delayed roll",
            "rpg",
            "rtsc",
            "grind",
            "emote",
        ];
        for n in names {
            let parsed = StrategyFlags::parse_name(n);
            assert!(parsed.is_some(), "parse_name({n:?}) returned None");
            let f = parsed.expect("parsed flag is Some");
            assert_eq!(f.describe(), n, "describe round-trip mismatch for `{n}`");
        }
    }

    #[test]
    fn return_and_delayed_roll_parse_and_describe() {
        assert_eq!(
            StrategyFlags::parse_name("return"),
            Some(StrategyFlags::RETURN)
        );
        assert_eq!(
            StrategyFlags::parse_name("delayed roll"),
            Some(StrategyFlags::DELAYED_ROLL)
        );
        let both = StrategyFlags(StrategyFlags::RETURN.0 | StrategyFlags::DELAYED_ROLL.0, 0);
        assert_eq!(both.describe(), "return, delayed roll");
    }

    #[test]
    fn behavior_mode_roundtrip() {
        for mode in [
            BehaviorMode::Follow,
            BehaviorMode::Stay,
            BehaviorMode::Grind,
            BehaviorMode::Quest,
            BehaviorMode::Passive,
            BehaviorMode::Guard,
            BehaviorMode::Rpg,
            BehaviorMode::Bg,
        ] {
            assert_eq!(BehaviorMode::from_str(mode.as_str()), Some(mode));
        }
    }
}
