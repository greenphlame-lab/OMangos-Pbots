mod auction;
mod group_finder;
/// Bot command system — parse chat commands and apply to bot settings.
///
/// Commands arrive as whispers from the master player, parsed by `parser::parse()`,
/// queued on `BotState::pending_commands`, and applied here before each tick.
pub mod outfit;
pub mod parser;
pub mod preprocess;
pub mod protocol;
mod resist;
pub mod security;
mod survey;

use crate::bot::class_prefs::{
    HunterAspect, HunterSting, HunterTrap, PaladinAura, PaladinBlessing, PoisonKind, ShamanImbue,
    TotemRole, TotemSlot, WarlockCurse, WarlockPet, WarriorStance, WeaponHand,
};
use crate::bot::settings::{
    BehaviorMode, BotSettings, BotStateKind, ChatChannel, PositionStance, Reactivity, RtscAction,
    SellScope, StrategyFlags,
};
use core::fmt::Write as _;

use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use playerbot_world::{BotInventoryItem, ItemId, SpellId, UnitHandle, World};

/// What the debug-information commands (`why`, `debug bt`) answer on a server built without the
/// `bot-debug` cargo feature: the "why" line and the BT path are debug capture, and a production build
/// compiles none of it. The command still answers — a silent bot, or an "unknown command", would read
/// as a broken bot rather than a lean build.
#[cfg(not(feature = "bot-debug"))]
pub const DEBUG_UNAVAILABLE: &str =
    "debug info not available on this server (built without bot-debug)";

/// A word of the bot-led dungeon run (design §16 D27), as the dungeon coordinator takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadCommand {
    /// `lead` — the bot tank leads the group through the dungeon's route.
    Lead,
    /// `stop leading` — the human drives again; the bots follow and assist.
    StopLeading,
    /// `wait` — the leader holds where it is and pulls nothing until `go`.
    Wait,
    /// `go` — carry on (after a `wait`, or skipping the route's wait at this pack).
    Go,
    /// `yes` to the bot tank's "Want me to lead?".
    Accept,
    /// `no` to it.
    Decline,
}

/// All bot commands, parsed from chat text.
#[derive(Debug, Clone, PartialEq)]
pub enum BotCommand {
    // -- Mode commands --
    SetMode(BehaviorMode),
    /// Bare `co tank` — full-replace the Combat strategy slot with this flag.
    SetCombatStrategies(StrategyFlags),
    /// Additive/subtractive strategy toggles for one `BotStateKind` slot.
    /// `nc +rtsc,-rpg bg` → `NonCombat`; `co +aoe` → `Combat`;
    /// `de +ghost` → `Dead`; `react +flee` → `Reaction`. `~` toggles.
    ApplyStrategies {
        state: BotStateKind,
        add: StrategyFlags,
        remove: StrategyFlags,
        toggle: StrategyFlags,
        query: bool,
    },
    /// `reset strats` — every strategy slot back to the default loadout.
    /// upstream: `ResetStratsAction` ("Strategies reset to defaults").
    ResetStrategies,
    /// `reset ai` — settings and strategies back to defaults, and the current behaviour dropped.
    /// upstream: `ResetAiAction` (`ResetValues` + `ResetStrategies`, "AI was reset to defaults").
    ResetAi,
    /// `reset` — drop what the bot is doing right now (targets, the travel job, the command
    /// intention, movement) and keep its settings. upstream: `ResetAction` → `PlayerbotAI::Reset(true)`.
    ResetBehaviour,
    SetReactivity(Reactivity),
    /// `spec <name>` — switch the bot's spec and rebuild its behavior tree.
    /// Clean replacement for the old 4-command `co +spec / nc +spec / de +spec / react +spec`.
    /// The name is resolved at execution time based on the bot's class, so
    /// ambiguous names like "holy" (priest/paladin) or "protection" (warrior/paladin)
    /// work correctly for any class.
    SetSpec(String),
    /// `strat <+/-/~>flag,?` — unified strategy toggle across all state slots.
    /// Replaces the per-slot `co/nc/de/react +flag` commands. Flags are
    /// automatically routed to the correct slot(s) based on their category.
    ToggleStrategies {
        add: StrategyFlags,
        remove: StrategyFlags,
        toggle: StrategyFlags,
        query: bool,
    },
    /// Query all strategies across all slots.
    QueryAllStrategies,

    // -- Targeting --
    Focus(Option<UnitHandle>),
    Attack(Option<UnitHandle>),
    /// `pull` — walk into range of the commander's target (or the bot's tank mark / own target) and
    /// pull it with the class pull action, then hold there for it. Needs the `pull` strategy. With
    /// the `pull back` strategy every pull walks back to where the bot stood once the mob comes.
    Pull(Option<UnitHandle>),
    /// `pull back` / `pullback` — the same pull, and this one walks back to where the bot stood
    /// once the mob is coming, whatever the `pull back` strategy says.
    PullBack(Option<UnitHandle>),
    /// Attack the unit marked with a raid target icon (1 = star … 8 = skull).
    AttackRti(u8),
    /// Pull (open combat on) the unit marked with a raid target icon.
    PullRti(u8),
    /// Apply crowd-control to the unit marked with a raid target icon.
    /// Which spell is used depends on the bot's class (polymorph, sap,
    /// fear, banish, hibernate, freezing trap, entangling roots…).
    CcRti(u8),
    /// Place a raid target icon (1 = star … 8 = skull) on the commander's current target (else the
    /// bot's own), broadcasting `MSG_RAID_TARGET_UPDATE` to the group. The "mark" primitive — a
    /// tank/leader marking a mob for kill order; the FSM/coordinator layer reuses the same
    /// `group_set_target_icon` plumbing when it marks assigned targets.
    MarkTarget(u8),

    // -- Spell control --
    BlacklistSpell(SpellId),
    UnblacklistSpell(SpellId),

    // -- Movement --
    GoTo(f32, f32, f32),
    Guard,
    ComeToMe,
    // -- RTSC (Real-Time Strategy Control) --
    // Uses spell 30758 cast on ground to communicate positions.
    // The addon/player casts the spell, bot intercepts the target location.
    /// Select/deselect this bot for RTSC control.
    RtscSelect,
    RtscCancel,
    RtscToggle,
    /// Move to the next spell-target position (with formation offset).
    RtscMove,
    /// Move to position exactly (no formation offset).
    RtscMoveExact,
    /// Save a named waypoint at the bot's current position.
    RtscSaveHere(String),
    /// Save the next spell-target position as a named waypoint.
    RtscSave(String),
    /// Delete a saved waypoint.
    RtscUnsave(String),
    /// Move to a saved waypoint by name.
    RtscGo(String),
    /// List saved waypoints.
    RtscShow,
    /// Position received from spell 30758 cast on ground.
    RtscSpellPosition(f32, f32, f32),
    /// `rtsc reset` — unlearn Aedm and clear all RTSC state for this bot.
    RtscReset,
    /// `rtsc last` — move to the last observed Aedm cast position.
    RtscLast,
    /// `rtsc jump` — two-stage jump recording. First call records the
    /// `jump` slot, second call records `jump point`. Cancel with
    /// `rtsc jump reset`.
    RtscJump,
    /// `rtsc jump reset` — clear both jump slots and disable the
    /// `rtsc jump` strategy.
    RtscJumpReset,
    /// `rtsc file save <file> [name_glob] [bot_glob]` — serialize saved
    /// locations for this bot (or matching bots in the group) to a log
    /// file under the server `LogsDir`. `name_glob == "*"` matches all
    /// saved locations. When `bot_glob` is `None` `PlayerBots` restricts the
    /// export to this bot only.
    RtscFileSave {
        file: String,
        name_glob: String,
        bot_glob: Option<String>,
    },
    /// `rtsc file load <file> [name_glob] [bot_glob]` — reload saved
    /// locations from a log file. Same glob semantics as `file save`.
    RtscFileLoad {
        file: String,
        name_glob: String,
        bot_glob: Option<String>,
    },

    // -- Economy --
    Repair,
    /// `maintenance` — Silvermoon: repair everything and fill the ammo back up, free, on the spot.
    Maintenance,
    /// `vendor` / `s gray` — sell the grey items in the bags at the nearest vendor.
    Vendor,
    /// `s` / `s *` / `sell *` / `sell all` — sell everything the bot can spare at the nearest vendor.
    SellAll,
    /// `s <itemlink>` — sell a specific item by name/link.
    SellItemByName(String),
    /// `bank <itemlink>` — deposit item to bank.
    BankDepositItem(String),
    /// `bank -<itemlink>` — withdraw item from bank.
    BankWithdrawItem(String),

    // -- Healing --
    SetHealThreshold(f32),

    // -- Information --
    Status,
    ListSettings,
    /// Reply with current position (map, x, y, z) and zone area.
    Where,
    /// `why` — reply with the bot's plain-language "why" line: what it is doing and what holds it
    /// back (design D32).
    Why,
    /// Reply with a short list of supported top-level commands.
    Help,
    /// Simple acknowledgement reply ("ready").
    Ready,

    // -- Utility --
    /// `reset values` — settings back to defaults, keeping the strategy loadout and kit.
    /// upstream: `ResetValuesAction` ("Settings reset to defaults").
    Reset,
    Mount,
    Resurrect,

    // -- Panic / aliases --
    /// Flee current threat for N seconds. The reactive flee subtree picks
    /// a safe position and runs there.
    Flee,
    /// Clear follow/guard/focus overrides and resume normal AI (mode stays).
    Free,
    /// Party-summon / meeting-stone summon (handled by world behavior module).
    Summon,
    /// Cast a named spell once (parsed via `data::spells` lookup).
    CastOne {
        spell: SpellId,
        on_self: bool,
    },
    /// Cast a spell by name — deferred resolution via FFI at execution time.
    /// Used when the hardcoded spell table doesn't have the name.
    CastByName {
        name: String,
        on_self: bool,
    },
    /// Set follower formation style.
    SetFormation(crate::bot::settings::FollowFormation),

    /// Travel to a named location from `data::named_locations`.
    /// Writes the destination to the blackboard; the travel subtree consumes it.
    TravelTo(&'static crate::data::named_locations::NamedLocation),

    // -- Tunables --
    /// `range <N>` — override follow distance (legacy single-number form).
    SetRange(f32),
    /// `range <qualifier> <N>` — set a specific range value (`PlayerBots` range subcommands).
    SetRangeQualified {
        qualifier: String,
        value: f32,
    },
    /// `range ?` — query all range values.
    QueryRange,

    /// `all +strat,-strat` — apply strategies to ALL four state engines.
    ApplyStrategiesAll {
        add: StrategyFlags,
        remove: StrategyFlags,
    },

    /// `stop` — stop current action / go passive briefly.
    Stop,
    /// `u <name>` — use an item by name. Resolved via FFI at execution time.
    UseItemByName(String),
    /// `e <name>` / `equip <name>` — equip an item by name. Resolved via FFI.
    EquipItemByName(String),
    /// `stance <N>` — warrior stance (1/2/3, warrior-only).
    SetStance(u8),
    /// `stance near|behind|tank|turnback` — positioning stance.
    /// Toggles BEHIND/CLOSE strategy flags per the Mangosbot addon toolbar.
    SetPositionStance(PositionStance),
    /// `max dps` — DPS combat order + aggressive reactivity shortcut.
    MaxDps,
    /// `save mana` toggle.
    ToggleSaveMana,
    /// `save mana on|off` — explicit set (Mangosbot addon sends both forms).
    SetSaveMana(u8),
    /// `self res` toggle.
    ToggleSelfRes,
    /// `cheat <flags>` — dev bitfield.
    SetCheatFlags(u32),
    /// `keep <itemid>` — add to do-not-sell list.
    KeepItem(ItemId),
    /// `unkeep <itemid>` — remove from do-not-sell list.
    UnkeepItem(ItemId),
    /// `chat <channel> on|off` — verbose reply toggle per channel.
    SetChatChannel {
        channel: ChatChannel,
        on: bool,
    },
    /// `verbosity <quiet|normal|high>` — how chatty the bot is: `quiet` speaks only the leader's
    /// critical calls, `normal` adds its tactical calls (marks, crowd control), `high` adds the
    /// bot's own role/slot self-announce.
    /// `Some(level)` sets it; `None` (`verbosity ?`) queries the current level.
    SetNarrationVerbosity(Option<crate::bot::settings::NarrationVerbosity>),
    /// `rti <icon>` — set the bot's preferred raid-target-icon focus.
    /// `rti clear` sends `None`.
    SetPreferredRti(Option<u8>),
    /// `rti cc <icon>` — set the bot's preferred raid-target-icon for CC.
    /// `rti cc none` / `rti cc clear` sends `None`. Used by the CC subtree
    /// to decide which marked mob to sheep/sap/banish/etc.
    SetPreferredCcRti(Option<u8>),
    /// `emote <id>` — play an emote.
    Emote(u32),
    /// `debug` / `cdebug` — diagnostic dump reply.
    Debug,
    /// `los` — whisper whether the bot has line of sight to current target.
    CheckLos,
    /// `quests` / `q` — whisper quest log summary.
    ListQuests,
    /// `talents` — whisper free talent points / spec info.
    ListTalents,
    /// `spells` — whisper known spell count.
    ListSpells,
    /// `inventory` / `bags` / `count` — whisper bag contents as item links. (`inv` is the
    /// get-a-group "invite me", design D26.)
    ListInventory,
    /// `e ?` — whisper equipped items as item links.
    ListEquipment,
    /// `bank ?` — whisper bank items as item links.
    ListBankItems,
    /// `mail ?` — whisper mail items as item links.
    ListMailItems,
    /// `release` — release spirit / use spirit healer if dead.
    ReleaseSpirit,
    /// `revive` — accept a pending resurrection.
    AcceptRevive,
    /// `jump` — make the bot jump in place.
    Jump,
    /// `hearth` / `home` — use a hearthstone.
    UseHearth,
    /// `rep` / `reputation` — whisper reputation standings.
    ListReputation,
    /// `skill` / `skills` — whisper learned skills.
    ListSkills,
    /// `accept` — accept all quests from the bot's currently targeted NPC.
    QuestAccept,
    /// `drop <quest_id>` — abandon an in-progress quest.
    QuestDrop(u32),
    /// `mail` — whisper inbox summary.
    MailSummary,
    /// `mail take` — take all money and items from the inbox (needs a
    /// nearby mailbox).
    MailTakeAll,
    /// `mail take <N>` — take items from a specific mail by index.
    MailTakeIndex(u32),
    /// `guild leave` — leave the bot's current guild.
    GuildLeave,
    /// `leave` — leave the bot's current group/raid (`PlayerBots` `LeaveGroupAction`).
    LeaveGroup,

    // -- Class preferences --
    /// `poison mh <kind>` / `poison oh <kind>` — set rogue weapon poison.
    /// `kind = None` clears the slot (chat form: `poison mh none`).
    /// Silently ignored if the bot is not a rogue.
    SetPoison {
        hand: WeaponHand,
        kind: Option<PoisonKind>,
    },
    /// Reply with the current rogue poison loadout.
    ShowPoisons,
    /// `totem <slot> <role>` — set shaman totem role for a school slot.
    /// `role = None` clears the slot. Silently ignored on non-shamans or
    /// if the role doesn't match the slot's school.
    SetTotem {
        slot: TotemSlot,
        role: Option<TotemRole>,
    },
    /// Reply with the current shaman totem loadout.
    ShowTotems,

    /// `imbue mh flametongue` / `imbue oh windfury` — set shaman weapon
    /// imbue for a hand. `None` clears the slot. Silently ignored on
    /// non-shamans.
    SetShamanImbue {
        hand: WeaponHand,
        imbue: Option<ShamanImbue>,
    },
    /// Reply with the current shaman weapon-imbue loadout.
    ShowShamanImbues,

    /// `aura devotion` / `aura none` — set paladin self-aura. Silently
    /// ignored on non-paladins.
    SetPaladinAura(Option<PaladinAura>),
    /// `blessing might` / `blessing none` — set paladin blessing target.
    SetPaladinBlessing(Option<PaladinBlessing>),
    /// `blessing greater on|off` — toggle Greater-blessing preference.
    SetPaladinGreaterBlessing(bool),
    /// Reply with the current paladin aura / blessing loadout.
    ShowPaladinPrefs,

    /// `aspect hawk` / `aspect none` — set hunter default aspect.
    SetHunterAspect(Option<HunterAspect>),
    /// `trap freezing` / `trap none` — set hunter default trap.
    SetHunterTrap(Option<HunterTrap>),
    /// `sting serpent` / `sting none` — set hunter default sting.
    SetHunterSting(Option<HunterSting>),
    /// Reply with the current hunter aspect / trap / sting loadout.
    ShowHunterPrefs,

    /// `curse agony` / `curse none` — set warlock default curse.
    SetWarlockCurse(Option<WarlockCurse>),
    /// `pet imp` / `pet none` — set warlock preferred demon.
    SetWarlockPet(Option<WarlockPet>),
    /// Reply with the current warlock prefs (curse + pet).
    ShowWarlockPrefs,

    /// `forcestance berserker` / `forcestance none` — lock warrior into
    /// a stance regardless of rotation.
    SetWarriorForcedStance(Option<WarriorStance>),
    /// Reply with the current warrior forced-stance setting.
    ShowWarriorPrefs,

    /// `suppression auto|forbid|force` — BWL suppression-room disarm
    /// duty (rogue-only in `Auto`).
    SetSuppressionDuty(crate::bot::encounter_prefs::DutyMode),
    /// `douse auto|forbid|force` — MC rune-dousing duty (quintessence
    /// carrier in `Auto`).
    SetDouseDuty(crate::bot::encounter_prefs::DutyMode),
    /// Reply with the current `encounter_prefs`.
    ShowEncounterPrefs,

    // -- Personality (BDI) --
    /// `personality <dimension> <value>` — set a BDI personality weight.
    SetPersonality {
        dimension: String,
        value: f32,
    },
    /// `personality ?` — whisper current personality weights.
    ShowPersonality,

    // -- Loot policy (Mangosbot `ll` command) --
    /// Toggle (`ll ~equip`), set (`ll +equip`), or clear (`ll -equip`) one
    /// or more loot-policy categories. The dispatcher applies XORs before
    /// sets/clears so `ll ~equip+quest` ends up symmetrically toggling both.
    ApplyLootPolicy {
        add: crate::bot::settings::LootPolicy,
        remove: crate::bot::settings::LootPolicy,
        toggle: crate::bot::settings::LootPolicy,
    },

    // -- Query commands (whisper current value, do not mutate state) --
    /// `formation ?` — whisper current formation name.
    QueryFormation,
    /// `stance ?` — whisper current warrior stance.
    QueryStance,
    /// `nc ?` / `co ?` / `de ?` / `react ?` — whisper the strategy list for one
    /// of the four per-state engines. The state kind selects which
    /// slot to report and which Mangosbot-compatible reply prefix to
    /// use. See [`BotStateKind::reply_prefix`].
    QueryStrategies(BotStateKind),
    /// `react ?` (no signed args) — whisper current reactivity level.
    /// Distinct from `QueryStrategies(Reaction)` because the `react`
    /// command is overloaded: plain `react passive|defensive|aggressive`
    /// sets a stance, while `react +flee,?` toggles strategy names
    /// in the Reaction slot.
    QueryReactivity,
    /// `rti ?` — whisper current preferred raid target icon.
    QueryRti,
    /// `rti cc ?` — whisper current preferred CC raid target icon.
    QueryCcRti,
    /// `save mana ?` — whisper current save-mana toggle state.
    QuerySaveMana,
    /// `ll ?` — whisper current loot policy.
    QueryLootPolicy,

    // -- PlayerBots parity commands --
    SetWaitForAttack(u32),
    /// `order assist <name>` / `order protect <name>` / `order clear` / `order ?` — the raw
    /// arguments. upstream: `CombatOrderTargetAction`.
    CombatOrder(String),
    /// `spell <name>` — link the named spell back. upstream: `TellSpellAction`.
    TellSpell(String),
    /// `avoid creature [?|reset|<id|name|-id>,…]` — show, clear or edit the creatures the
    /// `avoid specific creatures` strategy steps away from. upstream: `AvoidCreatureListAction`.
    AvoidCreature(String),
    /// `buff` — list the buff consumables the bot carries and is not wearing yet, by kind.
    /// upstream: `BuffAction`.
    ListBuffItems,
    /// `resist <fire|frost|nature|shadow|none|?>` — a standing resistance order (class resistance
    /// spell + resist outfit). upstream: `ResistAction`.
    Resist(String),
    /// `survey` — list the nearest lootable object of each kind in sight as `found` links.
    /// upstream: `SurveyAction`.
    Survey,
    /// `find <object>` — go beside a lootable object and wait there. upstream: `FindObjectAction`.
    FindObject(String),
    /// `get <object>` — loot a lootable object and come back. upstream: `GetObjectAction`.
    GetObject(String),
    /// `pull capability` / `pull readiness` — whether the bot can pull at all, or pull the
    /// speaker's target now. upstream: `PullCheckAction`.
    PullCheck {
        readiness: bool,
    },
    /// `collect …` — what the bot loots and gathers. `clear` turns it all off; otherwise the loot
    /// categories and strategies are added. upstream: `CollectAction`.
    Collect {
        clear: bool,
        loot: crate::bot::settings::LootPolicy,
        flags: StrategyFlags,
        skin: bool,
        distance: Option<f32>,
    },
    TankAttack,
    Loot,
    DestroyItem(String),
    SkipSpell(String),
    LootRoll(String),
    GiveLeader,
    /// `invite [name]` / `inv` / `invite me` — the bot invites the named player, or the speaker
    /// when no (resolvable) name is given. upstream: `InviteToGroupAction::Execute`.
    InvitePlayer(String),
    /// `join` — the bot joins the speaker's group (leaving its own first, unless it serves a human
    /// master). upstream: `JoinGroupAction::Execute`.
    Join,
    /// `need tank` / `need healer` / `need dps [for <dungeon>]` — the get-a-group phrase (design
    /// D26): a bot of that role joins the speaker's group, `lfg`'s gates applied; `dungeon` names
    /// where the group is going (the meet-up target).
    NeedRole {
        /// The LFG role bit wanted (`ROLE_TANK` / `ROLE_HEALER` / `ROLE_DAMAGE`).
        role: u8,
        /// The dungeon named after `for`, as typed.
        dungeon: Option<String>,
    },
    /// `lead` / `stop leading` / `wait` / `go` — the bot-led dungeon run's words (design §16
    /// D27). The map's dungeon coordinator takes them before the bot hears them; a bot that does
    /// hear one is not in a run it could lead, and says so.
    Lead(LeadCommand),
    Pet(String),
    BuffTarget(String),
    BoostTarget(String),
    ReviveTarget(String),
    FollowTarget(String),
    FocusHeal(String),
    MoveStyle(String),
    Talk,
    Trainer,
    Taxi,
    Craft(String),
    Outfit(String),
    LogLevel(String),
    ShareQuest,
    DoQuest(String),
    Bank,
    /// `ah <price> <item>` / `ah vendor` — post at a nearby auctioneer. upstream: `AhAction`.
    AuctionHouse(String),
    /// `ah bid [price] <item name>` / `ah bid vendor` — buy at a nearby auctioneer. upstream:
    /// `AhBidAction`.
    AhBid(String),
    GuildCommand(String),
    BgFree,
    Flag,
    SendMail(String),
    /// `possible attack targets` — show possible targets.
    PossibleAttackTargets,
    /// `attackers` — show current attackers.
    ShowAttackers,
    /// `b` — buy from vendor (NPC interaction).
    Buy,
    /// `bb` — buyback from vendor.
    Buyback,
    /// `ue <item>` — unequip item by name.
    UnequipItemByName(String),
    /// `t` / `nt` — accept/initiate trade.
    Trade,
    /// `t <itemlink> [count]` — add item to trade window.
    TradeAddItem {
        name: String,
        count: u32,
    },
    /// `quest reward` / `reward` / `r` — choose quest reward.
    QuestReward,
    /// `cs <strategy>` — custom strategy definition.
    CustomStrategy(String),
    /// `wts` — what to sell query.
    WhatToSell,
    /// `teleport` — teleport to location.
    Teleport(String),
    /// `speak <text>` — emote/say text.
    Speak(String),
    /// `faction` — show faction standing.
    ShowFaction,
    /// `set value <key> <val>` — set a config value.
    SetValue(String),
    /// `load ai` / `save ai` / `list ai` — AI profile management.
    AiProfile(String),
    /// `lfg [5|10|20|25|40]` — a bot whose role the speaker's group still lacks joins it.
    /// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/InviteToGroupAction.cpp
    /// `LfgAction::Execute`.
    Lfg(Option<String>),

    /// `preset <name>` — apply a named strategy profile.
    Preset(String),

    /// Internal: a single parse result that carries multiple commands.
    /// Used when a strategy toggle implies a class-pref side-effect (e.g.
    /// `co +poison main deadly` → `ApplyStrategies{POISONS}` + `SetPoison`).
    Batch(Vec<BotCommand>),

    // -- Group coordination --
    /// `set mt` — assign this bot as main tank in `GroupCoordination`.
    SetMainTank,
    /// `set ot` — assign this bot as off-tank in `GroupCoordination`.
    SetOffTank,
    /// `unset mt` / `unset ot` — remove tank assignment.
    UnsetTank,
    /// `assist <target>` — set group-wide main assist target.
    SetMainAssist(Option<UnitHandle>),
    /// `assist <player_name>` — set MA by player name (resolved at apply time).
    SetMainAssistByName(String),

    /// `cc <rti_icon>` — assign this bot to CC the mob marked with `rti_icon`.
    /// `cc <rti_icon> <spell_name>` — CC with a specific spell.
    AssignCc {
        icon: u8,
        spell: Option<SpellId>,
    },
    /// `uncc` / `uncc <rti_icon>` — remove CC assignment.
    UnassignCc(Option<u8>),
    /// `tank <rti_icon>` — assign this bot to tank the mob marked with `rti_icon`.
    /// Multiple icons can be assigned (call multiple times).
    AssignTankTarget(u8),
    /// `untank` / `untank <rti_icon>` — remove tank target assignment.
    UnassignTankTarget(Option<u8>),
    /// `tank ?` — query this bot's tank role and assigned target icons.
    TankQuery,
    /// `cc ?` — query this bot's CC assignments.
    CcQuery,

    // -- Debug sub-commands --
    /// `debug fsm` — show FSM state + `WorldSub`.
    DebugFsm,
    /// `debug claims` — show active claims in the shared `ClaimTable`.
    DebugClaims,
    /// `debug coord` — show `GroupCoordination` (tank order, MA, CC).
    DebugCoord,
    /// `debug bt` — show last BT path.
    DebugBt,

    // -- Addon subscriptions --
    /// `subscribe <category>` — subscribe to state pushes for a category.
    Subscribe(String),
    /// `unsubscribe [category]` — unsubscribe from a category (or all).
    Unsubscribe(Option<String>),

    // -- Unknown --
    Unknown(String),
}

impl BotCommand {
    /// Minimum [`SecurityLevel`] a sender must have for this command to
    /// execute. Mirrors `PlayerBots`' tiered access in
    /// `PlayerBots/playerbot/PlayerbotAI.cpp::HandleCommand`.
    ///
    /// Tiers (low → high):
    /// - `DenyAll`: the verbs anyone may use, whatever their trust — `invite`, `join`, `lfg`,
    ///   `leave`, `where` and the get-a-group phrases (`inv`, `need <role>`); each weighs the
    ///   speaker itself. upstream: `PlayerbotAI::IsAllowedCommand`.
    /// - `Talk`: information queries (status, stats, settings).
    /// - `AllowAll`: everything else — upstream's second `HandleCommand` gate
    ///   (`CheckLevelFor(PLAYERBOT_SECURITY_ALLOW_ALL)`): a GM, the bot's account or a
    ///   groupmate.
    #[must_use]
    // Exhaustive variant -> SecurityLevel mapping; the length is the command
    // set, and a single match keeps the security policy auditable in one place.
    #[expect(clippy::too_many_lines)]
    pub fn required_security(&self) -> SecurityLevel {
        use BotCommand::{
            AcceptRevive, AhBid, AiProfile, ApplyLootPolicy, ApplyStrategies, ApplyStrategiesAll,
            AssignCc, AssignTankTarget, Attack, AttackRti, AuctionHouse, AvoidCreature, Bank,
            BankDepositItem, BankWithdrawItem, Batch, BgFree, BlacklistSpell, BoostTarget,
            BuffTarget, Buy, Buyback, CastByName, CastOne, CcQuery, CcRti, CheckLos, Collect,
            CombatOrder, ComeToMe, Craft, CustomStrategy, Debug, DebugBt, DebugClaims, DebugCoord,
            DebugFsm, DestroyItem, DoQuest, Emote, EquipItemByName, FindObject, Flag, Flee, Focus,
            FocusHeal, FollowTarget, Free, GetObject, GiveLeader, GoTo, Guard, GuildCommand,
            GuildLeave, Help, InvitePlayer, Join, Jump, KeepItem, Lead, LeaveGroup, Lfg,
            ListBankItems, ListBuffItems, ListEquipment, ListInventory, ListMailItems, ListQuests,
            ListReputation, ListSettings, ListSkills, ListSpells, ListTalents, LogLevel, Loot,
            LootRoll, MailSummary, MailTakeAll, MailTakeIndex, Maintenance, MarkTarget, MaxDps,
            Mount, MoveStyle, NeedRole, Outfit, Pet, PossibleAttackTargets, Preset, Pull, PullBack,
            PullCheck, PullRti, QueryAllStrategies, QueryCcRti, QueryFormation, QueryLootPolicy,
            QueryRange, QueryReactivity, QueryRti, QuerySaveMana, QueryStance, QueryStrategies,
            QuestAccept, QuestDrop, QuestReward, Ready, ReleaseSpirit, Repair, Reset, ResetAi,
            ResetBehaviour, ResetStrategies, Resist, Resurrect, ReviveTarget, RtscCancel,
            RtscFileLoad, RtscFileSave, RtscGo, RtscJump, RtscJumpReset, RtscLast, RtscMove,
            RtscMoveExact, RtscReset, RtscSave, RtscSaveHere, RtscSelect, RtscShow,
            RtscSpellPosition, RtscToggle, RtscUnsave, SellAll, SellItemByName, SendMail,
            SetChatChannel, SetCheatFlags, SetCombatStrategies, SetDouseDuty, SetFormation,
            SetHealThreshold, SetHunterAspect, SetHunterSting, SetHunterTrap, SetMainAssist,
            SetMainAssistByName, SetMainTank, SetMode, SetNarrationVerbosity, SetOffTank,
            SetPaladinAura, SetPaladinBlessing, SetPaladinGreaterBlessing, SetPersonality,
            SetPoison, SetPositionStance, SetPreferredCcRti, SetPreferredRti, SetRange,
            SetRangeQualified, SetReactivity, SetSaveMana, SetShamanImbue, SetSpec, SetStance,
            SetSuppressionDuty, SetTotem, SetValue, SetWaitForAttack, SetWarlockCurse,
            SetWarlockPet, SetWarriorForcedStance, ShareQuest, ShowAttackers, ShowEncounterPrefs,
            ShowFaction, ShowHunterPrefs, ShowPaladinPrefs, ShowPersonality, ShowPoisons,
            ShowShamanImbues, ShowTotems, ShowWarlockPrefs, ShowWarriorPrefs, SkipSpell, Speak,
            Status, Stop, Subscribe, Summon, Survey, Talk, TankAttack, TankQuery, Taxi, Teleport,
            TellSpell, ToggleSaveMana, ToggleSelfRes, ToggleStrategies, Trade, TradeAddItem,
            Trainer, TravelTo, UnassignCc, UnassignTankTarget, UnblacklistSpell, UnequipItemByName,
            UnkeepItem, Unknown, UnsetTank, Unsubscribe, UseHearth, UseItemByName, Vendor,
            WhatToSell, Where, Why,
        };
        match self {
            // The unsecured verbs: each action weighs the speaker itself. upstream:
            // `PlayerbotAI::IsAllowedCommand` (`invite`, `join`, `lfg`, `where`).
            InvitePlayer(_) | Join | NeedRole { .. } | Lfg(_) | Where => {
                SecurityLevel::DenyAll
            }

            // Information queries — anyone who can talk to the bot.
            Status | ListSettings | Why | Help | Ready | Unknown(_) | Debug | CheckLos
            | ListQuests | ListTalents | ListSpells | ListInventory | ListEquipment
            | ListBankItems | ListMailItems
            | ListReputation | ListSkills
            | MailSummary
            // Addon probes — must be readable by anyone who can whisper.
            | QueryFormation | QueryStance | QueryStrategies(_)
            | QueryReactivity | QueryRti | QueryCcRti | QuerySaveMana | QueryLootPolicy
            | DebugFsm | DebugClaims | DebugCoord | DebugBt
            | TankQuery | CcQuery
            | TellSpell(_) | PullCheck { .. }
            | Subscribe(_) | Unsubscribe(_) => SecurityLevel::Talk,

            // Everything else — a GM, the bot's account or a groupmate (destructive / account-level
            // ops included, and `leave`: see `security::is_unsecured_command`).
            LeaveGroup
            | Reset
            | ResetAi
            | ResetBehaviour
            | ResetStrategies
            | BlacklistSpell(_)
            | UnblacklistSpell(_)
            | SetCheatFlags(_)
            | GuildLeave
            | SetMode(_)
            | SetCombatStrategies(_)
            | ApplyStrategies { .. }
            | SetReactivity(_)
            | SetSpec(_)
            | ToggleStrategies { .. }
            | QueryAllStrategies
            | Focus(_)
            | Attack(_)
            | Pull(_)
            | PullBack(_)
            | AttackRti(_)
            | PullRti(_)
            | CcRti(_)
            | MarkTarget(_)
            | GoTo(_, _, _)
            | Guard
            | ComeToMe
            | RtscSelect
            | RtscCancel
            | RtscToggle
            | RtscMove
            | RtscMoveExact
            | RtscSaveHere(_)
            | RtscSave(_)
            | RtscUnsave(_)
            | RtscGo(_)
            | RtscShow
            | RtscSpellPosition(_, _, _)
            | RtscReset
            | RtscLast
            | RtscJump
            | RtscJumpReset
            | RtscFileSave { .. }
            | RtscFileLoad { .. }
            | Repair
            | Maintenance
            | Vendor
            | SetHealThreshold(_)
            | Mount
            | Resurrect
            | Flee
            | Free
            | Summon
            | CastOne { .. }
            | CastByName { .. }
            | UseItemByName(_)
            | EquipItemByName(_)
            | SetFormation(_)
            | TravelTo(_)
            | SetRange(_)
            | SetRangeQualified { .. }
            | QueryRange
            | ApplyStrategiesAll { .. }
            | Stop
            | Lead(_)
            | SetStance(_)
            | SetPositionStance(_)
            | MaxDps
            | ToggleSaveMana
            | SetSaveMana(_)
            | ToggleSelfRes
            | KeepItem(_)
            | UnkeepItem(_)
            | SetChatChannel { .. }
            | SetNarrationVerbosity(_)
            | SetPreferredRti(_)
            | SetPreferredCcRti(_)
            | Emote(_)
            | ReleaseSpirit
            | AcceptRevive
            | Jump
            | UseHearth
            | QuestAccept
            | QuestDrop(_)
            | MailTakeAll
            | MailTakeIndex(_)
            | SetPoison { .. }
            | ShowPoisons
            | SetTotem { .. }
            | ShowTotems
            | SetShamanImbue { .. }
            | ShowShamanImbues
            | SetPaladinAura(_)
            | SetPaladinBlessing(_)
            | SetPaladinGreaterBlessing(_)
            | ShowPaladinPrefs
            | SetHunterAspect(_)
            | SetHunterTrap(_)
            | SetHunterSting(_)
            | ShowHunterPrefs
            | SetWarlockCurse(_)
            | SetWarlockPet(_)
            | ShowWarlockPrefs
            | SetWarriorForcedStance(_)
            | ShowWarriorPrefs
            | SetSuppressionDuty(_)
            | SetDouseDuty(_)
            | ShowEncounterPrefs
            | SetPersonality { .. }
            | ShowPersonality
            | ApplyLootPolicy { .. }
            | SetWaitForAttack(_)
            | TankAttack
            | Loot
            | DestroyItem(_)
            | SkipSpell(_)
            | LootRoll(_)
            | GiveLeader
            | Pet(_)
            | BuffTarget(_)
            | BoostTarget(_)
            | ReviveTarget(_)
            | FollowTarget(_)
            | FocusHeal(_)
            | MoveStyle(_)
            | Talk
            | Trainer
            | Taxi
            | Craft(_)
            | Outfit(_)
            | LogLevel(_)
            | ShareQuest
            | DoQuest(_)
            | Bank
            | BankDepositItem(_)
            | BankWithdrawItem(_)
            | SellAll
            | SellItemByName(_)
            | AuctionHouse(_)
            | AhBid(_)
            | GuildCommand(_)
            | BgFree
            | Flag
            | SendMail(_)
            | PossibleAttackTargets
            | ShowAttackers
            | Buy
            | Buyback
            | UnequipItemByName(_)
            | Trade
            | TradeAddItem { .. }
            | QuestReward
            | CustomStrategy(_)
            | WhatToSell
            | Teleport(_)
            | Speak(_)
            | ShowFaction
            | SetValue(_)
            | AiProfile(_)
            | SetMainTank
            | SetOffTank
            | UnsetTank
            | SetMainAssist(_)
            | SetMainAssistByName(_)
            | AssignCc { .. }
            | UnassignCc(_)
            | AssignTankTarget(_)
            | UnassignTankTarget(_)
            | Preset(_)
            | Collect { .. }
            | AvoidCreature(_)
            | ListBuffItems
            | Resist(_)
            | Survey
            | FindObject(_)
            | GetObject(_)
            | CombatOrder(_)
            | Batch(_) => SecurityLevel::AllowAll,
        }
    }
}

/// Chat-command security tier, as [`security::level_for`] grants it to a sender. Mirrors
/// `PlayerBots`' `PlayerbotSecurityLevel` (`DENY_ALL < TALK < GUILD < INVITE < ALLOW_ALL`).
///
/// Each [`BotCommand`] declares a minimum [`SecurityLevel`] (see
/// [`BotCommand::required_security`]); the dispatcher drops commands whose
/// sender tier is below that.
/// upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotSecurity.h `PlayerbotSecurityLevel`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SecurityLevel {
    /// Nothing at all (an enemy). upstream: `PLAYERBOT_SECURITY_DENY_ALL`.
    DenyAll = 0,
    /// Talk only. upstream: `PLAYERBOT_SECURITY_TALK`.
    Talk = 1,
    /// Guild business, not a group invite. upstream: `PLAYERBOT_SECURITY_GUILD`.
    Guild = 2,
    /// May invite the bot. upstream: `PLAYERBOT_SECURITY_INVITE`.
    Invite = 3,
    /// May drive the bot. upstream: `PLAYERBOT_SECURITY_ALLOW_ALL`.
    AllowAll = 4,
}

/// The incoming chat channel and language a command arrived on.
///
/// The addons (Mangosbot UI, `RaidControl`) send commands via five channels:
/// WHISPER (`SendChatMessage(cmd, "WHISPER", …)` or the spoofed
/// `BOT\t`-prefixed whisper), PARTY, RAID, GUILD, and as `CHAT_MSG_ADDON` on
/// `LANG_ADDON` (via `SendAddonMessage("BOT", …)`). Replies need to go back on
/// the matching channel: debug / `#a ` queries reply on `CHAT_MSG_ADDON` /
/// `LANG_ADDON`, everything else whispers the sender.
///
/// Values mirror `CMaNGOS` `ChatMsg` and `Language` — we keep them as raw
/// `u32` on the Rust side so we don't couple to a core enum we don't own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatOrigin {
    /// `CMaNGOS` `ChatMsg` value (`CHAT_MSG_WHISPER` = 0x06, `CHAT_MSG_SAY` = 0x01,
    /// `CHAT_MSG_PARTY` = 0x02, `CHAT_MSG_RAID` = 0x03, `CHAT_MSG_GUILD` = 0x04,
    /// `CHAT_MSG_YELL` = 0x05, `CHAT_MSG_CHANNEL` = 0x11, …).
    pub chat_type: u32,
    /// `CMaNGOS` `Language` value. `LANG_ADDON` = `0xFFFFFFFF` (-1 as i32).
    pub lang: u32,
}

/// `CMaNGOS` `LANG_ADDON` sentinel, used by addon-channel payloads.
///
/// `0xFFFFFFFF` — verified against `classic/src/game/Globals/SharedDefines.h`
/// (`LANG_ADDON = 0xFFFFFFFF`) and the 1.12 wire `Language::Addon` (`0xFFFFFFFF`).
/// This MUST match `Language::Addon`'s int value: a real addon-channel command
/// arrives with `lang == 0xFFFFFFFF` on the wire, and [`ChatOrigin::is_addon`]
/// compares against this constant to route replies back on the addon channel.
pub const LANG_ADDON: u32 = 0xFFFF_FFFF;

/// The farthest a bot may be told to loot. upstream: `AiPlayerbot.LootDistanceMax` (default 50).
pub const MAX_LOOT_RANGE: f32 = 50.0;

impl ChatOrigin {
    #[must_use]
    pub fn new(chat_type: u32, lang: u32) -> Self {
        Self { chat_type, lang }
    }

    /// Sentinel for commands injected internally (RTSC spell position,
    /// tests) that never came from a real chat packet.
    pub const INTERNAL: Self = Self {
        chat_type: 0,
        lang: 0,
    };

    /// True iff the command arrived on an addon channel — either as
    /// `CHAT_MSG_ADDON` or any chat channel with `LANG_ADDON`. Replies must
    /// go back via `CHAT_MSG_ADDON` / `LANG_ADDON` so the Mangosbot UI parses
    /// them instead of the player seeing a whisper.
    #[must_use]
    pub fn is_addon(&self) -> bool {
        self.lang == LANG_ADDON
    }
}

/// A command queued for execution, tagged with its sender and trust level.
///
/// `sender` is the `ObjectGuid` of the player who issued the chat, or
/// `None` for internal/system-injected commands (RTSC spell positions,
/// tests). `security` is the tier that C++-side `PlayerbotRust::
/// ComputeSenderSecurity` granted the sender. The dispatcher compares it
/// to each command's `required_security` and drops commands that don't
/// meet the bar. `origin` records the chat channel + language the command
/// arrived on so replies can be routed back on the same channel.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingCommand {
    pub sender: Option<u64>,
    pub security: SecurityLevel,
    pub origin: ChatOrigin,
    pub command: BotCommand,
    /// Target selectors from the new protocol (`@warrior`, `@group1`, etc.).
    /// Empty means "directly addressed to this bot" (no filtering needed).
    /// Evaluated in `process_commands` against the bot's class/role/spec/group.
    pub selectors: Vec<protocol::TargetSelector>,
    /// The line the sender is told when an action that weighs them itself turns them down (`join`'s
    /// accept), from their trust tier — `None` with full trust. upstream: the `CheckLevelFor`
    /// message for the sender.
    pub refusal: Option<String>,
}

impl PendingCommand {
    /// Derive the `Transport` this command arrived on.
    #[must_use]
    pub fn transport(&self) -> protocol::Transport {
        protocol::Transport::from_chat_origin(&self.origin)
    }

    /// True if this command arrived on the addon channel.
    #[must_use]
    pub fn is_addon(&self) -> bool {
        self.origin.is_addon()
    }

    /// Internal/system command — always allowed, no whisper reply possible.
    #[must_use]
    pub fn internal(command: BotCommand) -> Self {
        Self {
            sender: None,
            security: SecurityLevel::AllowAll,
            origin: ChatOrigin::INTERNAL,
            command,
            selectors: Vec::new(),
            refusal: None,
        }
    }

    /// Command from a specific player with a trust tier.
    #[must_use]
    pub fn external(
        sender: u64,
        security: SecurityLevel,
        origin: ChatOrigin,
        command: BotCommand,
    ) -> Self {
        Self {
            sender: Some(sender),
            security,
            origin,
            command,
            selectors: Vec::new(),
            refusal: None,
        }
    }

    /// The same command, carrying the line its sender is told when an action that weighs them
    /// turns them down.
    #[must_use]
    pub fn with_refusal(mut self, refusal: Option<String>) -> Self {
        self.refusal = refusal;
        self
    }

    /// Command with target selectors (from the new dual-command API).
    #[must_use]
    pub fn with_selectors(
        sender: u64,
        security: SecurityLevel,
        origin: ChatOrigin,
        command: BotCommand,
        selectors: Vec<protocol::TargetSelector>,
    ) -> Self {
        Self {
            sender: Some(sender),
            security,
            origin,
            command,
            selectors,
            refusal: None,
        }
    }
}

/// Request a pull of `unit`: validate it, remember where the bot stands (the spot a returning pull
/// walks back to), and hand the bot the pull record `Bt::Pull` makes — walk into range, fire the
/// class pull action, hold or come back. It does NOT attack: a bot with no way to pull refuses.
/// `return_after` makes this pull walk back (`pull back`). The single entry for `pull`, `pull back`,
/// `pull rti` and the dungeon coordinator's paced pull (design D14).
///
/// Refuses, with upstream's reply line, a target beyond three react distances, one that cannot be
/// attacked, or a bot that cannot make its class pull action. upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/actions/PullActions.cpp
/// `PullRequestAction::Execute`.
pub(crate) fn begin_pull<W: World + 'static>(
    bot: &mut BotState<W>,
    unit: UnitHandle,
    return_after: bool,
) -> Result<(), String> {
    use crate::combat::pull::{
        MAX_PULL_REACT_DISTANCES, PullState, can_do_pull_action, pull_action,
    };
    use crate::engine::blackboard::Key;
    let max_distance = crate::config::get().react_distance * MAX_PULL_REACT_DISTANCES;
    if bot.interface.unit_distance(unit) > max_distance {
        return Err("The target is too far away".to_owned());
    }
    if !bot.interface.unit_is_alive(unit) || !bot.interface.can_attack(unit) {
        return Err("The target can't be pulled".to_owned());
    }
    let action = pull_action(&bot.interface, bot.class, &bot.settings.strategies);
    if !can_do_pull_action(&bot.interface, &action) {
        return Err(format!("Can't perform pull action '{}'", action.name));
    }
    let here = bot.interface.unit_position(bot.handle);
    let mut pull = PullState::new(
        unit,
        return_after,
        (here.x, here.y, here.z),
        bot.server_time_ms,
    );
    // A new pull over one in progress keeps the pet stance the first one saved (the pet is passive
    // by now — saving it again would lose the real stance).
    if let Some(previous) = bot.blackboard.pull.filter(|p| p.started) {
        pull.started = true;
        pull.pet_react = previous.pet_react;
    }
    bot.blackboard.pull = Some(pull);
    bot.blackboard.clear(Key::PullAbandoned);
    bot.settings.focus_target = Some(unit);
    // The order owns the bot's focus until the pulled mob is dead (`policy::command_owns_focus`).
    bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
        desire: crate::bdi::desires::DesireKind::PullMobs,
        target: Some(unit),
    });
    bot.bdi.intention_changed = true;
    Ok(())
}

/// Whether the bot has no pull action it could make at all (`can_do_pull_action` fails: a warrior,
/// rogue or caster with no ranged weapon, a class pull spell not learned).
/// upstream: `PullRequestAction::Execute`'s `CanDoPullAction` refusal.
pub(crate) fn pull_action_unavailable<W: World + 'static>(bot: &BotState<W>) -> bool {
    use crate::combat::pull::{can_do_pull_action, pull_action};
    let action = pull_action(&bot.interface, bot.class, &bot.settings.strategies);
    !can_do_pull_action(&bot.interface, &action)
}

/// The coordinator's paced pull made by a bot with no pull action: it engages `unit` itself — the
/// same order an `attack` gives (the swing opens it, the combat pipeline walks it in) — when the
/// mob is alive and attackable. This is this server's own fallback for its led runs (design §16
/// D27); upstream's pull simply refuses here.
pub(crate) fn body_pull<W: World + 'static>(bot: &mut BotState<W>, unit: UnitHandle) {
    if !bot.interface.unit_is_alive(unit) || !bot.interface.can_attack(unit) {
        return;
    }
    crate::combat::pull::end_pull(&mut bot.interface, &mut bot.blackboard);
    bot.interface.attack(unit);
    bot.settings.focus_target = Some(unit);
    bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
        desire: crate::bdi::desires::DesireKind::KillTarget,
        target: Some(unit),
    });
    bot.bdi.intention_changed = true;
}

/// `order …`. upstream: `CombatOrderTargetAction::Execute`.
/// `avoid creature …`: the reply lines for showing, clearing or editing the avoid list. A creature
/// is named by its entry id, a `|Hcreature:` link, or the name of one the bot can see; `-` in front
/// removes it. upstream: `AvoidCreatureListAction::Execute` (comma-separated, `ParseCreatures`).
fn avoid_creature<W: World + 'static>(bot: &mut BotState<W>, text: &str) -> Vec<String> {
    let text = text.trim();
    if text == "reset" {
        bot.settings.avoid_creatures.clear();
        return vec!["The avoid creature list has been cleared".to_owned()];
    }
    if text.is_empty() || text == "?" {
        if bot.settings.avoid_creatures.is_empty() {
            return vec!["Avoid creature list is empty".to_owned()];
        }
        let ids: Vec<String> = bot
            .settings
            .avoid_creatures
            .iter()
            .map(u32::to_string)
            .collect();
        return vec![format!("Avoid creature list: {}", ids.join(", "))];
    }
    let mut out = Vec::new();
    for token in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let (remove, name) = token
            .strip_prefix('-')
            .map_or((false, token), |rest| (true, rest.trim()));
        let id = creature_id_of(bot, name);
        if id == 0 {
            out.push(format!("Unknown creature {name}"));
            continue;
        }
        let list = &mut bot.settings.avoid_creatures;
        if remove {
            if let Some(at) = list.iter().position(|&entry| entry == id) {
                list.remove(at);
                out.push(format!("{id} removed from avoid creature list"));
            }
        } else if !list.contains(&id) {
            list.push(id);
            out.push(format!("{id} added to avoid creature list"));
        }
    }
    if out.is_empty() && text.split(',').all(|t| t.trim().is_empty()) {
        out.push("Please specify one or more creatures to avoid".to_owned());
    }
    out
}

/// A creature entry from chat: a bare id, a `|Hcreature:<entry>` link, or the name of a creature the
/// bot can see. `0` when none resolves. upstream: `ChatHandler::extractCreatureId`, then the
/// `creature id` value (a nearby creature by name).
fn creature_id_of<W: World + 'static>(bot: &BotState<W>, text: &str) -> u32 {
    if let Ok(id) = text.parse::<u32>() {
        return id;
    }
    if let Some(rest) = text.split("|Hcreature:").nth(1) {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(id) = digits.parse::<u32>() {
            return id;
        }
    }
    bot.nearby_units
        .iter()
        .copied()
        .find(|&u| bot.interface.unit_name(u).eq_ignore_ascii_case(text))
        .map_or(0, |u| bot.interface.unit_npc_entry(u))
}

fn combat_order<W: World + 'static>(bot: &mut BotState<W>, text: &str) -> String {
    use crate::bot::settings::CombatOrder;
    let text = text.trim();
    if text.is_empty() || text == "?" {
        return bot.settings.combat_order.map_or_else(
            || "No named combat order.".to_owned(),
            |order| {
                let mode = if order.protect { "protect" } else { "assist" };
                format!(
                    "Combat order: {mode}:{}",
                    bot.interface.unit_name(order.member)
                )
            },
        );
    }
    if matches!(text, "clear" | "none" | "reset") {
        bot.settings.combat_order = None;
        return "Named combat order cleared.".to_owned();
    }
    let (mode, name) = text.split_once(' ').unwrap_or((text, ""));
    let protect = match mode {
        "assist" => false,
        "protect" => true,
        _ => return "Usage: order assist <name>, order protect <name>, order clear".to_owned(),
    };
    let name = name.trim();
    if name.is_empty() {
        return "Usage: order assist <name>, order protect <name>, order clear".to_owned();
    }
    let member = bot.interface.resolve_player_by_name(name);
    if member == 0 || !bot.interface.bot_group_members().contains(&member) {
        return format!("{name} is not in my group.");
    }
    if member == bot.handle {
        return format!("I cannot {mode} myself.");
    }
    bot.settings.combat_order = Some(CombatOrder { protect, member });
    // upstream: a bot with no assist strategy takes `dps assist` — unless it is a healer told to
    // protect, which heals rather than fights.
    let combat = bot.settings.strategies.get_mut(BotStateKind::Combat);
    if !combat.contains(StrategyFlags::TANK_ASSIST)
        && !combat.contains(StrategyFlags::DPS_ASSIST)
        && (!protect || !combat.contains(StrategyFlags::HEAL))
    {
        combat.insert(StrategyFlags::DPS_ASSIST);
    }
    let member_name = bot.interface.unit_name(member);
    if protect {
        format!("I will protect {member_name}.")
    } else {
        format!("I will assist {member_name}.")
    }
}

/// `pull capability` / `pull readiness`. upstream: `PullCheckAction::Execute`.
fn pull_check<W: World + 'static>(
    bot: &BotState<W>,
    pc: &PendingCommand,
    readiness: bool,
) -> String {
    use crate::combat::pull::{MAX_PULL_REACT_DISTANCES, can_do_pull_action, pull_action};
    let action = pull_action(&bot.interface, bot.class, &bot.settings.strategies);
    let pulls = bot
        .settings
        .strategies
        .get(BotStateKind::Combat)
        .contains(StrategyFlags::PULL);
    if !readiness {
        return if can_do_pull_action(&bot.interface, &action) {
            if pulls {
                format!("I am capable of pulling with {}.", action.name)
            } else {
                format!("I can pull with {}.", action.name)
            }
        } else if action.needs_ranged_weapon
            && bot.interface.bot_equipped_weapon_subclass(2) == u32::MAX
        {
            "I can't pull: I have no ranged weapon equipped.".to_owned()
        } else {
            format!("I can't pull: I don't know {}.", action.name)
        };
    }
    let target = pc
        .sender
        .map(|sender| bot.interface.unit_current_target(sender))
        .filter(|&t| t != 0);
    let Some(target) = target else {
        return "Select a target to check pull readiness.".to_owned();
    };
    let max_distance = crate::config::get().react_distance * MAX_PULL_REACT_DISTANCES;
    if bot.interface.unit_distance(target) > max_distance {
        return "The target is too far away.".to_owned();
    }
    if !bot.interface.unit_is_alive(target) || !bot.interface.can_attack(target) {
        return "That target can't be pulled.".to_owned();
    }
    if !bot.interface.has_los(target) {
        return "I can't see that target.".to_owned();
    }
    let spell = bot.interface.highest_known_rank(action.spell);
    if can_do_pull_action(&bot.interface, &action) && bot.interface.can_cast(spell, target) {
        "I am ready to pull that target.".to_owned()
    } else {
        "I can't pull that target right now.".to_owned()
    }
}

/// The `collect` report. upstream: `CollectAction::TellCollectState`.
fn collect_state(s: &BotSettings) -> String {
    use crate::bot::settings::LootPolicy;
    let policy = s.loot_policy;
    let mut items = Vec::new();
    if policy.contains(LootPolicy::TRASH) {
        items.push("all loot");
    } else {
        let useful = [
            LootPolicy::EQUIP,
            LootPolicy::USE,
            LootPolicy::VENDOR,
            LootPolicy::DISENCHANT,
        ];
        if useful.iter().any(|&c| policy.contains(c)) {
            items.push("useful");
        }
        if policy.contains(LootPolicy::QUEST) {
            items.push("quest");
        }
        if policy.contains(LootPolicy::SKILL) {
            items.push("profession");
        }
    }
    let nc = s.strategies.get(BotStateKind::NonCombat);
    let combat = nc.contains(StrategyFlags::LOOT);
    let objects = nc.contains(StrategyFlags::GATHER);
    let mut out = if items.is_empty() && !objects {
        "I'm collecting nothing".to_owned()
    } else {
        let mut out = format!("I'm collecting {}", items.join(", "));
        if !items.is_empty() {
            out.push_str(if combat {
                " items after combat"
            } else {
                " items"
            });
        }
        if objects {
            out.push_str(if items.is_empty() {
                "nearby objects"
            } else {
                " and nearby objects"
            });
        }
        out
    };
    let range = if s.loot_range >= 0.1 {
        s.loot_range
    } else {
        crate::config::get().loot_distance
    };
    let _ = write!(out, ". Loot distance: {range:.0}");
    out
}

/// Process all pending commands on a bot, mutating its settings.
/// Called once per tick before the BT runs.
pub fn process_commands<W: World + 'static>(bot: &mut BotState<W>) {
    // Drain the mutex-protected queue into a local vec so we don't hold the
    // lock while executing commands (which may call back into the interface).
    let cmds: Vec<PendingCommand> = bot.pending_commands.lock().drain(..).collect();
    for pc in cmds {
        let required = pc.command.required_security();
        if pc.security < required {
            // Silently drop under-privileged commands. A verbose reply
            // would create a whisper-spam vector from strangers.
            continue;
        }
        // Evaluate target selectors — skip if this bot doesn't match.
        if !pc.selectors.is_empty() && !selectors_match(bot, &pc.selectors) {
            continue;
        }
        apply_command(bot, &pc);
    }
}

/// Check if the bot matches ALL selectors (AND logic).
fn selectors_match<W: World + 'static>(
    bot: &BotState<W>,
    selectors: &[protocol::TargetSelector],
) -> bool {
    // Determine tank status from group coordination.
    let (is_main_tank, is_off_tank) = bot
        .group_state
        .as_ref()
        .and_then(|gh| gh.state().try_read())
        .map_or((false, false), |gs| {
            let mt = gs.coordination.main_tank() == Some(bot.handle);
            let ot = gs.coordination.off_tanks().any(|h| h == bot.handle);
            (mt, ot)
        });

    let subgroup = bot.subgroup();

    selectors.iter().all(|sel| {
        sel.matches(
            "", // name — not yet available in BotState
            bot.class,
            bot.spec,
            bot.role,
            subgroup,
            is_main_tank,
            is_off_tank,
        )
    })
}

/// The crowd-control spell this class has available for `cc {icon}` commands.
///
/// The spell is always *attempted* — `can_cast` handles rank, `LoS`, range,
/// creature-type immunity, already-CC'd, etc. Returns `None` for classes
/// with no direct single-target CC (warrior, DK, rogue uses stealth-only
/// sap so it's conditional).
fn class_cc_spell(class: crate::bot::state::PlayerClass) -> Option<SpellId> {
    use crate::bot::state::PlayerClass::{
        DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
    };
    Some(match class {
        Mage => SpellId(118),      // polymorph
        Warlock => SpellId(710),   // banish (works on demons/elementals)
        Priest => SpellId(605),    // mind control — in practice shackle undead
        Druid => SpellId(2637),    // hibernate (beast/dragonkin only; fall back silently)
        Hunter => SpellId(1499),   // freezing trap
        Paladin => SpellId(20066), // repentance (retri talent; may fail silently)
        Shaman => SpellId(8034),   // frostbrand … no single-target CC; hex is wotlk
        Rogue => SpellId(6770),    // sap (stealth-only; can_cast will refuse otherwise)
        Warrior | DeathKnight => return None,
    })
}

/// Reply to the sender of `pc`, routing on the channel the command
/// arrived on.
///
/// Resolve a spec name string to a `PlayerSpec`, using the bot's class to
/// disambiguate names that exist across multiple classes (e.g. "protection"
/// for warrior vs paladin, "holy" for priest vs paladin, "restoration" for
/// druid vs shaman, "frost" for mage vs death knight).
fn resolve_spec_name(class: PlayerClass, name: &str) -> Option<PlayerSpec> {
    use PlayerClass::{
        DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
    };
    use PlayerSpec::{
        DeathKnightBlood, DeathKnightFrost, DeathKnightUnholy, DruidBalance, DruidFeral,
        DruidRestoration, HunterBeastMastery, HunterMarksmanship, HunterSurvival, MageArcane,
        MageFire, MageFrost, PaladinHoly, PaladinProtection, PaladinRetribution, PriestDiscipline,
        PriestHoly, PriestShadow, RogueAssassination, RogueCombat, RogueSubtlety, ShamanElemental,
        ShamanEnhancement, ShamanRestoration, WarlockAffliction, WarlockDemonology,
        WarlockDestruction, WarriorArms, WarriorFury, WarriorProtection,
    };
    match (class, name) {
        // ── Warrior ──
        (Warrior, "arms") => Some(WarriorArms),
        (Warrior, "fury") => Some(WarriorFury),
        (Warrior, "protection" | "prot") => Some(WarriorProtection),
        // ── Paladin ──
        (Paladin, "retribution" | "ret") => Some(PaladinRetribution),
        (Paladin, "holy") => Some(PaladinHoly),
        (Paladin, "protection" | "prot") => Some(PaladinProtection),
        // ── Priest ──
        (Priest, "discipline" | "disc") => Some(PriestDiscipline),
        (Priest, "shadow") => Some(PriestShadow),
        (Priest, "holy") => Some(PriestHoly),
        // ── Druid ──
        (Druid, "balance" | "boomkin" | "moonkin") => Some(DruidBalance),
        (Druid, "feral" | "feral combat" | "tank feral" | "dps feral") => Some(DruidFeral),
        (Druid, "restoration" | "resto") => Some(DruidRestoration),
        // ── Hunter ──
        (Hunter, "beast mastery" | "bm") => Some(HunterBeastMastery),
        (Hunter, "marksmanship" | "marks" | "mm") => Some(HunterMarksmanship),
        (Hunter, "survival" | "surv") => Some(HunterSurvival),
        // ── Mage ──
        (Mage, "arcane") => Some(MageArcane),
        (Mage, "fire") => Some(MageFire),
        (Mage, "frost") => Some(MageFrost),
        // ── Rogue ──
        (Rogue, "assassination" | "assa") => Some(RogueAssassination),
        (Rogue, "combat") => Some(RogueCombat),
        (Rogue, "subtlety" | "sub") => Some(RogueSubtlety),
        // ── Shaman ──
        (Shaman, "elemental" | "ele") => Some(ShamanElemental),
        (Shaman, "enhancement" | "enh") => Some(ShamanEnhancement),
        (Shaman, "restoration" | "resto") => Some(ShamanRestoration),
        // ── Warlock ──
        (Warlock, "affliction" | "aff") => Some(WarlockAffliction),
        (Warlock, "demonology" | "demo") => Some(WarlockDemonology),
        (Warlock, "destruction" | "destro") => Some(WarlockDestruction),
        // ── Death Knight ──
        (DeathKnight, "blood") => Some(DeathKnightBlood),
        (DeathKnight, "unholy") => Some(DeathKnightUnholy),
        (DeathKnight, "frost") => Some(DeathKnightFrost),
        _ => None,
    }
}

/// Quality → `WoW` color code for item links.
// Complete quality->color table; Common (1) is white, coinciding with the
// `_` default — kept explicit so every quality is documented.
#[expect(clippy::match_same_arms)]
pub(crate) fn quality_color(quality: u8) -> &'static str {
    match quality {
        0 => "ff9d9d9d", // Poor (grey)
        1 => "ffffffff", // Common (white)
        2 => "ff1eff00", // Uncommon (green)
        3 => "ff0070dd", // Rare (blue)
        4 => "ffa335ee", // Epic (purple)
        5 => "ffff8000", // Legendary (orange)
        _ => "ffffffff",
    }
}

/// Format a `BotInventoryItem` as a `WoW` item-link string compatible with
/// `EngBags`.  Format: `|cCOLOR|Hitem:ID:ENCHANT:0:0|h[NAME]|h|rxCOUNT`
/// with optional ` soulbound` suffix.
#[expect(unsafe_code)]
fn format_item_link(item: &BotInventoryItem) -> String {
    let color = quality_color(item.quality);
    let name = {
        // SAFETY: `item.name` is a fixed-size `[c_char; N]` whose bytes are
        // either valid UTF-8 followed by a NUL terminator or all zero. We
        // reinterpret the i8 buffer as u8 and stop at the first NUL.
        let bytes = unsafe {
            core::slice::from_raw_parts(item.name.as_ptr().cast::<u8>(), item.name.len())
        };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        core::str::from_utf8(bytes.get(..end).unwrap_or(&[])).unwrap_or("?")
    };
    let mut s = format!(
        "|c{color}|Hitem:{}:{}:0:0|h[{name}]|h|r",
        item.item_id, item.enchant_id,
    );
    if item.count > 1 {
        use core::fmt::Write;
        let _ = write!(s, "x{}", item.count);
    }
    if item.soulbound != 0 {
        s.push_str(" soulbound");
    }
    s
}

/// Send an item list to the sender as individual whisper messages,
/// prefixed with a header (e.g. `=== Inventory ===`).
fn reply_item_list<W: World + 'static>(
    bot: &mut BotState<W>,
    pc: &PendingCommand,
    header: &str,
    items: &[BotInventoryItem],
    mail_prefix: bool,
) {
    reply(bot, pc, header);
    for item in items {
        let msg = if mail_prefix && item.mail_index > 0 {
            format!("#{} {}", item.mail_index, format_item_link(item))
        } else {
            format_item_link(item)
        };
        reply(bot, pc, &msg);
    }
}

/// * When the origin is an addon channel (`origin.is_addon()` → true for
///   `#a …` prefixed commands and any LANG_ADDON-tagged chat), reply via
///   `tell_addon` so the packet comes back as `CHAT_MSG_ADDON` / `LANG_ADDON`
///   with the `BOT\t` prefix. Mangosbot's event handler fires both
///   `CHAT_MSG_WHISPER` and `CHAT_MSG_ADDON` through the same `OnWhisper`
///   parser (`Mangosbot.lua:3129-3138`), so the UI-critical state-change
///   confirmation strings ("Following...", "Formation set to …", …) are
///   still recognised regardless of which wire they come back on.
/// * Otherwise (direct whisper / party / raid / guild / say), fall back
///   to `PlayerBots`' `TellPlayerNoFacing` routing via `tell_player`: broadcast
///   to the bot's group when it has one, else whisper the sender.
///
/// Internal/system-injected commands (`pc.sender == None`) fall back to
/// `say` so anything the bot utters without a requester still goes out
/// on a real channel.
/// Parse a `##g##s##c` money string into copper, reading only the first whitespace-delimited token.
/// Digits with no trailing g/s/c suffix contribute nothing, and any non-money character voids the
/// whole parse (returns 0). upstream: `ChatHelper::parseMoney`.
fn parse_money(text: &str) -> u32 {
    let mut copper: u32 = 0;
    let mut acc: u32 = 0;
    for ch in text.chars() {
        match ch {
            ' ' => break,
            '0'..='9' => {
                acc = acc
                    .saturating_mul(10)
                    .saturating_add(u32::from(ch as u8 - b'0'));
            }
            'g' => {
                copper = copper.saturating_add(acc.saturating_mul(10_000));
                acc = 0;
            }
            's' => {
                copper = copper.saturating_add(acc.saturating_mul(100));
                acc = 0;
            }
            'c' => {
                copper = copper.saturating_add(acc);
                acc = 0;
            }
            _ => return 0,
        }
    }
    copper
}

/// `maintenance`: repair every item, fill the ammo back to its full count and top the food (and
/// water, for a mana user) up to what the bot carries, free and on the spot — the player's own call
/// (S, Dec 6: "command i can do \"maintenance\" where bot forcibly repairs and replenishes ammo for
/// free", with food and water). Not upstream's; the bots' own upkeep still pays its way.
fn maintenance<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    let mended = bot.interface.factory_repair_all_free();
    let refill =
        crate::engine::bt::ammo_fill_for(&bot.interface, bot.self_class_id(), bot.self_level());
    let mut added = 0;
    if let Some(plan) = refill {
        added = bot
            .interface
            .inventory_add_item(playerbot_world::ItemId(plan.entry), plan.quantity);
        if added > 0 && plan.load_as_ammo {
            bot.interface.bot_set_ammo(plan.entry);
        }
    }
    let supplies = refill_supplies(bot);
    let repaired = if mended == 0 {
        "Nothing to repair".to_owned()
    } else {
        format!("Repaired {mended} items")
    };
    let ammo = match refill {
        None => String::new(),
        Some(_) if added == 0 => "; no room in my bags for ammo".to_owned(),
        Some(_) => format!("; added {added} ammo"),
    };
    let supplies = if supplies == 0 {
        String::new()
    } else {
        format!("; added {supplies} food and water")
    };
    reply(bot, pc, &format!("{repaired}{ammo}{supplies}."));
}

/// Top the bot's food (and water, for a mana user) up to what it wants to carry
/// ([`crate::behaviours::maintenance::restock_supplies::SupplyNeed`]) with the level's pick, free.
/// Returns how many were added.
fn refill_supplies<W: World + 'static>(bot: &mut BotState<W>) -> u32 {
    use crate::behaviours::maintenance::restock_supplies::{
        CATEGORY_DRINK, CATEGORY_FOOD, SupplyNeed,
    };
    let uses_mana = bot.self_power_type() == 0;
    let level = u32::from(bot.self_level());
    let need = SupplyNeed::new(
        bot.interface.food_drink_count(CATEGORY_FOOD),
        bot.interface.food_drink_count(CATEGORY_DRINK),
        uses_mana,
    );
    let mut added = 0;
    for (category, have, wanted) in [
        (CATEGORY_FOOD, need.food, need.food_wanted),
        (CATEGORY_DRINK, need.water, need.water_wanted),
    ] {
        let short = wanted.saturating_sub(have);
        if short == 0 {
            continue;
        }
        let item = bot.interface.factory_pick_food_for_level(level, category);
        if item != playerbot_world::ItemId::NONE {
            added += bot.interface.inventory_add_item(item, short);
        }
    }
    added
}

/// Queue a vendor pass for the requester: the `sell_command` behaviour walks to the nearest vendor,
/// sells what `scope` covers and reports back. upstream: `SellAction::Execute`.
fn order_sell<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, scope: SellScope) {
    bot.settings.sell_order = Some(crate::bot::settings::SellOrder {
        scope,
        requester: pc.sender.unwrap_or(0),
        addon: pc.origin.is_addon(),
        issued_ms: bot.server_time_ms,
    });
}

fn reply<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, msg: &str) {
    match pc.sender {
        Some(guid) => {
            if pc.origin.is_addon() {
                bot.interface.tell_addon(guid, msg);
            } else {
                // Whisper the sender directly. PlayerBots used TellPlayerNoFacing
                // which broadcasts to party/raid, but that spams the group
                // channel when configuring bots — whisper is the expected
                // behavior for command responses.
                bot.interface.whisper(guid, msg);
            }
        }
        None => {
            bot.interface.say(msg, 0);
        }
    }
}

/// Try to cast a commanded spell on a target, replying with an error if it
/// fails.  Mirrors `PlayerBots`' "I can't do that" / "I don't know that spell"
/// feedback.
fn try_commanded_cast<W: World + 'static>(
    bot: &mut BotState<W>,
    pc: &PendingCommand,
    spell: SpellId,
    target: u64,
) {
    let spell_name = bot.interface.get_spell_name(spell);
    let name = if spell_name.is_empty() {
        format!("#{}", spell.raw())
    } else {
        spell_name
    };
    if target == 0 {
        reply(bot, pc, &format!("Can't cast {name}: no target"));
        return;
    }
    if !bot.interface.knows_spell(spell) {
        reply(
            bot,
            pc,
            &format!("Can't cast {name}: I don't know that spell"),
        );
        return;
    }
    let dist = bot.interface.unit_distance(target);
    let los = bot.interface.has_los(target);
    let can = bot.interface.can_cast(spell, target);
    if !can {
        let reason = if los {
            "out of range, not enough resources, or wrong stance"
        } else {
            "no line of sight"
        };
        reply(
            bot,
            pc,
            &format!("Can't cast {name}: {reason} (dist={dist:.0}y)"),
        );
        return;
    }
    if !bot.interface.cast_spell(spell, target) {
        reply(
            bot,
            pc,
            &format!("Can't cast {name}: server rejected (dist={dist:.0}y los={los})"),
        );
    }
}

/// Map an RTI icon index (1..=8) to Mangosbot's lowercase name. `None` and
/// out-of-range values render as `"none"` (the addon uses this to clear).
fn rti_icon_name(icon: Option<u8>) -> &'static str {
    match icon {
        Some(1) => "star",
        Some(2) => "circle",
        Some(3) => "diamond",
        Some(4) => "triangle",
        Some(5) => "moon",
        Some(6) => "square",
        Some(7) => "cross",
        Some(8) => "skull",
        _ => "none",
    }
}

// Several BotCommand arms are documented no-ops (BgFree/Flag/...) whose
// empty bodies coincide with the `_ => {}` catch-all; each comment explains why
// that command is intentionally unhandled here, so they stay separate.
/// Set the bot's behaviour mode and sync the mutually-exclusive mode flags
/// (`PASSIVE`/`STAY`/`GUARD`/`GRIND`/`QUEST`/`RPG`/`FOLLOW`) in the `NonCombat` + `Combat` slots to
/// match, clearing any that leaked into `Reaction`/`Dead`.
///
/// Both `SetMode` and `ComeToMe` route through here. Mode DISPATCH reads `s.mode` (the per-mode
/// dispatch, `Tree::Modes`), but the `ApplyStrategies` bridge reads these FLAGS and rewrites `s.mode` from
/// them. A mode change that only touched `s.mode` (the old `ComeToMe`) was therefore not sticky: the
/// next `enable`/`disable`/`strat` edit bridged the stale STAY flag back to `Stay` mode and a bot
/// told to `come` silently stopped. Keeping the two in sync here fixes that.
/// Settings back to defaults, keeping the default strategy loadout and the class kit.
fn reset_settings(s: &mut BotSettings) {
    let init = s.init_strategies;
    let kit = s.kit;
    *s = BotSettings::default();
    s.strategies = init;
    s.init_strategies = init;
    s.kit = kit;
}

/// Drop what the bot is doing right now and keep its configuration: targets and engagement
/// trackers, the command intention, the travel job and the movement in flight.
/// upstream: `PlayerbotAI::Reset(true)` (clears the targets, expires the travel target, stops moving).
fn drop_current_behaviour<W: World + 'static>(bot: &mut BotState<W>) {
    bot.reset_after_map_change();
    bot.interface.clear_travel_target();
    bot.interface.stop_moving();
}

fn set_behavior_mode(s: &mut BotSettings, mode: BehaviorMode) {
    s.mode = mode;
    let mode_flags = StrategyFlags::PASSIVE
        | StrategyFlags::STAY
        | StrategyFlags::GUARD
        | StrategyFlags::GRIND
        | StrategyFlags::QUEST
        | StrategyFlags::RPG
        | StrategyFlags::FOLLOW;
    let new_flag = match mode {
        BehaviorMode::Passive => StrategyFlags::PASSIVE,
        BehaviorMode::Stay => StrategyFlags::STAY,
        BehaviorMode::Guard => StrategyFlags::GUARD,
        BehaviorMode::Grind => StrategyFlags::GRIND,
        BehaviorMode::Quest => StrategyFlags::QUEST,
        BehaviorMode::Rpg => StrategyFlags::RPG,
        _ => StrategyFlags::FOLLOW,
    };
    for state in [BotStateKind::NonCombat, BotStateKind::Combat] {
        let slot = s.strategies.get_mut(state);
        slot.remove(mode_flags);
        slot.insert(new_flag);
    }
    // Also clean mode flags from Reaction/Dead if they leaked.
    for state in [BotStateKind::Reaction, BotStateKind::Dead] {
        s.strategies.get_mut(state).remove(mode_flags);
    }
}

#[expect(clippy::match_same_arms)]
#[expect(clippy::too_many_lines)] // flat per-variant command dispatch.
fn apply_command<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    let cmd = &pc.command;
    let s = &mut bot.settings;
    match cmd {
        BotCommand::SetMode(mode) => {
            // Set the mode and sync the mode flags in nc/co so the addon UI highlights the correct
            // mode button and the ApplyStrategies bridge stays consistent (see `set_behavior_mode`).
            set_behavior_mode(s, *mode);
            // Mangosbot's OnWhisper refresh hook (Mangosbot.lua:3149) finds
            // `Following` / `Staying` / `Fleeing` at string position 1 and
            // re-issues `nc ?` to refresh its non-combat strategy panel.
            // These confirmations are UI-critical, NOT gated on verbose.
            match mode {
                BehaviorMode::Follow => reply(bot, pc, "Following..."),
                BehaviorMode::Stay | BehaviorMode::Guard => reply(bot, pc, "Staying..."),
                _ => {
                    // Always reply so Mangosbot's OnWhisper refresh hook
                    // can trigger an `nc ?` re-query for any mode change.
                    reply(bot, pc, &format!("Mode: {}", mode.as_str()));
                }
            }
        }
        BotCommand::SetCombatStrategies(flags) => {
            // Bare `co tank` — swap the mutually-exclusive targeting flags
            // (ASSIST/PROTECT/TANK) but preserve all other Combat slot flags
            // (RANGED, BEHIND, BOOST, AOE, etc.) that init.rs set up.
            let slot = s.strategies.get_mut(BotStateKind::Combat);
            slot.remove(StrategyFlags::TARGETING_EXCLUSIVE);
            slot.insert(*flags);
        }
        BotCommand::ApplyStrategies {
            state,
            add,
            remove,
            toggle,
            query,
        } => {
            {
                let slot = s.strategies.get_mut(*state);
                slot.remove(*remove);
                // Spec flags are mutually exclusive: when adding a spec,
                // auto-remove all other spec flags so they don't accumulate.
                let adding_specs = StrategyFlags(
                    add.0 & StrategyFlags::ALL_SPEC_FLAGS.0,
                    add.1 & StrategyFlags::ALL_SPEC_FLAGS.1,
                );
                if adding_specs != StrategyFlags::NONE {
                    slot.remove(StrategyFlags::ALL_SPEC_FLAGS);
                }
                slot.insert(*add);
                // Toggle: xor each flag in the toggle set.
                slot.0 ^= toggle.0;
                slot.1 ^= toggle.1;
            }
            if *query {
                let slot_val = bot.settings.strategies.get(*state);
                let desc = describe_with_class_prefs(slot_val, bot.settings.class_prefs);
                let msg = format!("{}: {}", state.reply_prefix(), desc);
                reply(bot, pc, &msg);
            }
            // Bridge strategy flags → BehaviorMode.
            // The addon toggles mode names (passive, stay, guard, grind,
            // quest, rpg, follow) as strategy flags, but the BT checks
            // `ModeIs(BehaviorMode::…)` which reads `s.mode`.  Sync them.
            // Mode flags are mutually exclusive — when one is set, clear
            // all others so they don't accumulate from repeated toggles.
            {
                let mode_flags = StrategyFlags::PASSIVE
                    | StrategyFlags::STAY
                    | StrategyFlags::GUARD
                    | StrategyFlags::GRIND
                    | StrategyFlags::QUEST
                    | StrategyFlags::RPG
                    | StrategyFlags::FOLLOW;
                let has = |f: StrategyFlags| {
                    bot.settings
                        .strategies
                        .get(BotStateKind::Combat)
                        .contains(f)
                        || bot
                            .settings
                            .strategies
                            .get(BotStateKind::NonCombat)
                            .contains(f)
                };
                let (new_mode, active_flag) = if has(StrategyFlags::PASSIVE) {
                    (BehaviorMode::Passive, StrategyFlags::PASSIVE)
                } else if has(StrategyFlags::STAY) {
                    (BehaviorMode::Stay, StrategyFlags::STAY)
                } else if has(StrategyFlags::GUARD) {
                    (BehaviorMode::Guard, StrategyFlags::GUARD)
                } else if has(StrategyFlags::GRIND) {
                    (BehaviorMode::Grind, StrategyFlags::GRIND)
                } else if has(StrategyFlags::QUEST) {
                    (BehaviorMode::Quest, StrategyFlags::QUEST)
                } else if has(StrategyFlags::RPG) {
                    (BehaviorMode::Rpg, StrategyFlags::RPG)
                } else {
                    (BehaviorMode::Follow, StrategyFlags::FOLLOW)
                };
                bot.settings.mode = new_mode;
                // Bridge to Reactivity: when PASSIVE is set via the addon
                // (e.g. `nc ~passive`), also set Reactivity::Passive so
                // ShouldEngage respects it. When PASSIVE is cleared (e.g.
                // the Attack button sends `-passive`), restore Defensive.
                if new_mode == BehaviorMode::Passive {
                    bot.settings.reactivity = Reactivity::Passive;
                } else if bot.settings.reactivity == Reactivity::Passive {
                    // PASSIVE was cleared — restore to Defensive (safe default).
                    bot.settings.reactivity = Reactivity::Defensive;
                }
                // Clear conflicting mode flags from nc/co, then re-set the
                // active one. Never touch Reaction or Dead slots.
                for state in [BotStateKind::NonCombat, BotStateKind::Combat] {
                    let slot = bot.settings.strategies.get_mut(state);
                    slot.remove(mode_flags);
                    slot.insert(active_flag);
                }
                // Clean mode flags from Reaction/Dead if they leaked.
                for state in [BotStateKind::Reaction, BotStateKind::Dead] {
                    bot.settings.strategies.get_mut(state).remove(mode_flags);
                }
            }
            // Check if a spec flag was added — if so, rebuild the behavior
            // tree for the new spec. This handles MangosBot addon spec
            // selection (e.g. `co +protection` on a warrior).
            if *state == BotStateKind::Combat {
                let new_combat = bot.settings.strategies.get(BotStateKind::Combat);
                if let Some(new_spec) =
                    crate::bot::init::spec_from_strategy_flags(bot.class, new_combat)
                    && new_spec != bot.spec
                {
                    crate::bot::init::rebuild_for_spec(bot, new_spec);
                }
            }
        }
        BotCommand::ResetStrategies => {
            let init = s.init_strategies;
            s.strategies.reset_to_defaults(&init);
            reply(bot, pc, "Strategies reset to defaults");
        }
        BotCommand::ResetAi => {
            reset_settings(s);
            drop_current_behaviour(bot);
            reply(bot, pc, "AI was reset to defaults");
        }
        BotCommand::ResetBehaviour => {
            drop_current_behaviour(bot);
        }
        BotCommand::SetReactivity(level) => {
            s.reactivity = *level;
        }
        BotCommand::SetSpec(name) => match resolve_spec_name(bot.class, name) {
            Some(spec) => {
                crate::bot::init::rebuild_for_spec(bot, spec);
                // A human picked this spec, so it outranks whatever the bot's talent investment
                // implies — otherwise the host's periodic resync re-derives the old spec from the
                // talents and rebuilds the bot straight back, discarding the choice (and the
                // strategies/class-prefs with it) within half a minute.
                bot.spec_pinned = true;
                reply(bot, pc, &format!("Spec set to {spec:?}."));
            }
            None => {
                reply(
                    bot,
                    pc,
                    &format!("Unknown spec '{}' for {:?}.", name, bot.class),
                );
            }
        },
        BotCommand::ToggleStrategies {
            add,
            remove,
            toggle,
            query,
        } => {
            // Unified strategy toggle — apply to all relevant slots.
            for state in [
                BotStateKind::Combat,
                BotStateKind::NonCombat,
                BotStateKind::Reaction,
                BotStateKind::Dead,
            ] {
                let slot = s.strategies.get_mut(state);
                slot.insert(*add);
                slot.remove(*remove);
                // Toggle: for each bit in `toggle`, flip it in the slot.
                // StrategyFlags doesn't have XOR, so use raw u128 ops.
                let t0 = toggle.0;
                let t1 = toggle.1;
                slot.0 ^= t0;
                slot.1 ^= t1;
            }
            let strat_query = *query;
            // When MARK_RTI is removed, also clear the preferred RTI icon
            // so the bot stops marking even if the icon was set at init time.
            {
                let new_combat = s.strategies.get(BotStateKind::Combat);
                if !new_combat.contains(StrategyFlags::MARK_RTI) {
                    s.preferred_rti_icon = None;
                }
            }
            // Check if a spec flag was added — if so, rebuild the behavior
            // tree for the new spec. Mirrors the same check in ApplyStrategies.
            {
                let new_combat = s.strategies.get(BotStateKind::Combat);
                if let Some(new_spec) =
                    crate::bot::init::spec_from_strategy_flags(bot.class, new_combat)
                    && new_spec != bot.spec
                {
                    crate::bot::init::rebuild_for_spec(bot, new_spec);
                }
            }
            // Send strategy replies after all mutations are done (releases `s` borrow).
            if strat_query {
                let msgs: Vec<String> = [
                    BotStateKind::Combat,
                    BotStateKind::NonCombat,
                    BotStateKind::Reaction,
                    BotStateKind::Dead,
                ]
                .iter()
                .map(|state| {
                    let desc = describe_with_class_prefs(
                        bot.settings.strategies.get(*state),
                        bot.settings.class_prefs,
                    );
                    format!("{}: {desc}", state.reply_prefix())
                })
                .collect();
                for msg in &msgs {
                    reply(bot, pc, msg);
                }
            }
        }
        BotCommand::QueryAllStrategies => {
            let mut msgs = Vec::new();
            for state in [
                BotStateKind::Combat,
                BotStateKind::NonCombat,
                BotStateKind::Reaction,
                BotStateKind::Dead,
            ] {
                let desc = describe_with_class_prefs(s.strategies.get(state), s.class_prefs);
                msgs.push(format!("{}: {desc}", state.reply_prefix()));
            }
            let _ = s; // release mutable borrow
            for msg in &msgs {
                reply(bot, pc, msg);
            }
        }
        BotCommand::Focus(target) => {
            // If no target provided, use master's target, then bot's own.
            let resolved = target.or_else(|| {
                if let Some(master) = bot.master_guid.filter(|&g| g != 0)
                    && bot.interface.unit_current_target(master) != 0
                {
                    return Some(bot.interface.unit_current_target(master));
                }
                let t = bot.interface.unit_current_target(bot.handle);
                if t != 0 { Some(t) } else { None }
            });
            s.focus_target = resolved;
            // Set forced intention so BDI commits to killing this target.
            if resolved.is_some() {
                bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
                    desire: crate::bdi::desires::DesireKind::KillTarget,
                    target: resolved,
                });
                bot.bdi.intention_changed = true;
            }
        }
        BotCommand::Attack(target) => {
            // A direct attack order ends any pull in progress (pet stance restored).
            crate::combat::pull::end_pull(&mut bot.interface, &mut bot.blackboard);
            let t = target.or_else(|| {
                // PlayerBots parity: resolve master's target first, then bot's own.
                if let Some(master) = bot.master_guid.filter(|&g| g != 0)
                    && bot.interface.unit_current_target(master) != 0
                {
                    return Some(bot.interface.unit_current_target(master));
                }
                let t = bot.interface.unit_current_target(bot.handle);
                if t != 0 {
                    Some(t)
                } else {
                    // Last resort: attack the first attacker.
                    bot.attackers.first().copied()
                }
            });
            if let Some(unit) = t {
                bot.interface.attack(unit);
                // For bots with RTI multi-select assignments, don't
                // set focus_target — it overrides AttackRtiPriority
                // and makes the bot ignore its other assigned marks.
                // The immediate attack() call engages the target this
                // tick; on subsequent ticks AttackRtiPriority walks
                // the assigned icons in kill order.
                let has_tank_assignments = bot
                    .group_state
                    .as_ref()
                    .and_then(|gh| gh.state().try_read())
                    .is_some_and(|gs| {
                        let mut icons = [0u8; 8];
                        gs.coordination.tank_target_icons(bot.handle, &mut icons) > 0
                    });
                if !has_tank_assignments {
                    s.focus_target = Some(unit);
                }
                // Set forced intention so BDI commits to killing this target.
                bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
                    desire: crate::bdi::desires::DesireKind::KillTarget,
                    target: Some(unit),
                });
                bot.bdi.intention_changed = true;
            }
        }
        BotCommand::Pull(target) | BotCommand::PullBack(target) => {
            // upstream: `PullMyTargetAction` — the `pull` chat command, a `PullRequestAction`.
            let return_after = matches!(cmd, BotCommand::PullBack(_));
            if !s
                .strategies
                .get(BotStateKind::Combat)
                .contains(StrategyFlags::PULL)
            {
                reply(bot, pc, "pull: need pull strategy");
                return;
            }
            let t = target.or_else(|| {
                // 1) Tank with assigned tank_focus_targets — pull the
                //    first assigned RTI icon that resolves to a live
                //    attackable mob. This is how `@all pull` coordinates
                //    multi-tank pulls after `@all tank <icon>` assignments.
                if let Some(gh) = &bot.group_state
                    && let Some(gs) = gh.state().try_read()
                {
                    let mut icons = [0u8; 8];
                    let count = gs.coordination.tank_target_icons(bot.handle, &mut icons);
                    for icon in icons.iter().take(count).copied() {
                        if let Some(unit) = bot.interface.get_unit_with_raid_icon(icon)
                            && bot.interface.is_attackable(unit)
                        {
                            return Some(unit);
                        }
                    }
                }
                // 2) Master's current target.
                if let Some(master) = bot.master_guid.filter(|&g| g != 0)
                    && bot.interface.unit_current_target(master) != 0
                {
                    return Some(bot.interface.unit_current_target(master));
                }
                // 3) Self current target / first attacker.
                let t = bot.interface.unit_current_target(bot.handle);
                if t != 0 {
                    Some(t)
                } else {
                    bot.attackers.first().copied()
                }
            });
            let Some(unit) = t else {
                reply(bot, pc, "You have no target");
                return;
            };
            if let Err(refusal) = begin_pull(bot, unit, return_after) {
                reply(bot, pc, &refusal);
            }
        }
        BotCommand::AttackRti(icon) => {
            // A direct attack order ends any pull in progress (pet stance restored).
            crate::combat::pull::end_pull(&mut bot.interface, &mut bot.blackboard);
            if let Some(unit) = bot.interface.get_unit_with_raid_icon(*icon) {
                bot.interface.attack(unit);
                s.focus_target = Some(unit);
                bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
                    desire: crate::bdi::desires::DesireKind::KillTarget,
                    target: Some(unit),
                });
                bot.bdi.intention_changed = true;
            }
        }
        BotCommand::PullRti(icon) => {
            // upstream: `PullRTITargetAction` — the same `PullRequestAction` on the marked mob.
            if !s
                .strategies
                .get(BotStateKind::Combat)
                .contains(StrategyFlags::PULL)
            {
                reply(bot, pc, "pull: need pull strategy");
                return;
            }
            let Some(unit) = bot.interface.get_unit_with_raid_icon(*icon) else {
                reply(bot, pc, "You have no target");
                return;
            };
            if let Err(refusal) = begin_pull(bot, unit, false) {
                reply(bot, pc, &refusal);
            }
        }
        BotCommand::CcRti(icon) => {
            // Pick a CC spell from the class's vocabulary. The bot will only
            // cast if it can — uncastable/missing spells silently no-op.
            if let Some(unit) = bot.interface.get_unit_with_raid_icon(*icon)
                && let Some(spell) = class_cc_spell(bot.class)
                && bot.interface.can_cast(spell, unit)
            {
                bot.interface.cast_spell(spell, unit);
                bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
                    desire: crate::bdi::desires::DesireKind::CrowdControl,
                    target: Some(unit),
                });
                bot.bdi.intention_changed = true;
            }
        }
        BotCommand::MarkTarget(icon) => {
            // Resolve the target to mark: the commander's current target first (PlayerBots parity — mark
            // what the leader is pointing at), then the bot's own. `icon` is 1..=8 (star..skull);
            // the group plumbing is 0-indexed, so translate at the boundary.
            let target = bot
                .master_guid
                .filter(|&g| g != 0)
                .map(|master| bot.interface.unit_current_target(master))
                .filter(|&t| t != 0)
                .or_else(|| {
                    let t = bot.interface.unit_current_target(bot.handle);
                    (t != 0).then_some(t)
                });
            match target {
                Some(unit) if (1..=8).contains(icon) => {
                    if bot.interface.group_set_target_icon(unit, icon - 1) {
                        reply(bot, pc, &format!("Marking {icon}..."));
                    } else {
                        reply(bot, pc, "mark: can't set that icon (grouped?)");
                    }
                }
                Some(_) => reply(bot, pc, "mark: icon out of range (1-8)"),
                None => reply(bot, pc, "mark: no target"),
            }
        }
        BotCommand::BlacklistSpell(spell) => {
            s.spell_blacklist.insert(*spell);
        }
        BotCommand::UnblacklistSpell(spell) => {
            s.spell_blacklist.remove(spell);
        }
        BotCommand::GoTo(x, y, z) => {
            bot.interface.move_to(*x, *y, *z);
        }
        BotCommand::Guard => {
            let pos = bot.interface.unit_position(bot.handle);
            s.guard_position = Some((pos.x, pos.y, pos.z));
            s.mode = BehaviorMode::Guard;
        }
        BotCommand::ComeToMe => {
            // `come` = follow the master (paths the bot to you). Route through `set_behavior_mode` —
            // not a bare `s.mode = Follow` — so the FOLLOW flag is set too and the move is sticky: a
            // later `enable`/`disable`/`strat` edit won't bridge a stale STAY flag back to Stay.
            set_behavior_mode(s, BehaviorMode::Follow);
        }

        // RTSC commands — delegated to `apply_rtsc_command`.
        BotCommand::RtscSelect
        | BotCommand::RtscCancel
        | BotCommand::RtscToggle
        | BotCommand::RtscMove
        | BotCommand::RtscMoveExact
        | BotCommand::RtscSaveHere(_)
        | BotCommand::RtscSave(_)
        | BotCommand::RtscUnsave(_)
        | BotCommand::RtscGo(_)
        | BotCommand::RtscShow
        | BotCommand::RtscSpellPosition(..)
        | BotCommand::RtscReset
        | BotCommand::RtscLast
        | BotCommand::RtscJump
        | BotCommand::RtscJumpReset
        | BotCommand::RtscFileSave { .. }
        | BotCommand::RtscFileLoad { .. } => apply_rtsc_command(bot, pc),
        BotCommand::Repair => {
            bot.interface.repair_all();
        }
        BotCommand::Maintenance => maintenance(bot, pc),
        BotCommand::Vendor => order_sell(bot, pc, SellScope::Grey),
        BotCommand::SellAll => order_sell(bot, pc, SellScope::Junk),
        BotCommand::SetHealThreshold(pct) => {
            s.heal_party_threshold = *pct;
        }
        BotCommand::Status => {
            let desire = bot.bdi.active_desire();
            let forced = if bot.bdi.forced_intention.is_some() {
                " [forced]"
            } else {
                ""
            };
            let msg = format!(
                "Mode:{} CO:[{}] React:{:?} HP:{:.0}% MP:{:.0}% | BDI:{}{}",
                s.mode.as_str(),
                s.strategies.get(BotStateKind::Combat).describe(),
                s.reactivity,
                crate::num::f32_from_u32(bot.interface.unit_health(bot.handle))
                    / crate::num::f32_from_u32(bot.interface.unit_max_health(bot.handle).max(1))
                    * 100.0,
                crate::num::f32_from_u32(bot.interface.unit_mana(bot.handle))
                    / crate::num::f32_from_u32(bot.interface.unit_max_mana(bot.handle).max(1))
                    * 100.0,
                desire,
                forced,
            );
            reply(bot, pc, &msg);
        }
        BotCommand::Where => {
            let p = &bot.interface.unit_position(bot.handle);
            let msg = format!("Map {} @ {:.1}, {:.1}, {:.1}", p.map_id, p.x, p.y, p.z);
            reply(bot, pc, &msg);
        }
        BotCommand::Why => {
            #[cfg(feature = "bot-debug")]
            let line = crate::bot::why::line_now(bot);
            #[cfg(not(feature = "bot-debug"))]
            let line = DEBUG_UNAVAILABLE.to_string();
            reply(bot, pc, &line);
        }
        BotCommand::Help => {
            // Short one-liner; addons parse this. Keep under whisper length.
            let msg = "Commands: follow stay grind quest passive guard wander bg \
                       co nc react attack pull cc focus come go rtsc \
                       blacklist unblacklist repair vendor heal status where why help ready \
                       reset mount rez flee free summon cast formation travel \
                       range stance rti emote debug max-dps save-mana self-res \
                       keep unkeep chat quests talents spells los release revive";
            reply(bot, pc, msg);
        }
        BotCommand::Ready => {
            reply(bot, pc, "ready");
        }
        BotCommand::ListSettings => {
            let msg = format!(
                "Follow dist:{:.1} Heal@{:.0}% Blacklist:{} spells",
                s.follow_distance,
                s.heal_party_threshold * 100.0,
                s.spell_blacklist.len(),
            );
            reply(bot, pc, &msg);
        }
        BotCommand::Reset => {
            reset_settings(s);
            reply(bot, pc, "Settings reset to defaults");
        }
        BotCommand::Mount => {
            // Toggle mount: if already mounted, dismount; otherwise cast
            // the best available mount. Mirrors PlayerBots' `mount` / `dismount`
            // chat aliases (both end up toggling the mount state via the
            // same action node).
            let ok = if bot.interface.is_mounted() {
                bot.interface.dismount()
            } else {
                bot.interface.mount_up()
            };
            if s.verbose {
                reply(bot, pc, if ok { "Ok" } else { "Cannot mount" });
            }
        }
        BotCommand::Resurrect => {
            // Mirrors PlayerBots' dead-strategy resurrect fallback chain:
            //   1. Accept any pending resurrect request (from a priest,
            //      paladin, druid, shaman, soulstone, etc).
            //   2. Otherwise repop at the spirit healer.
            // The `release` and `revive` commands exist for the individual
            // steps — this one is the "do whatever it takes" alias.
            let accepted = bot.interface.accept_resurrect();
            let ok = accepted || bot.interface.use_spirit_healer();
            if s.verbose {
                reply(bot, pc, if ok { "Ok" } else { "Cannot resurrect" });
            }
        }

        BotCommand::Flee => {
            // Reactive flee subtree picks this up via `Bt::FleeOverride`.
            // 5s window is enough for one retreat; combat re-evaluates.
            let now = bot.server_time_ms;
            s.flee_override_until_ms = now + 5_000;
            // Mangosbot.lua:3149 watches for "Fleeing" at position 1.
            reply(bot, pc, "Fleeing...");
        }
        BotCommand::Free => {
            s.focus_target = None;
            s.protect_target = None;
            s.guard_position = None;
            // Clear forced intention — return to autonomous BDI evaluation.
            bot.bdi.forced_intention = None;
            bot.bdi.intention_changed = true;
            // Leave mode alone — "free" clears overrides, doesn't reset everything.
        }
        BotCommand::Summon => {
            // Mirrors PlayerBots `SummonAction`: teleport the bot to the requester
            // (in-place revive if dead), offset by follow range. LoS, angle
            // search, transport re-parenting, and motion-master cleanup are
            // all handled server-side in `CB_SummonToPlayer`.
            //
            // Internal commands (`pc.sender == None`) fall back to the
            // master via blackboard — no sender means there is nobody to
            // teleport to so we just skip and whisper nothing.
            if let Some(requester) = pc.sender {
                let ok = bot.interface.summon_to_player(requester);
                if s.verbose {
                    reply(bot, pc, if ok { "Coming!" } else { "Cannot summon" });
                }
            }
        }
        BotCommand::CastOne { spell, on_self } => {
            let target = if *on_self {
                bot.handle
            } else {
                let t = bot.interface.unit_current_target(bot.handle);
                if t != 0 {
                    t
                } else {
                    // No current target — fall back to first attacker.
                    bot.attackers.first().copied().unwrap_or(0)
                }
            };
            try_commanded_cast(bot, pc, *spell, target);
        }
        BotCommand::CastByName { name, on_self } => {
            let spell_id = bot.interface.resolve_spell_by_name(name);
            if spell_id == 0 {
                reply(bot, pc, &format!("cast: unknown spell `{name}`"));
            } else {
                let target = if *on_self {
                    bot.handle
                } else {
                    let t = bot.interface.unit_current_target(bot.handle);
                    if t != 0 {
                        t
                    } else {
                        bot.attackers.first().copied().unwrap_or(0)
                    }
                };
                try_commanded_cast(bot, pc, SpellId(spell_id), target);
            }
        }
        BotCommand::UseItemByName(name) => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id == 0 {
                reply(bot, pc, &format!("use: unknown item `{name}`"));
            } else {
                let target = bot.interface.unit_current_target(bot.handle);
                let ok = bot.interface.use_item(ItemId(item_id), target);
                if !ok && s.verbose {
                    reply(bot, pc, &format!("use: failed to use `{name}`"));
                }
            }
        }
        BotCommand::EquipItemByName(name) => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id == 0 {
                reply(bot, pc, &format!("equip: unknown item `{name}`"));
            } else {
                let ok = bot.interface.equip_item(ItemId(item_id));
                if !ok && s.verbose {
                    reply(bot, pc, &format!("equip: failed to equip `{name}`"));
                }
            }
        }
        BotCommand::SetFormation(f) => {
            s.follow_formation = *f;
            // Mangosbot.lua:3152 watches for `Formation set to` to refresh
            // `formation ?`. UI-critical — always emit.
            let msg = format!("Formation set to {}", f.as_str());
            reply(bot, pc, &msg);
        }
        BotCommand::TravelTo(loc) => {
            use crate::engine::blackboard::{Key, Value};
            // Cross-map travel is not yet supported; only set the waypoint
            // when the bot is already on the destination map. Otherwise the
            // travel subtree would chase a meaningless coordinate.
            if bot.interface.unit_position(bot.handle).map_id == loc.map {
                bot.blackboard
                    .set(Key::TravelDest, Value::Vec3(loc.x, loc.y, loc.z));
                // A commanded walk, so a following bot goes too: the travel subtree that walks
                // `TravelDest` does not run in follow mode, and the formation follow would hold the
                // bot at its master's side. The command consumer drives it every tick until
                // arrival, over the follow, like an RTSC move.
                bot.bdi.forced_intention =
                    Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc {
                        x: loc.x,
                        y: loc.y,
                        z: loc.z,
                        exact: true,
                    });
                bot.bdi.intention_changed = true;
                if s.verbose {
                    reply(bot, pc, &format!("Travelling to {}", loc.name));
                }
            } else if s.verbose {
                reply(
                    bot,
                    pc,
                    &format!(
                        "Cannot travel to {} from this map (need map {}).",
                        loc.name, loc.map
                    ),
                );
            }
        }

        // -- Tunables --
        BotCommand::SetRange(dist) => {
            s.follow_distance = *dist;
        }
        BotCommand::SetRangeQualified { qualifier, value } => {
            match qualifier.as_str() {
                "follow" => s.follow_distance = *value,
                "followraid" => s.follow_distance_raid = *value,
                "attack" => s.attack_range = *value,
                "spell" => s.spell_range = *value,
                "heal" => s.heal_range = *value,
                "shoot" => s.shoot_range = *value,
                "flee" => s.flee_range = *value,
                "loot" => s.loot_range = value.clamp(0.0, MAX_LOOT_RANGE),
                _ => {
                    // PlayerBots silently ignores unknown range qualifiers.
                }
            }
        }
        BotCommand::QueryRange => {
            let msg = format!(
                "follow: {:.0}, attack: {:.0}, spell: {:.0}, heal: {:.0}",
                s.follow_distance, s.attack_range, s.spell_range, s.heal_range,
            );
            reply(bot, pc, &msg);
        }
        BotCommand::ApplyStrategiesAll { add, remove } => {
            for kind in &[
                BotStateKind::Combat,
                BotStateKind::NonCombat,
                BotStateKind::Reaction,
                BotStateKind::Dead,
            ] {
                s.strategies.get_mut(*kind).insert(*add);
                s.strategies.get_mut(*kind).remove(*remove);
            }
        }
        BotCommand::Stop => {
            // PlayerBots stop = cancel current action, brief passive
            s.reactivity = Reactivity::Passive;
            // Clear forced intention — return to autonomous BDI evaluation.
            bot.bdi.forced_intention = None;
            bot.bdi.intention_changed = true;
        }
        BotCommand::SetStance(st) => {
            s.stance = *st;
            // Mangosbot.lua:3155 watches for `Stance set to` to refresh
            // `stance ?`. UI-critical — always emit.
            let name = match *st {
                1 => "battle",
                2 => "defensive",
                3 => "berserker",
                _ => "none",
            };
            let msg = format!("Stance set to {name}");
            reply(bot, pc, &msg);
        }
        BotCommand::SetPositionStance(ps) => {
            s.position_stance = *ps;
            // Clear old positioning flags and apply new ones.
            let combat = s.strategies.get_mut(BotStateKind::Combat);
            combat.remove(PositionStance::all_position_flags());
            combat.insert(ps.strategy_flags());
            let msg = format!("Stance set to {}", ps.as_str());
            reply(bot, pc, &msg);
        }
        BotCommand::MaxDps => {
            s.strategies.set(BotStateKind::Combat, StrategyFlags::DPS);
            s.reactivity = Reactivity::Aggressive;
        }
        BotCommand::ToggleSaveMana => {
            // Toggle: if off (0), set to 1; if on, set to 0.
            s.save_mana = u8::from(s.save_mana == 0);
            // Mangosbot parses `Mana save level set: <val>` (line 3397).
            let msg = format!("Mana save level set: {}", s.save_mana);
            reply(bot, pc, &msg);
        }
        BotCommand::SetSaveMana(level) => {
            s.save_mana = *level;
            // Mangosbot parses `Mana save level set: <val>` (line 3397).
            let msg = format!("Mana save level set: {}", s.save_mana);
            reply(bot, pc, &msg);
        }
        BotCommand::ToggleSelfRes => {
            s.self_res = !s.self_res;
            let verbose = s.verbose;
            let now = s.self_res;
            if verbose {
                reply(bot, pc, if now { "self res: on" } else { "self res: off" });
            }
        }
        BotCommand::SetCheatFlags(flags) => {
            s.cheat_flags = *flags;
        }
        BotCommand::KeepItem(item) => {
            s.keep_items.insert(*item);
        }
        BotCommand::UnkeepItem(item) => {
            s.keep_items.remove(item);
        }
        BotCommand::SetChatChannel { channel, on } => {
            let bit = *channel as u32;
            if *on {
                s.chat_channels |= bit;
            } else {
                s.chat_channels &= !bit;
            }
        }
        BotCommand::SetNarrationVerbosity(level) => {
            if let Some(v) = level {
                s.narration_verbosity = *v;
            }
            let cur = s.narration_verbosity.as_str();
            reply(bot, pc, &format!("Narration verbosity: {cur}"));
        }
        BotCommand::SetPreferredRti(icon) => {
            s.preferred_rti_icon = *icon;
            let name = rti_icon_name(*icon);
            let msg = format!("rti set to: {name}");
            reply(bot, pc, &msg);
        }
        BotCommand::SetPreferredCcRti(icon) => {
            s.preferred_cc_rti_icon = *icon;
            let name = rti_icon_name(*icon);
            let msg = format!("rti cc set to: {name}");
            reply(bot, pc, &msg);
        }
        BotCommand::Emote(id) => {
            bot.interface.emote(*id);
        }
        BotCommand::Debug => {
            let fsm = bot.active_fsm;
            let world_sub = bot
                .blackboard
                .get_u32(crate::engine::blackboard::Key::WorldSubState)
                .and_then(|v| {
                    use crate::engine::macro_fsm::WorldSub;
                    match v {
                        0 => Some(WorldSub::Follow),
                        1 => Some(WorldSub::Grind),
                        2 => Some(WorldSub::Quest),
                        3 => Some(WorldSub::Rest),
                        4 => Some(WorldSub::Guard),
                        5 => Some(WorldSub::Rpg),
                        6 => Some(WorldSub::Stay),
                        7 => Some(WorldSub::Bg),
                        8 => Some(WorldSub::Travel),
                        _ => None,
                    }
                });
            let enc_info = bot.encounter.as_ref().map_or_else(
                || "enc=none".to_string(),
                |enc| {
                    format!(
                        "enc=boss:{} phase:{} active:{}",
                        enc.boss_entry(),
                        enc.phase_id(),
                        enc.is_active()
                    )
                },
            );
            let group_info = bot
                .group_state
                .as_ref()
                .and_then(|gh| gh.state().try_read())
                .map_or_else(
                    || "grp=none".to_string(),
                    |gs| {
                        let mt = gs.coordination.main_tank().unwrap_or(0);
                        let ma = gs.coordination.main_assist_target.unwrap_or(0);
                        let claims = gs.encounter.claims.active_count(bot.server_time_ms);
                        format!("grp=mt:{mt:#x} ma:{ma:#x} claims:{claims}")
                    },
                );
            let msg = format!(
                "DBG fsm={:?}{} mode={} react={:?} {} {} co={:#x} nc={:#x}",
                fsm,
                world_sub.map(|ws| format!("/{ws:?}")).unwrap_or_default(),
                s.mode.as_str(),
                s.reactivity,
                enc_info,
                group_info,
                s.strategies.get(BotStateKind::Combat).0,
                s.strategies.get(BotStateKind::NonCombat).0,
            );
            reply(bot, pc, &msg);
        }
        BotCommand::DebugFsm => {
            let fsm = bot.active_fsm;
            let ws_raw = bot
                .blackboard
                .get_u32(crate::engine::blackboard::Key::WorldSubState);
            let ws_name = ws_raw.map_or("n/a", |v| match v {
                0 => "Follow",
                1 => "Grind",
                2 => "Quest",
                3 => "Rest",
                4 => "Guard",
                5 => "Rpg",
                6 => "Stay",
                7 => "Bg",
                8 => "Travel",
                _ => "?",
            });
            let enc = bot.encounter.as_ref().map_or_else(
                || "none".to_string(),
                |enc| {
                    format!(
                        "boss={} phase={} active={}",
                        enc.boss_entry(),
                        enc.phase_id(),
                        enc.is_active()
                    )
                },
            );
            let msg = format!("FSM: {fsm:?} sub={ws_name} enc={enc}");
            reply(bot, pc, &msg);
        }
        BotCommand::DebugClaims => {
            let info = bot
                .group_state
                .as_ref()
                .and_then(|gh| gh.state().try_read())
                .map_or_else(
                    || "Claims: no group".to_string(),
                    |gs| {
                        let count = gs.encounter.claims.active_count(bot.server_time_ms);
                        if count == 0 {
                            "Claims: 0 active".to_string()
                        } else {
                            format!("Claims: {count} active")
                        }
                    },
                );
            reply(bot, pc, &info);
        }
        BotCommand::DebugBt => {
            #[cfg(feature = "bot-debug")]
            let path = if bot.last_bt_path.is_empty() {
                "BT: no path recorded".to_string()
            } else {
                format!("BT: {}", bot.last_bt_path)
            };
            #[cfg(not(feature = "bot-debug"))]
            let path = format!("BT: {DEBUG_UNAVAILABLE}");
            reply(bot, pc, &path);
        }
        BotCommand::Subscribe(cat_name) => {
            use crate::commands::protocol::StateCategory;
            if let Some(cat) = StateCategory::from_name(cat_name) {
                let guid = pc.sender.unwrap_or(0);
                if guid != 0 {
                    bot.addon_subs.subscribe(guid, cat);
                    reply(bot, pc, &format!("Subscribed to {cat_name}."));
                }
            } else if cat_name == "all" {
                let guid = pc.sender.unwrap_or(0);
                if guid != 0 {
                    for cat in [
                        StateCategory::Fsm,
                        StateCategory::Vitals,
                        StateCategory::Encounter,
                        StateCategory::Strategies,
                        StateCategory::Coordination,
                        StateCategory::BtPath,
                    ] {
                        bot.addon_subs.subscribe(guid, cat);
                    }
                    reply(bot, pc, "Subscribed to all categories.");
                }
            } else {
                reply(
                    bot,
                    pc,
                    &format!(
                        "Unknown category: {cat_name}. Use: fsm, vitals, encounter, strategies, coordination, bt, all"
                    ),
                );
            }
        }
        BotCommand::Unsubscribe(cat_name) => {
            use crate::commands::protocol::StateCategory;
            let guid = pc.sender.unwrap_or(0);
            if guid != 0 {
                match cat_name.as_deref() {
                    None | Some("all") => {
                        bot.addon_subs.unsubscribe_all(guid);
                        reply(bot, pc, "Unsubscribed from all.");
                    }
                    Some(name) => {
                        if let Some(cat) = StateCategory::from_name(name) {
                            bot.addon_subs.unsubscribe(guid, cat);
                            reply(bot, pc, &format!("Unsubscribed from {name}."));
                        } else {
                            reply(bot, pc, &format!("Unknown category: {name}."));
                        }
                    }
                }
            }
        }
        BotCommand::DebugCoord => {
            let info = bot
                .group_state
                .as_ref()
                .and_then(|gh| gh.state().try_read())
                .map_or_else(
                    || "Coord: no group".to_string(),
                    |gs| {
                        let c = &gs.coordination;
                        let mt = c
                            .main_tank()
                            .map_or_else(|| "-".into(), |h| format!("{h:#x}"));
                        let at = c
                            .active_tank()
                            .map_or_else(|| "-".into(), |h| format!("{h:#x}"));
                        let ots: Vec<String> = c.off_tanks().map(|h| format!("{h:#x}")).collect();
                        let ma = c
                            .main_assist_target
                            .map_or_else(|| "-".into(), |h| format!("{h:#x}"));
                        format!(
                            "Coord: MT={} AT={} OT=[{}] MA={}",
                            mt,
                            at,
                            ots.join(","),
                            ma
                        )
                    },
                );
            reply(bot, pc, &info);
        }
        BotCommand::CheckLos => {
            let target = bot.interface.unit_current_target(bot.handle);
            let msg = if target == 0 {
                "los: no target".to_string()
            } else if bot.interface.has_los(target) {
                "los: yes".to_string()
            } else {
                "los: no".to_string()
            };
            reply(bot, pc, &msg);
        }
        BotCommand::ListQuests => {
            let quests = bot.interface.get_quest_log();
            let done = quests.iter().filter(|q| q.complete).count();
            let msg = format!("Quests: {} total, {} complete", quests.len(), done);
            reply(bot, pc, &msg);
        }
        BotCommand::ListTalents => {
            let free = bot.interface.bot_free_talent_points();
            let msg = format!("Talents: {free} unspent");
            reply(bot, pc, &msg);
        }
        BotCommand::ListSpells => {
            // EngBags expects `=== Spells ===` header followed by tradeskill
            // recipe items: `(xN) |cCOLOR|Hitem:ID:0:0:0|h[Name]|h|r`
            reply(bot, pc, "=== Spells ===");
            for &spell_id in &bot.interface.get_bot_spells() {
                let item_id = bot.interface.get_spell_craft_item(spell_id);
                if item_id == 0 {
                    continue;
                }
                if let Some((name, quality)) = bot.interface.get_item_info(item_id) {
                    let color = quality_color(quality);
                    let msg = format!("(x1) |c{color}|Hitem:{item_id}:0:0:0|h[{name}]|h|r");
                    reply(bot, pc, &msg);
                }
            }
        }
        BotCommand::ListInventory => {
            let items = bot.interface.bot_get_inventory();
            reply_item_list(bot, pc, "=== Inventory ===", &items, false);
        }
        BotCommand::ListEquipment => {
            let items = bot.interface.bot_get_equipped();
            reply_item_list(bot, pc, "=== Equipment ===", &items, false);
        }
        BotCommand::ListBankItems => {
            let items = bot.interface.bot_get_bank_items();
            reply_item_list(bot, pc, "=== Bank ===", &items, false);
        }
        BotCommand::ListMailItems => {
            let items = bot.interface.bot_get_mail_items();
            reply_item_list(bot, pc, "=== Mailbox ===", &items, true);
        }
        BotCommand::ReleaseSpirit => {
            bot.interface.use_spirit_healer();
        }
        BotCommand::AcceptRevive => {
            bot.interface.accept_resurrect();
        }
        BotCommand::Jump => {
            bot.interface.bot_jump();
        }
        BotCommand::UseHearth => {
            bot.interface.bot_use_hearthstone();
        }
        BotCommand::ListReputation => {
            let list = bot.interface.bot_get_reputation_list();
            // Bucket by rank tier (0=hated .. 7=exalted). Matches the
            // FactionRank enum the C++ side passes via `standing`.
            let mut buckets = [0u32; 8];
            for entry in &list {
                let idx = (entry.standing as usize).min(7);
                if let Some(b) = buckets.get_mut(idx) {
                    *b += 1;
                }
            }
            let msg = format!(
                "Rep: {} tracked (ex:{} rev:{} hon:{} fri:{} neu:{} unf:{} hos:{} hat:{})",
                list.len(),
                buckets[7],
                buckets[6],
                buckets[5],
                buckets[4],
                buckets[3],
                buckets[2],
                buckets[1],
                buckets[0],
            );
            reply(bot, pc, &msg);
        }
        BotCommand::ListSkills => {
            let list = bot.interface.bot_get_learned_skills();
            let mut sorted: Vec<_> = list.iter().copied().collect();
            sorted.sort_by_key(|b| std::cmp::Reverse(b.value));
            let top: Vec<String> = sorted
                .iter()
                .take(5)
                .map(|s| format!("{}:{}/{}", s.skill_id, s.value, s.max))
                .collect();
            let msg = if top.is_empty() {
                "Skills: none".to_string()
            } else {
                format!("Skills ({} total): {}", sorted.len(), top.join(", "))
            };
            reply(bot, pc, &msg);
        }
        BotCommand::QuestAccept => {
            let npc = bot.interface.unit_current_target(bot.handle);
            if npc != 0 {
                bot.interface.bot_quest_accept_from(npc);
            }
        }
        BotCommand::QuestDrop(quest_id) => {
            bot.interface.bot_quest_abandon(*quest_id);
        }
        BotCommand::MailSummary => {
            let s = bot.interface.bot_mail_summary();
            let msg = format!(
                "Mail: {} total ({} money, {} items, {}c total)",
                s.total_mails, s.mails_with_money, s.mails_with_items, s.total_money,
            );
            reply(bot, pc, &msg);
        }
        BotCommand::MailTakeAll => {
            let ok = bot.interface.bot_mail_take_all();
            if bot.settings.verbose {
                let msg = if ok {
                    "mail: taken"
                } else {
                    "mail: nothing to take (or no mailbox in range)"
                };
                reply(bot, pc, msg);
            }
        }
        BotCommand::MailTakeIndex(idx) => {
            bot.interface.bot_mail_take_index(*idx);
        }
        BotCommand::GuildLeave => {
            let ok = bot.interface.bot_guild_leave();
            if bot.settings.verbose {
                let msg = if ok {
                    "guild: left"
                } else {
                    "guild: cannot leave (not in guild or guild master)"
                };
                reply(bot, pc, msg);
            }
        }
        BotCommand::LeaveGroup => {
            let ok = bot.interface.leave_group();
            if bot.settings.verbose {
                reply(
                    bot,
                    pc,
                    if ok {
                        "leaving group"
                    } else {
                        "not in a group"
                    },
                );
            }
        }

        // Class preferences — delegated to `apply_class_prefs_command`.
        BotCommand::SetPoison { .. }
        | BotCommand::ShowPoisons
        | BotCommand::SetTotem { .. }
        | BotCommand::ShowTotems
        | BotCommand::SetShamanImbue { .. }
        | BotCommand::ShowShamanImbues
        | BotCommand::SetPaladinAura(_)
        | BotCommand::SetPaladinBlessing(_)
        | BotCommand::SetPaladinGreaterBlessing(_)
        | BotCommand::ShowPaladinPrefs
        | BotCommand::SetHunterAspect(_)
        | BotCommand::SetHunterTrap(_)
        | BotCommand::SetHunterSting(_)
        | BotCommand::ShowHunterPrefs
        | BotCommand::SetWarlockCurse(_)
        | BotCommand::SetWarlockPet(_)
        | BotCommand::ShowWarlockPrefs
        | BotCommand::SetWarriorForcedStance(_)
        | BotCommand::ShowWarriorPrefs
        | BotCommand::SetSuppressionDuty(_)
        | BotCommand::SetDouseDuty(_)
        | BotCommand::ShowEncounterPrefs => apply_class_prefs_command(bot, pc),

        BotCommand::SetPersonality { dimension, value } => {
            if bot.bdi.personality.set_dimension(dimension, *value) {
                reply(bot, pc, &format!("personality {dimension} = {value:.2}"));
            } else {
                reply(
                    bot,
                    pc,
                    &format!(
                        "unknown dimension '{dimension}'. valid: aggression, caution, helpfulness, discipline, initiative"
                    ),
                );
            }
        }
        BotCommand::ShowPersonality => {
            let p = &bot.bdi.personality;
            let msg = format!(
                "personality: aggression={:.2} caution={:.2} helpfulness={:.2} discipline={:.2} initiative={:.2}",
                p.aggression, p.caution, p.helpfulness, p.discipline, p.initiative
            );
            reply(bot, pc, &msg);
        }

        BotCommand::ApplyLootPolicy {
            add,
            remove,
            toggle,
        } => {
            s.loot_policy.remove(*remove);
            s.loot_policy.insert(*add);
            s.loot_policy.toggle(*toggle);
            // Mangosbot.lua:3158 watches for `Loot strategy set to ` to
            // refresh `ll ?`. UI-critical — always emit.
            let msg = format!("Loot strategy set to {}", s.loot_policy.describe());
            reply(bot, pc, &msg);
        }

        // -- Query replies ---------------------------------------------
        BotCommand::QueryFormation => {
            // Mangosbot parses `Formation: ` at position 1, extracts from
            // position 11 (line 3391). PlayerBots embeds `|cff00ff00` color code.
            let msg = format!("Formation: |cff00ff00{}", s.follow_formation.as_str());
            reply(bot, pc, &msg);
        }
        BotCommand::QueryStance => {
            // Mangosbot parses `Stance: ` at position 1, then extracts
            // from position 11 onwards (line 3394). PlayerBots embeds WoW color
            // codes (`|cff00ff00`) which pad the prefix to 10 chars before
            // the value name. The addon uses `string.find` for matching,
            // so the color code prefix on the value is harmless.
            let msg = format!("Stance: |cff00ff00{}", s.position_stance.as_str());
            reply(bot, pc, &msg);
        }
        BotCommand::QueryStrategies(state) => {
            // Mangosbot parses `Non Combat Strategies: ...` (line 3362,
            // trim=23) and `Combat Strategies: ...` (line 3358, trim=19)
            // — the reply prefix comes from `BotStateKind::reply_prefix`.
            let slot_val = s.strategies.get(*state);
            let desc = describe_with_class_prefs(slot_val, s.class_prefs);
            let msg = format!("{}: {}", state.reply_prefix(), desc);
            reply(bot, pc, &msg);
        }
        BotCommand::QueryReactivity => {
            // Mangosbot parses `Reaction Strategies: ...` (Mangosbot.lua:3366,
            // trim=21) — the reaction strategy panel keys on this exact prefix.
            let msg = format!("Reaction Strategies: {}", s.reactivity.as_str());
            reply(bot, pc, &msg);
        }
        BotCommand::QueryRti => {
            let msg = format!("rti: |cff00ff00{}", rti_icon_name(s.preferred_rti_icon));
            reply(bot, pc, &msg);
        }
        BotCommand::QueryCcRti => {
            let msg = format!(
                "rti cc: |cff00ff00{}",
                rti_icon_name(s.preferred_cc_rti_icon)
            );
            reply(bot, pc, &msg);
        }
        BotCommand::QuerySaveMana => {
            // Mangosbot parses `Mana save level: <val>` (line 3400).
            let msg = format!("Mana save level: |cff00ff00{}", s.save_mana);
            reply(bot, pc, &msg);
        }
        BotCommand::QueryLootPolicy => {
            // Mangosbot parses `Loot strategy: <val>` (line 3403).
            let msg = format!("Loot strategy: |cff00ff00{}", s.loot_policy.describe());
            reply(bot, pc, &msg);
        }

        // -- PlayerBots parity commands --
        BotCommand::SetWaitForAttack(secs) => {
            s.wait_for_attack_secs = *secs;
            if s.verbose {
                reply(bot, pc, &format!("Wait for attack set to {secs}s"));
            }
        }
        BotCommand::CombatOrder(text) => {
            let msg = combat_order(bot, text);
            reply(bot, pc, &msg);
        }
        BotCommand::Resist(text) => resist::apply(bot, pc, text),
        BotCommand::Survey => survey::survey(bot, pc),
        BotCommand::FindObject(text) => survey::find(bot, pc, text),
        BotCommand::GetObject(text) => survey::get(bot, pc, text),
        BotCommand::ListBuffItems => {
            let buffs = bot.interface.bot_buff_items();
            let bags = bot.interface.bot_get_inventory();
            let mut last_kind = None;
            for (kind, entry) in buffs {
                let Some(item) = bags.iter().find(|item| item.item_id == entry) else {
                    continue;
                };
                let item = item.clone();
                if last_kind != Some(kind) {
                    let header = match kind {
                        0 => "--- Elixir ---",
                        1 => "--- Flask ---",
                        2 => "--- Scroll ---",
                        3 => "--- Food ---",
                        _ => "--- Enchant ---",
                    };
                    reply(bot, pc, header);
                    last_kind = Some(kind);
                }
                reply(bot, pc, &format_item_link(&item));
            }
        }
        BotCommand::AvoidCreature(text) => {
            for msg in avoid_creature(bot, text) {
                reply(bot, pc, &msg);
            }
        }
        BotCommand::TellSpell(name) => {
            let id = bot.interface.resolve_spell_by_name(name);
            let msg = if id == 0 {
                format!("I don't know the spell '{name}'")
            } else {
                let spell_name = bot.interface.get_spell_name(SpellId(id));
                format!("|cffffffff|Hspell:{id}|h[{spell_name}]|h|r")
            };
            reply(bot, pc, &msg);
        }
        BotCommand::PullCheck { readiness } => {
            let msg = pull_check(bot, pc, *readiness);
            reply(bot, pc, &msg);
        }
        BotCommand::Collect {
            clear,
            loot,
            flags,
            skin,
            distance,
        } => {
            let nc = BotStateKind::NonCombat;
            if *clear {
                s.loot_policy = crate::bot::settings::LootPolicy::NONE;
                s.strategies.get_mut(nc).remove(StrategyFlags(
                    StrategyFlags::LOOT.0 | StrategyFlags::GATHER.0,
                    StrategyFlags::LOOT.1 | StrategyFlags::GATHER.1,
                ));
            } else {
                s.loot_policy.insert(*loot);
                s.strategies.get_mut(nc).insert(*flags);
            }
            let mut capped = false;
            if let Some(d) = distance {
                capped = *d > MAX_LOOT_RANGE;
                s.loot_range = d.min(MAX_LOOT_RANGE);
            }
            if capped {
                reply(
                    bot,
                    pc,
                    &format!("Loot distance is capped at {MAX_LOOT_RANGE:.0}"),
                );
            }
            if *skin {
                reply(bot, pc, "I skin corpses whenever I have the skill.");
            }
            let msg = collect_state(&bot.settings);
            reply(bot, pc, &msg);
        }
        BotCommand::TankAttack => {
            // PlayerBots: attack current target as tank. Set combat order to tank+attack.
            s.strategies.set(BotStateKind::Combat, StrategyFlags::TANK);
            s.reactivity = Reactivity::Aggressive;
        }
        BotCommand::Loot => {
            // Loot nearby lootable units/objects. PlayerBots "add all loot" picks up
            // everything in range. We scan, open, and take in one pass.
            let lootables = bot
                .interface
                .get_nearby_lootable(crate::config::get().nearby_scan_range);
            for handle in &lootables {
                if bot.interface.open_loot(*handle) {
                    bot.interface.take_all_loot();
                }
            }
        }
        BotCommand::DestroyItem(name) => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id == 0 {
                reply(bot, pc, &format!("destroy: unknown item `{name}`"));
            } else {
                let ok = bot.interface.destroy_item(ItemId(item_id));
                if !ok && s.verbose {
                    reply(bot, pc, &format!("destroy: failed to destroy `{name}`"));
                }
            }
        }
        BotCommand::SkipSpell(name) => {
            // ss = skip spell. Resolve name to ID and blacklist.
            let spell_id = bot.interface.resolve_spell_by_name(name);
            if spell_id != 0 {
                s.blacklisted_spells.insert(SpellId(spell_id));
            } else if s.verbose {
                reply(bot, pc, &format!("ss: unknown spell `{name}`"));
            }
        }
        BotCommand::LootRoll(pref) => {
            // PlayerBots "roll need|greed|pass" — cast a loot roll vote.
            let vote = match pref.as_str() {
                "need" => 0,
                "greed" => 1,
                _ => 2,
            };
            if bot.interface.get_pending_roll_count() > 0 {
                bot.interface.cast_loot_roll(vote);
            }
        }
        BotCommand::GiveLeader => {
            // Transfer leadership to the command sender. PlayerBots behavior: the
            // bot passes leadership to whoever sent the "give leader" command.
            if let Some(requester) = pc.sender {
                let ok = bot.interface.give_leader(requester);
                if ok {
                    reply(bot, pc, "Lead the way!");
                } else if s.verbose {
                    reply(
                        bot,
                        pc,
                        "give leader: failed (not leader or target not in group)",
                    );
                }
            }
        }
        BotCommand::InvitePlayer(name) => group_finder::invite(bot, pc, name),
        BotCommand::Pet(sub) => {
            // Pet management using existing FFI.
            match sub.as_str() {
                "summon" | "call" => {
                    crate::world::pet::cast_pet_summon(
                        bot.class,
                        &bot.settings.class_prefs,
                        &mut bot.interface,
                        bot.handle,
                    );
                }
                "revive" => {
                    bot.interface.revive_pet();
                }
                "feed" => {
                    bot.interface.feed_pet();
                }
                "?" | "status" | "" => {
                    let has = bot.interface.has_pet();
                    let alive = bot.interface.pet_is_alive();
                    let happy = bot.interface.pet_happiness();
                    let msg = if has {
                        let state = if alive {
                            match happy {
                                3 => "happy",
                                2 => "content",
                                _ => "unhappy",
                            }
                        } else {
                            "dead"
                        };
                        format!("Pet: {state}")
                    } else {
                        "No pet".to_string()
                    };
                    reply(bot, pc, &msg);
                }
                _ => {
                    // PlayerBots silently accepts unknown pet subcommands.
                }
            }
        }
        BotCommand::BuffTarget(name) => {
            // PlayerBots "buff target +Name" — resolve name, set as focus target so
            // the BT's buff subtree targets them.
            let name_clean = name.trim_start_matches('+');
            let guid = bot.interface.resolve_player_by_name(name_clean);
            if guid != 0 {
                s.focus_target = Some(guid);
            } else if s.verbose {
                reply(
                    bot,
                    pc,
                    &format!("buff target: player `{name_clean}` not found"),
                );
            }
        }
        BotCommand::BoostTarget(name) => {
            // Same as buff target — set focus for boost.
            let name_clean = name.trim_start_matches('+');
            let guid = bot.interface.resolve_player_by_name(name_clean);
            if guid != 0 {
                s.focus_target = Some(guid);
            } else if s.verbose {
                reply(
                    bot,
                    pc,
                    &format!("boost target: player `{name_clean}` not found"),
                );
            }
        }
        BotCommand::ReviveTarget(name) => {
            // Resolve name, then cast resurrect on them.
            let name_clean = name.trim_start_matches('+');
            let guid = bot.interface.resolve_player_by_name(name_clean);
            if guid != 0 {
                // Try to cast a resurrect spell on the target.
                // The BT will pick the appropriate class resurrect.
                s.focus_target = Some(guid);
            } else if s.verbose {
                reply(
                    bot,
                    pc,
                    &format!("revive target: player `{name_clean}` not found"),
                );
            }
        }
        BotCommand::FollowTarget(name) => {
            // PlayerBots "follow target +Name" — resolve name and set as follow target.
            let name_clean = name.trim_start_matches('+');
            let guid = bot.interface.resolve_player_by_name(name_clean);
            if guid != 0 {
                use crate::engine::blackboard::{Key, Value};
                bot.blackboard
                    .set(Key::FollowTargetHandle, Value::Handle(guid));
            } else if s.verbose {
                reply(
                    bot,
                    pc,
                    &format!("follow target: player `{name_clean}` not found"),
                );
            }
        }
        BotCommand::FocusHeal(name) => {
            // PlayerBots "focus heal +Name" — resolve name and set as focus/heal target.
            // RaidControl sends "focus heal none" to clear the focus target.
            let name_clean = name.trim_start_matches('+');
            if name_clean.eq_ignore_ascii_case("none") || name_clean.is_empty() {
                // Only clear protect_target — focus_target is the ATTACK
                // target and should never be set to a friendly by this
                // command. If focus_target was previously set by a real
                // "focus" or "attack" command, leave it alone.
                s.protect_target = None;
                reply(bot, pc, "focus heal: cleared");
            } else {
                let guid = bot.interface.resolve_player_by_name(name_clean);
                if guid != 0 {
                    // Only set protect_target — this is a heal-focus, not an
                    // attack-focus.  Setting focus_target here causes
                    // FocusAttack to try to attack a friendly every tick.
                    s.protect_target = Some(guid);
                } else if s.verbose {
                    reply(
                        bot,
                        pc,
                        &format!("focus heal: player `{name_clean}` not found"),
                    );
                }
            }
        }
        BotCommand::MoveStyle(style) => {
            // upstream `MoveStyleAction`: `?` queries, otherwise `value->Set(strategy)`. We model the
            // one style with a consumer — `wait` (WaitForEnemy); `noedge`/`walk`/`run`/empty clear it
            // (CheckForEdges has no consumer upstream). A bare `move style` parses to "run".
            if style.as_str() != "?" {
                let s = &mut bot.settings;
                s.move_style_wait = style.split(',').any(|tok| tok.trim() == "wait");
            }
        }
        BotCommand::Talk => {
            // PlayerBots "talk" — gossip with targeted NPC. Find nearest gossip NPC
            // and interact.
            let npcs = bot
                .interface
                .get_nearby_gossip_npcs(crate::config::get().nearby_scan_range);
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
            }
        }
        BotCommand::Trainer => {
            // PlayerBots "trainer" — visit nearby trainer.
            let npcs = bot.interface.get_nearby_npcs(
                crate::config::get().nearby_scan_range,
                crate::npc_flags::TRAINER,
            );
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
                // After interaction, the C++ side handles the trainer
                // packet sequence automatically for bots.
            }
        }
        BotCommand::Taxi => {
            // PlayerBots "taxi" — interact with nearest flightmaster.
            let npcs = bot.interface.get_nearby_npcs(
                crate::config::get().nearby_scan_range,
                crate::npc_flags::FLIGHTMASTER,
            );
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
            }
        }
        BotCommand::Craft(_args) => {
            // PlayerBots "craft <item>" — craft items. The BT handles crafting
            // when the bot has the recipe and materials. Silently accept.
        }
        BotCommand::Outfit(args) => {
            // PlayerBots "outfit <name> equip|replace|reset|update|+/-items" — named
            // gear-set management, persisted per-bot in the event KV store.
            outfit::apply(bot, pc, args);
        }
        BotCommand::LogLevel(args) => {
            // PlayerBots "log <level>" — adjust bot verbosity.
            match args.as_str() {
                "on" | "verbose" => {
                    s.verbose = true;
                }
                "off" | "quiet" => {
                    s.verbose = false;
                }
                _ => {}
            }
        }
        BotCommand::ShareQuest => {
            let ok = bot.interface.share_quest(0);
            if !ok && s.verbose {
                reply(bot, pc, "share: no shareable quest found");
            }
        }
        BotCommand::DoQuest(_args) => {
            // PlayerBots "doquest" — travel to quest objective. The BT's quest/travel
            // subtree handles this autonomously when in quest mode.
        }
        BotCommand::Bank => {
            // PlayerBots "bank"/"gb" — interact with nearest banker.
            let npcs = bot.interface.get_nearby_npcs(
                crate::config::get().nearby_scan_range,
                crate::npc_flags::BANKER,
            );
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
            }
        }
        BotCommand::BankDepositItem(name) => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id != 0 {
                bot.interface.bank_deposit_item(ItemId(item_id));
            }
        }
        BotCommand::BankWithdrawItem(name) => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id != 0 {
                bot.interface.bank_withdraw_item(ItemId(item_id));
            }
        }
        BotCommand::SellItemByName(name) => {
            let item_id = outfit::parse_item_ids(name)
                .first()
                .copied()
                .unwrap_or_else(|| bot.interface.resolve_item_by_name(name));
            if item_id == 0 {
                reply(bot, pc, "I don't know that item.");
            } else {
                order_sell(bot, pc, SellScope::Item(item_id));
            }
        }
        BotCommand::AuctionHouse(text) => auction::post(bot, pc, text),
        BotCommand::AhBid(text) => auction::bid(bot, pc, text),
        BotCommand::GuildCommand(sub) => {
            // `sub` is `"guild <verb> [target name]"` — split the two-word verb from the optional
            // target. Name resolution downstream is case-insensitive, so the lowercased target is
            // fine. Mirrors how `bot_guild_leave` is dispatched through the interface.
            // Skip the literal "guild", take the verb, keep the remainder as the target name.
            let mut words = sub.split_whitespace().skip(1);
            let verb = words.next().unwrap_or_default();
            let target = words.collect::<Vec<_>>().join(" ");
            match verb {
                "leave" => {
                    bot.interface.bot_guild_leave();
                }
                // Goes through the same seam the recruit scan uses, so it honours the bot
                // solicitation memory: a target who just declined (or was just asked) is left alone
                // here too. That is the right call for a debug surface — this is a bot acting, not
                // an operator's own guild invite.
                "invite" if !target.is_empty() => {
                    bot.interface.bot_guild_invite(&target);
                }
                "promote" if !target.is_empty() => {
                    bot.interface.bot_guild_promote(&target);
                }
                "demote" if !target.is_empty() => {
                    bot.interface.bot_guild_demote(&target);
                }
                // Kick a member: a guild-master-only command surface. The cross-map guild registry
                // re-validates the bot's `REMOVE` right, that the target is a member, and the
                // can't-kick-self/GM guards. upstream: `CMSG_GUILD_REMOVE` (`Guild::DelMember`).
                "remove" if !target.is_empty() => {
                    if !bot.interface.bot_in_guild() {
                        reply(bot, pc, "guild remove: not in a guild");
                    } else if !bot.interface.bot_is_guild_leader() {
                        reply(bot, pc, "guild remove: requires guild master");
                    } else {
                        bot.interface.bot_guild_remove(&target);
                    }
                }
                // Transfer leadership: a current-GM-only command. The registry re-validates that the
                // bot is the leader and the target is a member, then swaps their ranks. upstream:
                // `CMSG_GUILD_LEADER` (`Guild::SetLeader`).
                "leader" if !target.is_empty() => {
                    if !bot.interface.bot_in_guild() {
                        reply(bot, pc, "guild leader: not in a guild");
                    } else if !bot.interface.bot_is_guild_leader() {
                        reply(bot, pc, "guild leader: requires guild master");
                    } else {
                        bot.interface.bot_guild_set_leader(&target);
                    }
                }
                // Accept a guild invitation the bot is currently holding. upstream:
                // `GuildAcceptAction` (`CMSG_GUILD_ACCEPT`).
                "join" => {
                    if bot.interface.bot_pending_guild_invite().is_some() {
                        bot.interface.bot_accept_guild_invite();
                    } else {
                        reply(bot, pc, "guild join: no pending guild invite");
                    }
                }
                "invite" | "promote" | "demote" | "remove" | "leader" => {
                    reply(bot, pc, &format!("guild {verb}: need a player name"));
                }
                _ => {}
            }
        }
        BotCommand::BgFree => {
            // PlayerBots "bg free" — leave the current battleground.
            // Requires BG leave packet. The bot module handles BG
            // autonomously when in BG mode.
        }
        BotCommand::Flag => {
            // PlayerBots "flag" — interact with BG flag (WSG/AB).
            // Handled by BG subtree when in battleground.
        }
        BotCommand::SendMail(args) => {
            // upstream playerbot `SendMailAction`: "sendmail <item-link|##g##s##c> [receiver]".
            // The bot mails one bag item, or money, to the receiver (a trailing player name, else
            // the requester) while standing at a mailbox.
            let item_ids = crate::commands::outfit::parse_item_ids(args);
            if item_ids.len() > 1 {
                reply(bot, pc, "You can not request more than one item");
            } else {
                let item_id = item_ids.first().copied().unwrap_or(0);
                let money = if item_id == 0 { parse_money(args) } else { 0 };
                // A trailing token that resolves to a real player overrides the receiver; otherwise
                // the mail goes back to whoever asked (the requester, falling back to the master).
                let named = args
                    .split_whitespace()
                    .next_back()
                    .map(|tok| bot.interface.resolve_player_by_name(tok))
                    .filter(|&guid| guid != 0);
                let receiver = named.or(pc.sender).or(bot.master_guid).unwrap_or(0);
                if receiver == 0 || (item_id == 0 && money == 0) {
                    reply(bot, pc, "sendmail: specify an item or amount of money");
                } else if bot.interface.send_mail_item(receiver, item_id, money) {
                    reply(bot, pc, "Sent mail");
                } else {
                    reply(
                        bot,
                        pc,
                        "sendmail: no mailbox in range, or that item is not sendable",
                    );
                }
            }
        }
        BotCommand::PossibleAttackTargets => {
            // Show nearby attackable units.
            let count = bot.nearby_units.len();
            reply(bot, pc, &format!("{count} possible targets"));
        }
        BotCommand::ShowAttackers => {
            let count = bot.attackers.len();
            reply(bot, pc, &format!("{count} attackers"));
        }

        BotCommand::Buy => {
            // PlayerBots "b" — buy from targeted vendor. Interact with nearest vendor NPC.
            let npcs = bot.interface.get_nearby_npcs(
                crate::config::get().nearby_scan_range,
                crate::npc_flags::VENDOR,
            );
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
            }
        }
        BotCommand::Buyback => {
            // PlayerBots "bb" — buyback from vendor. Same NPC interaction as buy.
            let npcs = bot.interface.get_nearby_npcs(
                crate::config::get().nearby_scan_range,
                crate::npc_flags::VENDOR,
            );
            if let Some(&npc) = npcs.first() {
                bot.interface.interact_npc(npc);
            }
        }
        BotCommand::UnequipItemByName(name) => {
            if name.is_empty() {
                reply(bot, pc, "ue: specify item name");
            } else {
                let item_id = bot.interface.resolve_item_by_name(name);
                if item_id == 0 {
                    reply(bot, pc, &format!("ue: unknown item `{name}`"));
                } else {
                    let ok = bot.interface.unequip_item(ItemId(item_id));
                    if !ok && s.verbose {
                        reply(bot, pc, &format!("ue: failed to unequip `{name}`"));
                    }
                }
            }
        }
        BotCommand::Trade => {
            // PlayerBots "t"/"nt" — accept pending trade. Uses existing FFI.
            bot.interface.accept_trade();
        }
        BotCommand::TradeAddItem { name, count } => {
            let item_id = bot.interface.resolve_item_by_name(name);
            if item_id != 0 {
                bot.interface.trade_add_item(ItemId(item_id), *count);
            }
        }
        BotCommand::QuestReward => {
            // PlayerBots "r"/"reward"/"quest reward" — auto-pick quest reward.
            // Quest reward selection is handled by the C++ side when
            // the bot is at a questgiver. The RPG subtree auto-accepts quests.
        }
        BotCommand::CustomStrategy(_strat) => {
            // PlayerBots "cs" — custom strategy definitions. These are user-defined
            // trigger→action pairs stored per bot. Silently accept for now.
        }
        BotCommand::WhatToSell => {
            // PlayerBots "wts" — show what items the bot would sell.
            let has = bot.interface.has_sellable_items();
            reply(
                bot,
                pc,
                if has {
                    "I have items to sell"
                } else {
                    "Nothing to sell"
                },
            );
        }
        BotCommand::Teleport(dest) => {
            // PlayerBots "teleport" — teleport to a destination.
            // In PlayerBots this uses the travel system to find named locations.
            // The bot's world module handles travel destinations autonomously.
            if dest.is_empty() {
                reply(bot, pc, "teleport: specify destination");
            }
            // Named destination lookup is handled by the BT's travel subtree.
        }
        BotCommand::Speak(text) => {
            // PlayerBots "speak" — emote or say text.
            if !text.is_empty() {
                // Try common emote names first.
                let emote_id = match text.to_lowercase().as_str() {
                    "wave" => Some(21),
                    "bow" => Some(2),
                    "dance" => Some(4),
                    "cheer" => Some(3),
                    "laugh" | "lol" => Some(11),
                    "salute" => Some(16),
                    "cry" => Some(5),
                    "point" => Some(14),
                    "kneel" => Some(10),
                    "flex" => Some(6),
                    "thank" | "thanks" | "ty" => Some(20),
                    "no" => Some(13),
                    "yes" | "nod" => Some(23),
                    "roar" => Some(15),
                    "shy" => Some(17),
                    _ => None,
                };
                if let Some(eid) = emote_id {
                    bot.interface.do_text_emote(eid);
                } else {
                    // Say the text.
                    bot.interface.say(text, 0);
                }
            }
        }
        BotCommand::ShowFaction => {
            // PlayerBots "faction" — show faction reputation summary.
            let reps = bot.interface.bot_get_reputation_list();
            let count = reps.len();
            reply(bot, pc, &format!("{count} factions tracked"));
        }
        BotCommand::SetValue(kv) => {
            // PlayerBots "set value <key> <val>" — set a config value. These map to
            // various BotSettings fields. Parse key=value pairs.
            if s.verbose {
                reply(bot, pc, &format!("set value: `{kv}` — accepted"));
            }
        }
        BotCommand::AiProfile(sub) => {
            // PlayerBots "load ai" / "save ai" / "list ai" — AI profile management.
            // Profiles store strategy+setting snapshots. Silently accept for now.
            if s.verbose {
                reply(bot, pc, &format!("ai: `{sub}` — profiles not yet stored"));
            }
        }
        BotCommand::Lfg(size) => {
            group_finder::lfg(bot, pc, size.as_deref(), None, None);
        }
        BotCommand::NeedRole { role, dungeon } => {
            group_finder::lfg(bot, pc, None, Some(*role), dungeon.as_deref());
        }
        BotCommand::Join => group_finder::join(bot, pc),
        // The dungeon coordinator takes these on a map it leads (design §16 D27); reaching the bot
        // means there is no run here for it to lead or hold.
        BotCommand::Lead(_) => {
            reply(bot, pc, "I'm not leading a dungeon run here.");
        }

        BotCommand::SetMainTank => {
            // Compute the reply while the group borrow is held, then `reply`
            // after it ends — `reply` needs `&mut bot`, which can't coexist
            // with the `&bot.group_state` borrow (`gh`).
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.set_main_tank(bot.handle);
                    "Main tank set.".to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::SetOffTank => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.add_off_tank(bot.handle);
                    "Off-tank set.".to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::UnsetTank => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.remove_tank(bot.handle);
                    "Tank role removed.".to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::SetMainAssist(target) => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.main_assist_target = *target;
                    match target {
                        Some(_) => "Main assist set.",
                        None => "Main assist cleared.",
                    }
                    .to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::SetMainAssistByName(name) => {
            let guid = bot.interface.resolve_player_by_name(name);
            let msg = if guid == 0 {
                Some(format!("Player '{name}' not found."))
            } else if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.main_assist_target = Some(guid);
                    format!("Main assist set to {name}.")
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }

        BotCommand::AssignCc { icon, spell } => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.assign_cc(bot.handle, *icon, *spell);
                    let spell_note = match spell {
                        Some(s) => format!(" (spell {})", s.0),
                        None => String::new(),
                    };
                    format!("CC assigned to icon {icon}{spell_note}.")
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::UnassignCc(icon) => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.unassign_cc(bot.handle, *icon);
                    "CC assignment removed.".to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::AssignTankTarget(icon) => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.assign_tank_target(bot.handle, *icon);
                    format!("Tank target assigned to icon {icon}.")
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::UnassignTankTarget(icon) => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_write().map(|mut gs| {
                    gs.coordination.unassign_tank_target(bot.handle, *icon);
                    "Tank target assignment removed.".to_string()
                })
            } else {
                Some("Not in a group.".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::TankQuery => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_read().map(|gs| {
                    let role = if gs.coordination.main_tank() == Some(bot.handle) {
                        "mt"
                    } else if gs.coordination.off_tanks().any(|h| h == bot.handle) {
                        "ot"
                    } else {
                        "none"
                    };
                    let mut targets = String::new();
                    for &(tank, icon) in &gs.coordination.tank_focus_targets {
                        if tank == bot.handle && icon != 0 {
                            if !targets.is_empty() {
                                targets.push(' ');
                            }
                            targets.push_str(rti_icon_name(Some(icon)));
                        }
                    }
                    if targets.is_empty() {
                        format!("Tank: {role}")
                    } else {
                        format!("Tank: {role}, targets: {targets}")
                    }
                })
            } else {
                Some("Tank: none".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::CcQuery => {
            let msg = if let Some(ref gh) = bot.group_state {
                gh.state().try_read().map(|gs| {
                    let mut icons = String::new();
                    for &(spell, caster, target) in &gs.coordination.cc_assignments {
                        if caster == bot.handle && target != 0 {
                            if !icons.is_empty() {
                                icons.push(' ');
                            }
                            icons.push_str(rti_icon_name(Some(u8::try_from(target).unwrap_or(0))));
                            if let Some(s) = spell {
                                write!(icons, "({})", s.0)
                                    .expect("writing to a String is infallible");
                            }
                        }
                    }
                    if icons.is_empty() {
                        "CC: none".to_string()
                    } else {
                        format!("CC: {icons}")
                    }
                })
            } else {
                Some("CC: none".to_string())
            };
            if let Some(m) = msg {
                reply(bot, pc, &m);
            }
        }
        BotCommand::Preset(name) => {
            let (add, remove) = match name.as_str() {
                "raid-clear" | "raid clear" => (
                    StrategyFlags::ASSIST
                        | StrategyFlags::AOE
                        | StrategyFlags::CLOSE
                        | StrategyFlags::THREAT,
                    StrategyFlags::PASSIVE | StrategyFlags::STAY,
                ),
                "boss" => (
                    StrategyFlags::ASSIST | StrategyFlags::THREAT | StrategyFlags::CLOSE,
                    StrategyFlags::AOE | StrategyFlags::PASSIVE | StrategyFlags::STAY,
                ),
                "passive" | "safe" => (
                    StrategyFlags::PASSIVE,
                    StrategyFlags::AOE | StrategyFlags::CLOSE | StrategyFlags::ASSIST,
                ),
                "pvp" => (
                    StrategyFlags::RANGED | StrategyFlags::FLEE | StrategyFlags::THREAT,
                    StrategyFlags::PASSIVE | StrategyFlags::STAY,
                ),
                _ => {
                    reply(bot, pc, &format!("Unknown preset: {name}"));
                    return;
                }
            };
            for state in [BotStateKind::Combat, BotStateKind::NonCombat] {
                let slot = s.strategies.get_mut(state);
                slot.remove(remove);
                slot.insert(add);
            }
            reply(bot, pc, &format!("Preset '{name}' applied."));
        }
        BotCommand::Batch(cmds) => {
            for sub in cmds {
                let sub_pc = PendingCommand {
                    sender: pc.sender,
                    security: pc.security,
                    origin: pc.origin,
                    command: sub.clone(),
                    selectors: pc.selectors.clone(),
                    refusal: pc.refusal.clone(),
                };
                apply_command(bot, &sub_pc);
            }
        }
        BotCommand::Unknown(text) => {
            // Don't spam "unknown command" for addon traffic (BigWigs, KTM,
            // DBM, etc.) — only reply when the command came from a player
            // typing in chat, not from an addon channel.
            if !pc.is_addon() {
                let msg = format!("Unknown command: {text}");
                reply(bot, pc, &msg);
            }
        }
    }
}

/// Handle all RTSC (Real-Time Strategy Control) commands.
#[expect(clippy::too_many_lines)] // flat per-variant RTSC command dispatch.
fn apply_rtsc_command<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    match &pc.command {
        BotCommand::RtscSelect => {
            crate::rtsc::select(bot);
        }
        BotCommand::RtscCancel => {
            crate::rtsc::cancel(bot);
        }
        BotCommand::RtscToggle => {
            crate::rtsc::toggle(bot);
        }
        BotCommand::RtscMove => {
            crate::rtsc::ensure_spell_learned(bot);
            crate::rtsc::queue_pending(bot, RtscAction::Move { exact: false });
        }
        BotCommand::RtscMoveExact => {
            crate::rtsc::ensure_spell_learned(bot);
            crate::rtsc::queue_pending(bot, RtscAction::Move { exact: true });
        }
        BotCommand::RtscSaveHere(name) => {
            crate::rtsc::save_here(bot, name.clone());
        }
        BotCommand::RtscSave(name) => {
            crate::rtsc::ensure_spell_learned(bot);
            crate::rtsc::queue_pending(bot, RtscAction::Save { name: name.clone() });
        }
        BotCommand::RtscUnsave(name) => {
            bot.settings.rtsc_waypoints.remove(name);
        }
        BotCommand::RtscGo(name) => {
            crate::rtsc::ensure_spell_learned(bot);
            if let Some(&(x, y, z)) = bot.settings.rtsc_waypoints.get(name) {
                bot.interface.move_to(x, y, z);
                bot.settings.guard_position = Some((x, y, z));
                bot.settings.mode = BehaviorMode::Guard;
            }
        }
        BotCommand::RtscShow => {
            crate::rtsc::ensure_spell_learned(bot);
            let names: Vec<&str> = bot
                .settings
                .rtsc_waypoints
                .keys()
                .filter(|n| {
                    n.as_str() != crate::rtsc::JUMP_SLOT
                        && n.as_str() != crate::rtsc::JUMP_POINT_SLOT
                })
                .map(std::string::String::as_str)
                .collect();
            let msg = if names.is_empty() {
                "No saved waypoints.".to_string()
            } else {
                format!("Waypoints: {}", names.join(", "))
            };
            reply(bot, pc, &msg);
        }
        BotCommand::RtscSpellPosition(x, y, z) => {
            use crate::rtsc::SpellLandOutcome;
            // Whisper a PlayerBots-style confirmation back to the master so the
            // user knows the cast registered. Silent for the default
            // selected-fallthrough and ignored stale/unselected cases.
            // See Gap #15.
            match crate::rtsc::on_spell_land(bot, *x, *y, *z) {
                SpellLandOutcome::Moved { x, y, z, exact } => {
                    let tag = if exact { " (exact)" } else { "" };
                    reply(bot, pc, &format!("Moving to {x:.1}, {y:.1}, {z:.1}{tag}"));
                }
                SpellLandOutcome::Saved { name, x, y, z } => {
                    reply(
                        bot,
                        pc,
                        &format!("Saved location as {name} ({x:.1}, {y:.1}, {z:.1})"),
                    );
                }
                SpellLandOutcome::JumpStageOne { x, y, z } => {
                    reply(
                        bot,
                        pc,
                        &format!("Jump stage 1 recorded ({x:.1}, {y:.1}, {z:.1})"),
                    );
                }
                SpellLandOutcome::JumpStageTwo { x, y, z } => {
                    reply(
                        bot,
                        pc,
                        &format!("Jump stage 2 recorded ({x:.1}, {y:.1}, {z:.1}) — executing"),
                    );
                }
                SpellLandOutcome::DefaultMove { .. } | SpellLandOutcome::Ignored => {}
            }
        }
        BotCommand::RtscReset => {
            crate::rtsc::reset(bot);
        }
        BotCommand::RtscLast => {
            crate::rtsc::ensure_spell_learned(bot);
            if !crate::rtsc::last(bot) {
                reply(bot, pc, "No RTSC cast recorded yet.");
            }
        }
        BotCommand::RtscJump => match crate::rtsc::jump_command(bot) {
            crate::rtsc::JumpCommandResult::StageOneQueued => {}
            crate::rtsc::JumpCommandResult::StaleCancelled => {
                reply(bot, pc, "Can't finish previous jump! Cancelling...");
            }
            crate::rtsc::JumpCommandResult::AlreadyInProgress => {
                reply(
                    bot,
                    pc,
                    "Another jump is in process! Use 'rtsc jump reset' to stop it",
                );
            }
        },
        BotCommand::RtscJumpReset => {
            crate::rtsc::jump_reset(bot);
        }
        BotCommand::RtscFileSave {
            file,
            name_glob,
            bot_glob: _,
        } => {
            crate::rtsc::ensure_spell_learned(bot);
            let (body, n) = crate::rtsc::serialize_waypoints(bot, name_glob);
            let ok = bot.interface.bot_write_log_file(file, &body);
            let msg = if ok {
                format!("Saved {n} waypoint(s) to {file}.")
            } else {
                format!("Failed to write {file}.")
            };
            reply(bot, pc, &msg);
        }
        BotCommand::RtscFileLoad {
            file,
            name_glob,
            bot_glob: _,
        } => {
            crate::rtsc::ensure_spell_learned(bot);
            let msg = match bot.interface.bot_read_log_file(file) {
                Some(body) => {
                    let n = crate::rtsc::deserialize_waypoints(bot, &body, name_glob);
                    format!("Loaded {n} waypoint(s) from {file}.")
                }
                None => format!("Failed to read {file}."),
            };
            reply(bot, pc, &msg);
        }
        _ => unreachable!("apply_rtsc_command called with non-RTSC command"),
    }
}

/// Handle all class-preference commands (poisons, totems, auras, blessings, etc.).
#[expect(clippy::too_many_lines)] // flat per-variant class-pref command dispatch.
fn apply_class_prefs_command<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    let s = &mut bot.settings;
    match &pc.command {
        BotCommand::SetPoison { hand, kind } => {
            if let Some(r) = s.class_prefs.as_rogue_mut() {
                match hand {
                    WeaponHand::MainHand => r.mh = *kind,
                    WeaponHand::OffHand => r.oh = *kind,
                }
                let label = kind.map_or("cleared", |k| k.as_str());
                reply(bot, pc, &format!("poison {}: {label}", hand.as_str()));
            } else {
                reply(bot, pc, "poison: not a rogue");
            }
        }
        BotCommand::ShowPoisons => {
            let msg = match s.class_prefs.as_rogue() {
                Some(r) => format!(
                    "poisons: mh={} oh={}",
                    r.mh.map_or("none", |k| k.as_str()),
                    r.oh.map_or("none", |k| k.as_str()),
                ),
                None => "poisons: not a rogue".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetTotem { slot, role } => {
            if let Some(r) = role
                && r.slot() != *slot
            {
                reply(
                    bot,
                    pc,
                    &format!("totem: {} is not a {} totem", r.as_str(), slot.as_str()),
                );
            } else if let Some(sh) = s.class_prefs.as_shaman_mut() {
                sh.set(*slot, *role);
                let label = role.map_or("cleared", |r| r.as_str());
                reply(bot, pc, &format!("totem {}: {label}", slot.as_str()));
            } else {
                reply(bot, pc, "totem: not a shaman");
            }
        }
        BotCommand::ShowTotems => {
            let msg = match s.class_prefs.as_shaman() {
                Some(sh) => format!(
                    "totems: earth={} fire={} water={} air={}",
                    sh.earth.map_or("none", |r| r.as_str()),
                    sh.fire.map_or("none", |r| r.as_str()),
                    sh.water.map_or("none", |r| r.as_str()),
                    sh.air.map_or("none", |r| r.as_str()),
                ),
                None => "totems: not a shaman".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetShamanImbue { hand, imbue } => {
            if let Some(sh) = s.class_prefs.as_shaman_mut() {
                match hand {
                    WeaponHand::MainHand => sh.mh_imbue = *imbue,
                    WeaponHand::OffHand => sh.oh_imbue = *imbue,
                }
                let label = imbue.map_or("cleared", |i| i.as_str());
                reply(bot, pc, &format!("imbue {}: {label}", hand.as_str()));
            } else {
                reply(bot, pc, "imbue: not a shaman");
            }
        }
        BotCommand::ShowShamanImbues => {
            let msg = match s.class_prefs.as_shaman() {
                Some(sh) => format!(
                    "imbues: mh={} oh={}",
                    sh.mh_imbue.map_or("none", |i| i.as_str()),
                    sh.oh_imbue.map_or("none", |i| i.as_str()),
                ),
                None => "imbues: not a shaman".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetPaladinAura(aura) => {
            if let Some(p) = s.class_prefs.as_paladin_mut() {
                p.aura = *aura;
                let label = aura.map_or("cleared", |a| a.as_str());
                reply(bot, pc, &format!("aura: {label}"));
            } else {
                reply(bot, pc, "aura: not a paladin");
            }
        }
        BotCommand::SetPaladinBlessing(blessing) => {
            if let Some(p) = s.class_prefs.as_paladin_mut() {
                p.blessing = *blessing;
                let label = blessing.map_or("cleared", |b| b.as_str());
                reply(bot, pc, &format!("blessing: {label}"));
            } else {
                reply(bot, pc, "blessing: not a paladin");
            }
        }
        BotCommand::SetPaladinGreaterBlessing(flag) => {
            if let Some(p) = s.class_prefs.as_paladin_mut() {
                p.use_greater = *flag;
                reply(
                    bot,
                    pc,
                    &format!("greater blessing: {}", if *flag { "on" } else { "off" }),
                );
            } else {
                reply(bot, pc, "blessing: not a paladin");
            }
        }
        BotCommand::ShowPaladinPrefs => {
            let msg = match s.class_prefs.as_paladin() {
                Some(p) => format!(
                    "paladin: aura={} blessing={} greater={}",
                    p.aura.map_or("none", |a| a.as_str()),
                    p.blessing.map_or("none", |b| b.as_str()),
                    if p.use_greater { "on" } else { "off" },
                ),
                None => "paladin: not a paladin".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetHunterAspect(aspect) => {
            if let Some(h) = s.class_prefs.as_hunter_mut() {
                h.aspect = *aspect;
                let label = aspect.map_or("cleared", |a| a.as_str());
                reply(bot, pc, &format!("aspect: {label}"));
            } else {
                reply(bot, pc, "aspect: not a hunter");
            }
        }
        BotCommand::SetHunterTrap(trap) => {
            if let Some(h) = s.class_prefs.as_hunter_mut() {
                h.trap = *trap;
                let label = trap.map_or("cleared", |t| t.as_str());
                reply(bot, pc, &format!("trap: {label}"));
            } else {
                reply(bot, pc, "trap: not a hunter");
            }
        }
        BotCommand::SetHunterSting(sting) => {
            if let Some(h) = s.class_prefs.as_hunter_mut() {
                h.sting = *sting;
                let label = sting.map_or("cleared", |st| st.as_str());
                reply(bot, pc, &format!("sting: {label}"));
            } else {
                reply(bot, pc, "sting: not a hunter");
            }
        }
        BotCommand::ShowHunterPrefs => {
            let msg = match s.class_prefs.as_hunter() {
                Some(h) => format!(
                    "hunter: aspect={} trap={} sting={}",
                    h.aspect.map_or("none", |a| a.as_str()),
                    h.trap.map_or("none", |t| t.as_str()),
                    h.sting.map_or("none", |st| st.as_str()),
                ),
                None => "hunter: not a hunter".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetWarlockCurse(curse) => {
            if let Some(w) = s.class_prefs.as_warlock_mut() {
                w.curse = *curse;
                let label = curse.map_or("cleared", |c| c.as_str());
                reply(bot, pc, &format!("curse: {label}"));
            } else {
                reply(bot, pc, "curse: not a warlock");
            }
        }
        BotCommand::SetWarlockPet(pet) => {
            if let Some(w) = s.class_prefs.as_warlock_mut() {
                w.pet = *pet;
                let label = pet.map_or("cleared", |p| p.as_str());
                reply(bot, pc, &format!("pet: {label}"));
            } else {
                reply(bot, pc, "pet: not a warlock");
            }
        }
        BotCommand::ShowWarlockPrefs => {
            let msg = match s.class_prefs.as_warlock() {
                Some(w) => format!(
                    "warlock: curse={}, pet={}",
                    w.curse.map_or("none", |c| c.as_str()),
                    w.pet.map_or("none", |p| p.as_str()),
                ),
                None => "warlock: not a warlock".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetWarriorForcedStance(stance) => {
            if let Some(w) = s.class_prefs.as_warrior_mut() {
                w.forced_stance = *stance;
                let label = stance.map_or("cleared", |st| st.as_str());
                reply(bot, pc, &format!("forcestance: {label}"));
            } else {
                reply(bot, pc, "forcestance: not a warrior");
            }
        }
        BotCommand::ShowWarriorPrefs => {
            let msg = match s.class_prefs.as_warrior() {
                Some(w) => format!(
                    "warrior: forcestance={}",
                    w.forced_stance.map_or("none", |st| st.as_str())
                ),
                None => "warrior: not a warrior".into(),
            };
            reply(bot, pc, &msg);
        }
        BotCommand::SetSuppressionDuty(mode) => {
            s.encounter_prefs.suppression_duty = *mode;
            reply(bot, pc, &format!("suppression: {}", mode.as_word()));
        }
        BotCommand::SetDouseDuty(mode) => {
            s.encounter_prefs.douse_duty = *mode;
            reply(bot, pc, &format!("douse: {}", mode.as_word()));
        }
        BotCommand::ShowEncounterPrefs => {
            let p = &s.encounter_prefs;
            let msg = format!(
                "encounter: suppression={} douse={}",
                p.suppression_duty.as_word(),
                p.douse_duty.as_word()
            );
            reply(bot, pc, &msg);
        }
        _ => unreachable!("apply_class_prefs_command called with non-class-prefs command"),
    }
}

/// Build a strategy description that includes compound class-pref names.
///
/// The Mangosbot addon matches compound strategy names like `"poison main
/// deadly"`, `"totem earth strength"`, `"curse agony"`, `"aura devotion"`,
/// `"blessing might"`, `"aspect hawk"`, `"pet imp"` against the strategy
/// list returned by `co ?` / `nc ?`. Plain `StrategyFlags::describe()`
/// only emits the base flag name (e.g. `"poisons"`), so the addon never
/// highlights the selection buttons. This function appends the compound
/// names derived from the bot's `ClassPrefs`.
fn describe_with_class_prefs(
    flags: StrategyFlags,
    prefs: crate::bot::class_prefs::ClassPrefs,
) -> String {
    use crate::bot::class_prefs::ClassPrefs;

    let mut desc = flags.describe();

    // Helper: append a compound name to the description.
    let mut append = |name: String| {
        if desc.is_empty() || desc == "none" {
            desc = name;
        } else {
            desc.push_str(", ");
            desc.push_str(&name);
        }
    };

    match prefs {
        ClassPrefs::Rogue(r) => {
            if flags.contains(StrategyFlags::POISONS) {
                if let Some(pk) = r.mh {
                    append(format!("poison main {}", pk.as_str()));
                }
                if let Some(pk) = r.oh {
                    append(format!("poison off {}", pk.as_str()));
                }
            }
        }
        ClassPrefs::Shaman(sh) => {
            if flags.contains(StrategyFlags::TOTEMS) {
                if let Some(role) = sh.earth {
                    append(format!("totem earth {}", totem_addon_name(role)));
                }
                if let Some(role) = sh.fire {
                    append(format!("totem fire {}", totem_addon_name(role)));
                }
                if let Some(role) = sh.water {
                    append(format!("totem water {}", totem_addon_name(role)));
                }
                if let Some(role) = sh.air {
                    append(format!("totem air {}", totem_addon_name(role)));
                }
            }
        }
        ClassPrefs::Paladin(p) => {
            if flags.contains(StrategyFlags::AURA)
                && let Some(aura) = p.aura
            {
                append(format!("aura {}", aura.as_str()));
            }
            if flags.contains(StrategyFlags::BLESSING)
                && let Some(bless) = p.blessing
            {
                append(format!("blessing {}", bless.as_str()));
            }
        }
        ClassPrefs::Hunter(h) => {
            if flags.contains(StrategyFlags::ASPECT)
                && let Some(aspect) = h.aspect
            {
                append(format!("aspect {}", aspect.as_str()));
            }
            if flags.contains(StrategyFlags::STING)
                && let Some(sting) = h.sting
            {
                append(format!("sting {}", sting.as_str()));
            }
        }
        ClassPrefs::Warlock(w) => {
            if flags.contains(StrategyFlags::CURSE)
                && let Some(curse) = w.curse
            {
                append(format!("curse {}", curse.as_str()));
            }
            if flags.contains(StrategyFlags::PET)
                && let Some(pet) = w.pet
            {
                append(format!("pet {}", pet.as_str()));
            }
        }
        _ => {}
    }

    desc
}

/// Map a totem role to the addon-expected name. Resistance totems use the
/// bare `"resistance"` token since the addon scopes them by slot (`totem
/// fire resistance`).
fn totem_addon_name(role: TotemRole) -> &'static str {
    use TotemRole as R;
    match role {
        R::FireResistance | R::FrostResistance | R::NatureResistance => "resistance",
        _ => role.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_money_sums_gold_silver_copper() {
        assert_eq!(parse_money("10g5s3c"), 10 * 10_000 + 5 * 100 + 3);
    }

    #[test]
    fn parse_money_ignores_unsuffixed_digits() {
        // A bare number has no denomination, so it contributes nothing (upstream parseMoney).
        assert_eq!(parse_money("42"), 0);
    }

    #[test]
    fn parse_money_reads_only_the_first_token() {
        assert_eq!(parse_money("7g junk"), 7 * 10_000);
    }

    #[test]
    fn parse_money_voids_on_a_non_money_character() {
        assert_eq!(parse_money("|Hitem:1234"), 0);
    }

    use crate::bot::state::BotState;
    use crate::bot::state::BotTrees;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::bt::Bt;
    use parking_lot::Mutex;
    use playerbot_world::BotRole;
    use playerbot_world::MockWorld;
    use playerbot_world::World;
    use playerbot_world::{BotPosition, MockUnit};

    fn dummy_trees<W: World + 'static>() -> BotTrees<W> {
        BotTrees {
            combat: Bt::Noop,
            world: Bt::Noop,
            dead: Bt::Noop,
            maintenance: Bt::Noop,
        }
    }

    fn test_bot() -> BotState<MockWorld> {
        test_bot_with(MockWorld::default())
    }

    fn test_bot_with(iface: MockWorld) -> BotState<MockWorld> {
        BotState::new(
            1,
            iface,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            dummy_trees(),
        )
    }

    /// Records each `tell_player` / `tell_addon` / `whisper` call so the
    /// reply-routing unit tests can assert which wire was used without a
    /// live FFI bridge. The recorder appends to two static `Mutex<Vec<…>>`
    /// sinks so tests can read them back after the boxed interface has been
    /// moved into `BotState`. Tests call `clear_reply_sinks()` at the start
    /// to isolate state (cargo-test runs cases on multiple threads, but
    /// each test scrubs+asserts the sinks under the mutex, which is
    /// sufficient for our single-assertion cases).
    struct ReplyRecorder {
        inner: playerbot_world::MockWorld,
    }

    static WHISPERED: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());
    static ADDONED: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

    fn clear_reply_sinks() {
        WHISPERED.lock().clear();
        ADDONED.lock().clear();
    }

    // Forward the full trait surface to the inner `MockWorld` and only
    // override the three reply paths we want to observe. The forwarding
    // covers every non-default method on `World`; default methods inherit
    // their `World` defaults via the trait.
    impl World for ReplyRecorder {
        fn bot_self(&self) -> playerbot_world::UnitHandle {
            self.inner.bot_self()
        }
        fn unit_health(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_health(unit)
        }
        fn unit_max_health(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_max_health(unit)
        }
        fn unit_mana(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_mana(unit)
        }
        fn unit_max_mana(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_max_mana(unit)
        }
        fn unit_power_type(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_power_type(unit)
        }
        fn unit_class(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_class(unit)
        }
        fn unit_race(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_race(unit)
        }
        fn unit_level(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_level(unit)
        }
        fn unit_team(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_team(unit)
        }
        fn unit_role(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_role(unit)
        }
        fn unit_combo_points(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_combo_points(unit)
        }
        fn unit_shapeshift_form(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_shapeshift_form(unit)
        }
        fn unit_position(&self, unit: playerbot_world::UnitHandle) -> playerbot_world::BotPosition {
            self.inner.unit_position(unit)
        }
        fn unit_is_alive(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_alive(unit)
        }
        fn unit_is_ghost(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_ghost(unit)
        }
        fn unit_on_taxi(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_on_taxi(unit)
        }
        fn unit_in_combat(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_in_combat(unit)
        }
        fn unit_is_casting(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_casting(unit)
        }
        fn unit_is_moving(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_moving(unit)
        }
        fn unit_is_channeling(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_channeling(unit)
        }
        fn unit_casting_spell_id(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_casting_spell_id(unit)
        }
        fn unit_casting_progress(&self, unit: playerbot_world::UnitHandle) -> f32 {
            self.inner.unit_casting_progress(unit)
        }
        fn unit_current_target(
            &self,
            unit: playerbot_world::UnitHandle,
        ) -> playerbot_world::UnitHandle {
            self.inner.unit_current_target(unit)
        }
        fn unit_aura_state_mask(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_aura_state_mask(unit)
        }
        fn unit_npc_entry(&self, unit: playerbot_world::UnitHandle) -> u32 {
            self.inner.unit_npc_entry(unit)
        }
        fn unit_is_mounted(&self, unit: playerbot_world::UnitHandle) -> bool {
            self.inner.unit_is_mounted(unit)
        }
        fn unit_creature_type(&self, unit: playerbot_world::UnitHandle) -> u8 {
            self.inner.unit_creature_type(unit)
        }
        fn bot_group_members(&self) -> playerbot_world::UnitList {
            self.inner.bot_group_members()
        }
        fn bot_group_size(&self) -> u8 {
            self.inner.bot_group_size()
        }
        fn bot_instance_id(&self) -> u32 {
            self.inner.bot_instance_id()
        }
        fn bot_zone_id(&self) -> u32 {
            self.inner.bot_zone_id()
        }
        fn bot_area_id(&self) -> u32 {
            self.inner.bot_area_id()
        }
        fn bot_server_time_ms(&self) -> u64 {
            self.inner.bot_server_time_ms()
        }
        fn bot_is_leader(&self) -> bool {
            self.inner.bot_is_leader()
        }
        fn bot_subgroup(&self) -> u8 {
            self.inner.bot_subgroup()
        }
        fn bot_is_raid_group(&self) -> bool {
            self.inner.bot_is_raid_group()
        }
        fn bot_in_guild(&self) -> bool {
            self.inner.bot_in_guild()
        }
        fn bot_is_guild_leader(&self) -> bool {
            self.inner.bot_is_guild_leader()
        }
        fn bot_guild_id(&self) -> u32 {
            self.inner.bot_guild_id()
        }
        fn bot_durability_pct(&self) -> u8 {
            self.inner.bot_durability_pct()
        }
        fn bot_bag_space_pct(&self) -> u8 {
            self.inner.bot_bag_space_pct()
        }
        fn bot_equip_gear_score(&self) -> u32 {
            self.inner.bot_equip_gear_score()
        }
        fn bot_is_overworld(&self) -> bool {
            self.inner.bot_is_overworld()
        }
        fn bot_map_name_lower(&self) -> String {
            self.inner.bot_map_name_lower()
        }
        fn bot_area_name_lower(&self) -> String {
            self.inner.bot_area_name_lower()
        }
        fn bot_guild_name(&self) -> String {
            self.inner.bot_guild_name()
        }
        fn bot_guild_rank_name(&self) -> String {
            self.inner.bot_guild_rank_name()
        }
        fn bot_current_quest_ids(&self) -> playerbot_world::OwnedList<u32> {
            self.inner.bot_current_quest_ids()
        }
        fn bot_just_leveled(&self) -> u8 {
            self.inner.bot_just_leveled()
        }
        fn bot_raid_target_icon(&self, icon: u8) -> playerbot_world::UnitHandle {
            self.inner.bot_raid_target_icon(icon)
        }
        fn has_aura(&self, unit: playerbot_world::UnitHandle, spell_id: SpellId) -> bool {
            self.inner.has_aura(unit, spell_id)
        }
        fn get_aura(
            &self,
            unit: playerbot_world::UnitHandle,
            spell_id: SpellId,
        ) -> Option<playerbot_world::BotAuraInfo> {
            self.inner.get_aura(unit, spell_id)
        }
        fn get_auras(&self, unit: playerbot_world::UnitHandle) -> playerbot_world::AuraList {
            self.inner.get_auras(unit)
        }
        fn get_threat_list(
            &self,
            target_unit: playerbot_world::UnitHandle,
        ) -> playerbot_world::ThreatList {
            self.inner.get_threat_list(target_unit)
        }
        fn get_unit_threat(
            &self,
            target_unit: playerbot_world::UnitHandle,
            from_unit: playerbot_world::UnitHandle,
        ) -> f32 {
            self.inner.get_unit_threat(target_unit, from_unit)
        }
        fn unit_distance(&self, target: playerbot_world::UnitHandle) -> f32 {
            self.inner.unit_distance(target)
        }
        fn can_cast(&self, spell_id: SpellId, target: playerbot_world::UnitHandle) -> bool {
            self.inner.can_cast(spell_id, target)
        }
        fn spell_cooldown_ms(&self, spell_id: SpellId) -> u32 {
            self.inner.spell_cooldown_ms(spell_id)
        }
        fn has_los(&self, target: playerbot_world::UnitHandle) -> bool {
            self.inner.has_los(target)
        }
        fn get_nearby_units(&self, range: f32, hostile: bool) -> playerbot_world::UnitList {
            self.inner.get_nearby_units(range, hostile)
        }
        fn get_behind_position(
            &self,
            target: playerbot_world::UnitHandle,
            distance: f32,
        ) -> playerbot_world::BotPosition {
            self.inner.get_behind_position(target, distance)
        }
        fn get_safe_position(&self, search_radius: f32) -> Option<playerbot_world::BotPosition> {
            self.inner.get_safe_position(search_radius)
        }
        fn get_spread_position(
            &self,
            center: playerbot_world::UnitHandle,
            radius: f32,
            idx: u8,
            total: u8,
        ) -> playerbot_world::BotPosition {
            self.inner.get_spread_position(center, radius, idx, total)
        }
        fn can_reach(&self, x: f32, y: f32, z: f32) -> bool {
            self.inner.can_reach(x, y, z)
        }
        fn cast_spell(&mut self, spell_id: SpellId, target: playerbot_world::UnitHandle) -> bool {
            self.inner.cast_spell(spell_id, target)
        }
        fn cast_spell_pos(&mut self, spell_id: SpellId, x: f32, y: f32, z: f32) -> bool {
            self.inner.cast_spell_pos(spell_id, x, y, z)
        }
        fn move_to(&mut self, x: f32, y: f32, z: f32) -> bool {
            self.inner.move_to(x, y, z)
        }
        fn follow(&mut self, target: playerbot_world::UnitHandle, dist: f32, angle: f32) -> bool {
            self.inner.follow(target, dist, angle)
        }
        fn stop_moving(&mut self) -> bool {
            self.inner.stop_moving()
        }
        fn attack(&mut self, target: playerbot_world::UnitHandle) -> bool {
            self.inner.attack(target)
        }
        fn auto_attack(&mut self, enable: bool) -> bool {
            self.inner.auto_attack(enable)
        }
        fn say(&mut self, msg: &str, lang: u32) -> bool {
            self.inner.say(msg, lang)
        }
        fn use_item(&mut self, item_id: ItemId, target: playerbot_world::UnitHandle) -> bool {
            self.inner.use_item(item_id, target)
        }
        fn taunt(&mut self, target: playerbot_world::UnitHandle) -> bool {
            self.inner.taunt(target)
        }
        fn group_get_tank(&self) -> Option<playerbot_world::UnitHandle> {
            self.inner.group_get_tank()
        }
        fn group_get_healer(&self) -> Option<playerbot_world::UnitHandle> {
            self.inner.group_get_healer()
        }
        fn group_get_role(&self, member: playerbot_world::UnitHandle) -> BotRole {
            self.inner.group_get_role(member)
        }

        fn whisper(&mut self, guid: u64, msg: &str) -> bool {
            WHISPERED.lock().push((guid, msg.to_string()));
            true
        }
        fn tell_player(&mut self, guid: u64, msg: &str) -> bool {
            WHISPERED.lock().push((guid, msg.to_string()));
            true
        }
        fn tell_addon(&mut self, guid: u64, msg: &str) -> bool {
            ADDONED.lock().push((guid, msg.to_string()));
            true
        }
    }

    fn test_bot_with_recorder() -> BotState<ReplyRecorder> {
        BotState::new(
            1,
            ReplyRecorder {
                inner: playerbot_world::MockWorld::default(),
            },
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            dummy_trees(),
        )
    }

    /// `maintenance` fills the quiver back to the full count and the food bag, free, whatever is left.
    #[test]
    fn maintenance_fills_the_ammo_and_food_for_free() {
        const BULLETS: u32 = 2519;
        const FOOD: u32 = 4541;
        let mut bot = test_bot_with(
            playerbot_world::MockWorld::builder()
                .equipped_ranged_subclass(3)
                .current_ammo_id(BULLETS)
                .item_in_bags(BULLETS, 1_000)
                .build(),
        );
        bot.interface.with_state(|s| {
            s.world_snap.self_.class_id = 1;
            s.world_snap.self_.level = 20;
            s.food_picks.insert((20, 11), playerbot_world::ItemId(FOOD));
        });
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::Maintenance));
        process_commands(&mut bot);
        let events = bot.interface.events();
        assert!(
            events.contains(&playerbot_world::MockEvent::InventoryAddItem {
                item: playerbot_world::ItemId(BULLETS),
                count: 400,
            }),
            "five stacks held, seven is full at level 20: {events:?}"
        );
        assert!(events.contains(&playerbot_world::MockEvent::SetAmmo(BULLETS)));
        assert!(
            events.iter().any(|e| matches!(
                e,
                playerbot_world::MockEvent::InventoryAddItem { item, count }
                    if item.0 == FOOD && *count > 0
            )),
            "and its food: {events:?}"
        );
    }

    /// `travel <place>` on the bot's map is a commanded walk, so a following bot goes too: the travel
    /// subtree that walks `TravelDest` does not run in follow mode, and only a stray world-buff
    /// fallback used to walk it (removed: it walked hurt wild bots into camps).
    #[test]
    fn travel_to_a_named_place_is_a_commanded_walk() {
        let loc = crate::data::named_locations::lookup("stormwind").expect("stormwind is named");
        let mut bot = test_bot();
        bot.interface
            .with_state(|s| s.world_snap.self_.pos.map_id = loc.map);
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::TravelTo(loc)));
        process_commands(&mut bot);
        assert!(matches!(
            bot.bdi.forced_intention,
            Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc { x, y, .. })
                if (x - loc.x).abs() < 0.01 && (y - loc.y).abs() < 0.01
        ));
    }

    #[test]
    fn set_mode_via_command() {
        let mut bot = test_bot();
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::SetMode(
                BehaviorMode::Grind,
            )));
        process_commands(&mut bot);
        assert_eq!(bot.settings.mode, BehaviorMode::Grind);
    }

    /// `come` must sync the mode FLAGS (FOLLOW set, STAY cleared), not just `s.mode` — otherwise the
    /// `ApplyStrategies` flag→mode bridge would revert a `come`d bot to Stay on the next strategy
    /// edit (the "come not sticky" bug fixed by routing `ComeToMe` through `set_behavior_mode`).
    #[test]
    fn come_syncs_follow_flags_over_stay() {
        use crate::bot::settings::{BotStateKind, StrategyFlags};
        let mut bot = test_bot();
        // Start stayed, as `stay` leaves it: STAY flag set, FOLLOW clear.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::SetMode(
                BehaviorMode::Stay,
            )));
        process_commands(&mut bot);
        assert!(
            bot.settings
                .strategies
                .get(BotStateKind::NonCombat)
                .contains(StrategyFlags::STAY)
        );

        // `come` must flip the flags to FOLLOW, clearing STAY, in both mode slots.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::ComeToMe));
        process_commands(&mut bot);
        assert_eq!(bot.settings.mode, BehaviorMode::Follow);
        for state in [BotStateKind::NonCombat, BotStateKind::Combat] {
            let slot = bot.settings.strategies.get(state);
            assert!(
                slot.contains(StrategyFlags::FOLLOW),
                "come should set the FOLLOW flag in {state:?}"
            );
            assert!(
                !slot.contains(StrategyFlags::STAY),
                "come should clear the STAY flag in {state:?}"
            );
        }
    }

    #[test]
    fn blacklist_spell() {
        let mut bot = test_bot();
        let spell = SpellId(100);
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::BlacklistSpell(spell)));
        process_commands(&mut bot);
        assert!(bot.settings.spell_blacklist.contains(&spell));

        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::UnblacklistSpell(
                spell,
            )));
        process_commands(&mut bot);
        assert!(!bot.settings.spell_blacklist.contains(&spell));
    }

    #[test]
    fn guard_sets_position_and_mode() {
        let mut world = MockWorld::default();
        world.set_self(MockUnit {
            pos: BotPosition {
                x: 10.0,
                y: 20.0,
                z: 30.0,
                o: 0.0,
                map_id: 0,
            },
            ..Default::default()
        });
        let mut bot = test_bot_with(world);
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::Guard));
        process_commands(&mut bot);
        assert_eq!(bot.settings.mode, BehaviorMode::Guard);
        assert_eq!(bot.settings.guard_position, Some((10.0, 20.0, 30.0)));
    }

    #[test]
    fn reset_restores_defaults() {
        let mut bot = test_bot();
        bot.settings.mode = BehaviorMode::Grind;
        bot.settings.flee_hp_pct = 0.5;
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::Reset));
        process_commands(&mut bot);
        assert_eq!(bot.settings.mode, BehaviorMode::Follow);
        crate::assert_close(bot.settings.flee_hp_pct, 0.0);
    }

    #[test]
    fn tunable_commands_mutate_settings() {
        let mut bot = test_bot();
        for cmd in [
            BotCommand::SetRange(7.5),
            BotCommand::SetStance(2),
            BotCommand::MaxDps,
            BotCommand::ToggleSaveMana,
            BotCommand::ToggleSelfRes,
            BotCommand::SetCheatFlags(0xF),
            BotCommand::KeepItem(ItemId(42)),
            BotCommand::SetChatChannel {
                channel: ChatChannel::Party,
                on: true,
            },
            BotCommand::SetPreferredRti(Some(8)),
        ] {
            bot.pending_commands
                .lock()
                .push_back(PendingCommand::internal(cmd));
        }
        process_commands(&mut bot);

        assert!((bot.settings.follow_distance - 7.5).abs() < f32::EPSILON);
        assert_eq!(bot.settings.stance, 2);
        assert!(
            bot.settings
                .strategies
                .get(BotStateKind::Combat)
                .contains(StrategyFlags::DPS)
        );
        assert_eq!(bot.settings.reactivity, Reactivity::Aggressive);
        assert!(bot.settings.save_mana > 0);
        assert!(bot.settings.self_res);
        assert_eq!(bot.settings.cheat_flags, 0xF);
        assert!(bot.settings.keep_items.contains(&ItemId(42)));
        assert_eq!(bot.settings.chat_channels, ChatChannel::Party as u32);
        assert_eq!(bot.settings.preferred_rti_icon, Some(8));

        // Unkeep should remove from keep_items.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::UnkeepItem(ItemId(42))));
        process_commands(&mut bot);
        assert!(!bot.settings.keep_items.contains(&ItemId(42)));

        // Toggling chat channel off clears the bit.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::SetChatChannel {
                channel: ChatChannel::Party,
                on: false,
            }));
        process_commands(&mut bot);
        assert_eq!(bot.settings.chat_channels, 0);
    }

    /// reply routing. A command whose `ChatOrigin::lang`
    /// is `LANG_ADDON` must reply via `tell_addon`; a regular whisper must
    /// reply via `tell_player`. Locks in the behavior that Mangosbot's UI
    /// round-trips depend on (addon queries must not leak as whispers into
    /// the player's chat frame).
    #[test]
    fn reply_routes_by_origin() {
        clear_reply_sinks();
        let mut bot = test_bot_with_recorder();

        // Addon-origin query (`#a co ?`) — should land on the addon sink.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::external(
                0xABCD,
                SecurityLevel::AllowAll,
                ChatOrigin::new(2 /* CHAT_MSG_PARTY */, LANG_ADDON),
                BotCommand::ApplyStrategies {
                    state: BotStateKind::Combat,
                    add: StrategyFlags::NONE,
                    remove: StrategyFlags::NONE,
                    toggle: StrategyFlags::NONE,
                    query: true,
                },
            ));

        // Whisper-origin query — should land on the whisper sink.
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::external(
                0x1234,
                SecurityLevel::AllowAll,
                ChatOrigin::new(6 /* CHAT_MSG_WHISPER */, 0 /* LANG_UNIVERSAL */),
                BotCommand::ApplyStrategies {
                    state: BotStateKind::Combat,
                    add: StrategyFlags::NONE,
                    remove: StrategyFlags::NONE,
                    toggle: StrategyFlags::NONE,
                    query: true,
                },
            ));

        process_commands(&mut bot);

        let addon = ADDONED.lock().clone();
        let whispers = WHISPERED.lock().clone();

        assert_eq!(
            addon.len(),
            1,
            "addon-origin query should reply on addon wire"
        );
        assert_eq!(addon.first().map(|e| e.0), Some(0xABCD));
        assert!(
            addon
                .first()
                .is_some_and(|e| e.1.starts_with("Combat Strategies:")),
            "payload should carry the Mangosbot query prefix verbatim, got {:?}",
            addon.first().map(|e| &e.1)
        );

        assert_eq!(whispers.len(), 1, "whisper-origin query should whisper");
        assert_eq!(whispers.first().map(|e| e.0), Some(0x1234));
        assert!(
            whispers
                .first()
                .is_some_and(|e| e.1.starts_with("Combat Strategies:"))
        );
    }

    #[test]
    fn heal_threshold_set() {
        let mut bot = test_bot();
        bot.pending_commands
            .lock()
            .push_back(PendingCommand::internal(BotCommand::SetHealThreshold(0.70)));
        process_commands(&mut bot);
        assert!((bot.settings.heal_party_threshold - 0.70).abs() < f32::EPSILON);
    }
}
