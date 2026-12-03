//! GM chat commands — the dot-prefixed messages (`.additem 2589 20`) a flagged account can
//! issue in-world. Names, argument shapes, and security tiers match the reference's command
//! table. **Scope is world state only**: account and server administration are deliberately
//! absent — they are managed outside the client (see the M4.gm task scope).
//!
//! upstream: classic/src/game/Chat/Chat.cpp (`commandTable`) and the `Level*.cpp` handlers;
//! this module is the pure parse layer, the map task executes.

/// The GM tiers (`realm.account.security_level`, read-only in-game).
/// upstream: Common.h `AccountTypes`.
pub mod security {
    /// `SEC_PLAYER` — the baseline tier (self-only commands like `.wr`).
    pub const PLAYER: u8 = 0;
    /// `SEC_MODERATOR`.
    pub const MODERATOR: u8 = 1;
    /// `SEC_GAMEMASTER`.
    pub const GAMEMASTER: u8 = 2;
    /// `SEC_ADMINISTRATOR`.
    pub const ADMINISTRATOR: u8 = 3;
    /// `SEC_CONSOLE` — above every in-game tier. Upstream gives it to the server console and RA;
    /// this port's equivalent is the admin gRPC `RunGmCommand`, which bypasses the per-character
    /// gate entirely (`MapState::run_gm_command_by_admin`). A leaf at this tier is therefore
    /// operator-only: `.character deleted list`/`delete`/`old` typed in chat answer "There is no
    /// such command." for every GM, exactly as upstream's `FindCommand` skips them.
    pub const CONSOLE: u8 = 4;
}

/// One first-level row of the port's command table: the name a dot-command starts with, the
/// `SEC_*` tier that row carries upstream, and whether it fans out into sub-commands.
///
/// This is the table `.commands` and `.help` walk, and — because [`parse`] refuses any head that
/// is not in it — the single place a top-level command name exists. A leaf's own tier still comes
/// from [`GmCommand::required_level`]: upstream gates a leaf on its own `SEC_*` and a parent row's
/// tier never gates anything (`FindCommand` skips `isAvailable` for an entry with children), so
/// `security` here is only what decides whether the name is *listed*, exactly as
/// `ShowHelpForSubCommands` uses it.
///
/// upstream: classic/src/game/Chat/Chat.cpp `getCommandTable` (`commandTable`'s first level) +
/// `ChatHandler::ShowHelpForSubCommands`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandRow {
    /// The command name, without the leading dot.
    pub name: &'static str,
    /// The `SEC_*` tier `commandTable` gives this row — the listing filter, not the leaf gate.
    pub security: u8,
    /// Whether the row owns a sub-command table (rendered with a trailing `...` in the listing).
    pub has_subcommands: bool,
    /// Whether `.commands`/`.help` list it. `false` only for `mod`, which is not a row of its own
    /// upstream — `hasStringAbbr` accepts any unambiguous prefix of `modify`, so the port spells
    /// the one abbreviation people actually type as an explicit head.
    pub listed: bool,
}

/// A listed first-level row.
const fn row(name: &'static str, security: u8, has_subcommands: bool) -> CommandRow {
    CommandRow {
        name,
        security,
        has_subcommands,
        listed: true,
    }
}

/// Every top-level command name [`parse`] accepts, with the tier and shape its `commandTable` row
/// carries. In `commandTable` order where a row exists; the handful with no upstream row of their
/// own are called out individually.
///
/// upstream: classic/src/game/Chat/Chat.cpp `getCommandTable` (`commandTable`, Chat.cpp:906-1023)
pub const COMMAND_TABLE: &[CommandRow] = &[
    // ---- SEC_PLAYER ----
    row("commands", security::PLAYER, false),
    row("combat", security::PLAYER, true),
    row("dismount", security::PLAYER, false),
    row("gm", security::PLAYER, true),
    row("help", security::PLAYER, false),
    row("movement", security::PLAYER, true),
    row("save", security::PLAYER, false),
    // `{ "server", SEC_PLAYER, true, nullptr, "", serverCommandTable }` — the head row is
    // player-facing; only its administration leaves (`shutdown`, `restart`, `set`, `plimit`, …)
    // carry SEC_ADMINISTRATOR, and those are out of this port's scope.
    row("server", security::PLAYER, true),
    row("start", security::PLAYER, false),
    row("wr", security::PLAYER, false),
    // ---- SEC_MODERATOR ----
    row("announce", security::MODERATOR, false),
    row("appear", security::MODERATOR, false),
    row("channel", security::MODERATOR, true),
    // `{ "debug", SEC_MODERATOR, true, nullptr, "", debugCommandTable }` (Chat.cpp:924) — the head
    // row is what lists the family; its leaves span SEC_MODERATOR (`play *`, `areatriggers`) to
    // SEC_CONSOLE (`spellcheck`), and each leaf's own column is the gate. Only `bg` is ported so
    // far; see `DebugCommand` for what the rest of the table costs.
    row("debug", security::MODERATOR, true),
    row("go", security::MODERATOR, true),
    row("goname", security::MODERATOR, false),
    row("gps", security::MODERATOR, false),
    row("groupgo", security::MODERATOR, false),
    row("learn", security::MODERATOR, true),
    row("lookup", security::MODERATOR, true),
    row("modify", security::MODERATOR, true),
    // `.mount <display>` is this port's display-id mount (the `.modify mount` neighbour); it takes
    // that row's tier.
    row("mount", security::MODERATOR, false),
    row("mute", security::MODERATOR, false),
    row("namego", security::MODERATOR, false),
    row("notify", security::MODERATOR, false),
    row("npc", security::MODERATOR, true),
    row("recall", security::MODERATOR, false),
    row("saveall", security::MODERATOR, false),
    // `{ "send", SEC_MODERATOR, true, nullptr, "", sendCommandTable }` (Chat.cpp:1001) — the row's
    // own tier is what lists it; only its `mail` leaf is actually SEC_MODERATOR, the rest are
    // SEC_ADMINISTRATOR.
    row("send", security::MODERATOR, true),
    row("summon", security::MODERATOR, false),
    row("taxicheat", security::MODERATOR, false),
    row("tele", security::MODERATOR, true),
    row("unmute", security::MODERATOR, false),
    row("whispers", security::MODERATOR, false),
    // ---- SEC_GAMEMASTER ----
    row("bg", security::GAMEMASTER, true),
    // Upstream's `{ "bot", SEC_PLAYER }` is a player-facing alt-controller; this port's `.bot`
    // also carries the GM roster and AHbot operations upstream splits into `.rndbot`/`.ahbot`
    // (both SEC_GAMEMASTER), so the whole family sits at the strongest tier it exposes.
    row("bot", security::GAMEMASTER, true),
    // `{ "character", SEC_GAMEMASTER, true, nullptr, "", characterCommandTable }` (Chat.cpp:922).
    // Its `rename`/`reputation` leaves are SEC_GAMEMASTER; the `deleted` sub-table is SEC_CONSOLE
    // apart from `restore` (SEC_ADMINISTRATOR), so the row's own tier still lists it here.
    row("character", security::GAMEMASTER, true),
    row("demorph", security::GAMEMASTER, false),
    row("event", security::GAMEMASTER, true),
    row("gobject", security::GAMEMASTER, true),
    row("guid", security::GAMEMASTER, false),
    row("guild", security::GAMEMASTER, true),
    row("honor", security::GAMEMASTER, true),
    row("itemmove", security::GAMEMASTER, false),
    row("kick", security::GAMEMASTER, false),
    // `{ "loot", SEC_GAMEMASTER, true, nullptr, "", lootCommandTable }` (Chat.cpp:1014).
    row("loot", security::GAMEMASTER, true),
    // `.morph <display>` is this port's spelling of `.modify morph`.
    row("morph", security::GAMEMASTER, false),
    row("pet", security::GAMEMASTER, true),
    row("pinfo", security::GAMEMASTER, false),
    row("pool", security::GAMEMASTER, true),
    row("repairitems", security::GAMEMASTER, false),
    row("testing", security::GAMEMASTER, true),
    // `{ "tickets", SEC_GAMEMASTER, false, nullptr, "", ticketsCommandTable }` (Chat.cpp:994).
    // Ticket *resolution* lives in the web portal, so only the `queue` leaf (SEC_ADMINISTRATOR) is
    // ported — it is the switch that closes the in-game help queue, which nothing else can do.
    row("tickets", security::GAMEMASTER, true),
    row("trigger", security::GAMEMASTER, true),
    row("waterwalk", security::GAMEMASTER, false),
    row("wp", security::GAMEMASTER, true),
    // ---- SEC_ADMINISTRATOR ----
    row("additem", security::ADMINISTRATOR, false),
    row("additemset", security::ADMINISTRATOR, false),
    row("auction", security::ADMINISTRATOR, true),
    row("aura", security::ADMINISTRATOR, false),
    row("bank", security::ADMINISTRATOR, false),
    row("cast", security::ADMINISTRATOR, false),
    row("cooldown", security::ADMINISTRATOR, true),
    row("damage", security::ADMINISTRATOR, false),
    row("die", security::ADMINISTRATOR, false),
    row("distance", security::ADMINISTRATOR, false),
    row("explorecheat", security::ADMINISTRATOR, false),
    row("hidearea", security::ADMINISTRATOR, false),
    row("instance", security::ADMINISTRATOR, true),
    // `.kill` has no upstream row; it is `.die` applied to a selection and takes that tier.
    row("kill", security::ADMINISTRATOR, false),
    row("levelup", security::ADMINISTRATOR, false),
    row("linkgrave", security::ADMINISTRATOR, false),
    row("link", security::ADMINISTRATOR, true),
    row("list", security::ADMINISTRATOR, true),
    row("los", security::ADMINISTRATOR, false),
    row("maxskill", security::ADMINISTRATOR, false),
    row("neargrave", security::ADMINISTRATOR, false),
    row("quest", security::ADMINISTRATOR, true),
    row("reset", security::ADMINISTRATOR, true),
    row("respawn", security::ADMINISTRATOR, false),
    row("revive", security::ADMINISTRATOR, false),
    // `.scourge on|off` is this port's spelling of `.worldstate scourgeinvasion`.
    row("scourge", security::ADMINISTRATOR, false),
    row("setskill", security::ADMINISTRATOR, false),
    row("showarea", security::ADMINISTRATOR, false),
    row("stable", security::ADMINISTRATOR, false),
    row("unaura", security::ADMINISTRATOR, false),
    row("unlearn", security::ADMINISTRATOR, false),
    row("wchange", security::ADMINISTRATOR, false),
    row("worldstate", security::ADMINISTRATOR, true),
    // ---- not a row of its own ----
    CommandRow {
        name: "mod",
        security: security::MODERATOR,
        has_subcommands: true,
        listed: false,
    },
];

/// The first-level row `name` names, or `None` when no command starts with it.
#[must_use]
pub fn command_row(name: &str) -> Option<&'static CommandRow> {
    COMMAND_TABLE.iter().find(|row| row.name == name)
}

/// The `.wp` editing leaves.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpAddCommand` (:2861) /
/// `HandleWpModifyCommand` (:3036) / `HandleWpExportCommand` (:3458)
#[derive(Debug, Clone, PartialEq)]
pub enum WpCommand {
    /// `.wp add [dbGuid [pathId [origin]]]` — inserts a node after the selected marker, or appends
    /// to the named path when nothing is selected.
    Add {
        /// The spawn whose path to append to, when no marker is selected.
        db_guid: Option<u32>,
        /// The path id (entry origin only).
        path_id: u32,
        /// The path origin: `1` guid, `2` entry. Anything else is refused.
        origin: Option<u32>,
    },
    /// `.wp modify <sub>` — edits the node under the selected marker.
    Modify(WpModify),
    /// `.wp export <file> [dbGuid [pathId [origin]]]` — writes the path out as SQL.
    Export {
        /// The destination file NAME. Resolved inside the configured export directory; a name with
        /// a separator, a `..` or an absolute path is refused.
        file: String,
        /// The spawn whose path to export, when no marker is selected.
        db_guid: Option<u32>,
        /// The path id (entry origin only).
        path_id: u32,
        /// The path origin: `1` guid, `2` entry.
        origin: Option<u32>,
    },
}

/// The `.wp modify` sub-verbs. Each edits the node the selected marker stands on.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpModifyCommand` (:3036)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WpModify {
    /// `.wp modify waittime <ms>` — the pause the creature holds at this node.
    WaitTime(u32),
    /// `.wp modify scriptid <id>` — the `dbscripts_on_creature_movement` id fired on arrival.
    ScriptId(u32),
    /// `.wp modify orientation <ori>` — the facing to hold on arrival.
    Orientation(f32),
    /// `.wp modify del` — removes the node.
    Del,
    /// `.wp modify move` — moves the node to the GM's own position.
    Move,
}

/// The `.wp show` sub-verbs.
///
/// `on` / `off` place and clear the marker set; `info` reads one selected marker's node back;
/// `first` / `last` add a single marker at one end of the path. `info`, `first` and `last` are the
/// three upstream sub-verbs this port had not implemented.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleWpShowCommand` (:3252-3455)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpShow {
    /// `.wp show on` — a marker on every node of the selected creature's path, replacing any
    /// already standing. The markers are what the editing leaves select against.
    /// upstream: `HandleWpShowCommand`'s `on` sub-verb.
    On,
    /// `.wp show off` — clears the selected creature's markers.
    /// upstream: `HandleWpShowCommand`'s `off` sub-verb.
    Off,
    /// `.wp show info` — prints the selected MARKER's own node: its path, node id, wait time,
    /// script id and facing. Requires a marker selected, not a creature.
    /// upstream: `HandleWpShowCommand`'s `info` sub-verb.
    Info,
    /// `.wp show first` — one marker at the path's first node. Deliberately does NOT clear the
    /// existing set, unlike `on`: it adds a marker to markers already standing.
    /// upstream: `HandleWpShowCommand`'s `first` sub-verb.
    First,
    /// `.wp show last` — one marker at the path's last node. Same non-clearing behaviour as
    /// `first`. upstream: `HandleWpShowCommand`'s `last` sub-verb.
    Last,
}

/// A parsed GM command. One variant per supported reference command; the executor resolves
/// "the selected unit or self" targeting where the reference does.
#[derive(Debug, Clone, PartialEq)]
pub enum GmCommand {
    /// `.additem <entry|[link]> [count]` — upstream: `HandleAddItemCommand`. A negative `count`
    /// removes that many of the item from the target instead of adding (the reference's `count < 0`
    /// `DestroyItemCount` branch).
    AddItem {
        /// `item_template` entry.
        entry: u32,
        /// Stack count (default 1); negative removes rather than adds.
        count: i32,
    },
    /// `.modify <what> <value>` — the modify family. upstream: `modifyCommandTable`.
    Modify(Modify),
    /// `.commands` — lists every command available at the caller's tier. upstream:
    /// `HandleCommandsCommand` → `ShowHelpForCommand(getCommandTable(), "")`.
    Commands,
    /// `.help [command]` — the help line for one command, or (with no argument) the same list
    /// `.commands` prints. The port's command table is flat (first-level rows only), so a named
    /// parent reports "no help" rather than listing its sub-commands. upstream:
    /// `HandleHelpCommand`.
    Help {
        /// The command name asked about, or `None` for the bare `.help`.
        topic: Option<String>,
    },
    /// `.guild <create|invite|uninvite|rank|delete>` — GM guild management, operating on the
    /// issuer's own guild. upstream: `guildCommandTable` (`HandleGuild*Command`).
    Guild(GuildGmAction),
    /// `.bot <self|add|remove|init|list|<factory-op> <name>>` — drive the server-side playerbots on
    /// demand. `self` toggles AI on the issuer's own character (handled in-map); the rest are routed
    /// to the bot manager thread via the [`BotControl`](crate::bot_host::BotControl) seam, with the
    /// outcome (login result / roster / op applied) arriving asynchronously as a system message.
    /// upstream: `PlayerbotMgr::HandlePlayerbotMgrCommand` + `PlayerbotHolder::ProcessBotCommand`.
    Bot(BotAction),
    /// `.levelup [levels]` — upstream: `HandleLevelUpCommand`. A negative `levels` lowers the
    /// target's level instead (the reference's signed `addlevel`), floored at level 1.
    LevelUp {
        /// Levels to add (default 1); negative lowers the level.
        levels: i32,
    },
    /// `.learn <spell>` — upstream: `HandleLearnCommand`.
    Learn {
        /// Spell id to teach.
        spell: u32,
    },
    /// `.unlearn <spell>` — upstream: `HandleUnLearnCommand`.
    Unlearn {
        /// Spell id to remove.
        spell: u32,
    },
    /// `.setskill <skill> <value> [max]` — upstream: `HandleSetSkillCommand`.
    SetSkill {
        /// Skill line id.
        skill: u16,
        /// New current value.
        value: u16,
        /// New cap (defaults to the current one).
        max: Option<u16>,
    },
    /// `.gm [on|off]` — toggles GM mode (invulnerable, ignored by aggro, cannot enter
    /// combat); bare `.gm` reports the current state. upstream: `HandleGMCommand`.
    GmMode {
        /// `Some(state)` to set, `None` to report.
        on: Option<bool>,
    },
    /// `.gm chat [on|off]` — the `<GM>` chat badge (`PLAYER_EXTRA_GM_CHAT`). Distinct from `.gm`
    /// mode: it changes nothing but how the caster's chat lines are tagged. Bare reports the
    /// current state. upstream: `HandleGMChatCommand` → `Player::SetGMChat`.
    GmChat {
        /// `Some(state)` to set, `None` to report.
        on: Option<bool>,
    },
    /// `.gm unkillable [on|off]` — death prevention: the caster still fights and takes damage,
    /// but no blow can drop them below 1 HP (an INSTAKILL still kills them). Distinct from
    /// `.gm` mode, which removes the GM from combat entirely. Bare reports the current state.
    /// upstream: `HandleGMUnkillableCommand` → `Player::SetDeathPrevention`.
    GmUnkillable {
        /// `Some(state)` to set, `None` to report.
        on: Option<bool>,
    },
    /// `.gm fly [on|off]` — flight. Vanilla 1.12 has no flight opcode, so this is a faithful
    /// no-op that reports it is unavailable (classic's own handler is a `[-ZERO]` stub).
    /// upstream: `HandleGMFlyCommand`.
    GmFly {
        /// The requested state (ignored — flight is unsupported on the 1.12 wire).
        on: Option<bool>,
    },
    /// `.gm mountup [<displayid>|target|fast|slow]` — mounts the GM: on an explicit display id
    /// (one `CreatureDisplayInfo.dbc` knows, else "Incorrect values."), on the selected creature's
    /// model (else "No creatures found!"), or — bare, `fast` or `slow` — on a random unusual mount,
    /// as `.modify mount` does for a selected player. upstream: `HandleGMMountUpCommand` →
    /// `Unit::Mount` / `ModifyMountCommandHelper`.
    GmMountUp {
        /// Where the mount display id comes from.
        source: GmMountSource,
    },
    /// `.gm setview` — binds the GM's camera to the selected unit (self if nothing is selected
    /// resolves to an error). upstream: `HandleSetViewCommand` → `Camera::SetView`.
    GmSetView,
    /// `.gm ingame` — lists the GMs currently online. upstream: `HandleGMListIngameCommand`.
    GmIngame,
    /// `.gm list` — lists every account with a GM security level. upstream:
    /// `HandleGMListFullCommand`.
    GmList,
    /// `.reset <talents|stats|level|honor|spells|taxinodes|mods|all>` — the reset family.
    /// upstream: `resetCommandTable`.
    Reset(ResetCommand),
    /// `.learn all_gm|all_lang|all_mytalents` — bulk-learn a fixed spell set. upstream: the
    /// `HandleLearnAll*Command` family.
    LearnAll(LearnAll),
    /// `.honor show` — the honor family (read-only for now). upstream: `honorCommandTable`.
    Honor(HonorCommand),
    /// `.server info|motd` — the two `SEC_PLAYER` leaves of `serverCommandTable`. upstream:
    /// classic/src/game/Chat/Chat.cpp `serverCommandTable` (:797, :799).
    Server(ServerCommand),
    /// `.gm visible [on|off]` — hides the GM from ordinary players (they get an object-destroy);
    /// other GMs still see them, and hiding forces GM mode on. Bare reports the current state.
    /// upstream: `HandleGMVisibleCommand` → `Player::SetGMVisible` (`PLAYER_EXTRA_GM_INVISIBLE`).
    GmVisible {
        /// `Some(true)` to be visible, `Some(false)` to hide, `None` to report.
        on: Option<bool>,
    },
    /// `.die` (selection or self) — upstream: `HandleDieCommand`.
    Die,
    /// `.wchange <type> <grade>` — forces the caster's zone weather. `type` is a `WeatherType`
    /// (0 fine, 1 rain, 2 snow, 3 storm); `grade` is the 0..1 intensity. upstream:
    /// `HandleChangeWeatherCommand`.
    Weather {
        /// The `WeatherType` value (`0..=3`).
        weather_type: u32,
        /// The intensity, clamped to `0.0..=1.0`.
        grade: f32,
    },
    /// `.cast <spell> [triggered]` — you cast the spell at the current selection (yourself if
    /// none): a full cast with its checks, cast bar and cost, unless `triggered`.
    /// upstream: `HandleCastCommand`.
    Cast {
        /// The spell id to cast.
        spell: u32,
        /// The literal `triggered` suffix: cast with no cost, cast time or requirement checks.
        triggered: bool,
    },
    /// `.cast back <spell> [triggered]` — the SELECTED CREATURE turns to face you and casts the
    /// spell AT you. upstream: `HandleCastBackCommand`.
    CastBack {
        /// The spell id the creature casts.
        spell: u32,
        /// The literal `triggered` suffix: cast with no cost, cast time or requirement checks.
        triggered: bool,
    },
    /// `.cast dist <spell> <dist> [triggered]` — you cast the spell at a ground point `dist` yards
    /// straight ahead. upstream: `HandleCastDistCommand`.
    CastDist {
        /// The spell id to cast.
        spell: u32,
        /// How far ahead the ground point sits.
        distance: f32,
        /// The literal `triggered` suffix: cast with no cost, cast time or requirement checks.
        triggered: bool,
    },
    /// `.cast self <spell> [triggered]` — the SELECTED UNIT casts the spell on ITSELF (you, when
    /// nothing is selected). upstream: `HandleCastSelfCommand`.
    CastSelf {
        /// The spell id the selected unit casts on itself.
        spell: u32,
        /// The literal `triggered` suffix: cast with no cost, cast time or requirement checks.
        triggered: bool,
    },
    /// `.cast target <spell> [triggered]` — the SELECTED CREATURE turns to face you and casts the
    /// spell at its OWN current victim. upstream: `HandleCastTargetCommand`.
    CastTarget {
        /// The spell id the creature casts at its victim.
        spell: u32,
        /// The literal `triggered` suffix: cast with no cost, cast time or requirement checks.
        triggered: bool,
    },
    /// `.revive` — upstream: `HandleReviveCommand`.
    Revive,
    /// `.cooldown [spell]` — clears one or all. upstream: `HandleCooldownClearCommand`.
    ClearCooldowns {
        /// A single spell to clear (`None` = all).
        spell: Option<u32>,
    },
    /// `.cooldown list` — dumps the selected unit's live cooldowns (global, per-spell and
    /// per-category) with the time left on each. upstream: `HandleCooldownListCommand` →
    /// `WorldObject::PrintCooldownList`.
    CooldownList,
    /// `.cooldown clearclientside` — re-sends the selected PLAYER's cooldown clears to their client
    /// WITHOUT touching the server's own timers, so a client that has drifted out of step is
    /// resynchronised. upstream: `HandleCooldownClearClientSideCommand` →
    /// `Player::RemoveAllCooldowns(true)`.
    CooldownClearClientSide,
    /// `.repairitems` — upstream: `HandleRepairitemsCommand`.
    RepairItems,
    /// `.waterwalk <on|off>` (selection or self) — toggles water walking on the unit. upstream:
    /// `HandleWaterwalkCommand` → `Unit::SetWaterWalk`.
    WaterWalk {
        /// `true` to walk on water, `false` to stop.
        on: bool,
    },
    /// `.itemmove <src> <dst>` — moves an item between two backpack slots. upstream:
    /// `HandleItemMoveCommand`.
    ItemMove {
        /// Source slot in the backpack.
        src: u8,
        /// Destination slot in the backpack.
        dst: u8,
    },
    /// `.bags` — grants the four standard bags to the caller. upstream: `HandleBagsCommand`.
    Bags,
    /// `.additemset <id>` — grants every item belonging to an item set. upstream:
    /// `HandleAddItemSetCommand`.
    AddItemSet {
        /// The `item_template.itemset` id.
        set_id: u32,
    },
    /// `.bank` — opens the caller's own bank window. upstream: `HandleBankCommand`.
    Bank,
    /// `.pet levelloyalty [count]` — raises the caller's active hunter pet `count` loyalty ranks
    /// (default 1), stopping at Best Friend. upstream: `HandlePetLevelLoyaltyCommand` →
    /// `ExtractOptUInt32(&args, levelupCount, 1)`.
    PetLevelLoyalty {
        /// How many loyalty ranks to grant.
        count: u32,
    },
    /// `.stable` — opens the caller's own stable window. upstream: `HandleStableCommand`.
    Stable,
    /// `.linkgrave <id> [alliance|horde]` — links a graveyard to the caller's current zone.
    /// upstream: `HandleLinkGraveCommand`.
    LinkGrave {
        /// The `world_safe_locs` id to link.
        loc_id: u32,
        /// Faction restriction: `0` any, `469` alliance, `67` horde.
        faction: u32,
    },
    /// `.neargrave` — reports the nearest linked graveyard to the caller. upstream:
    /// `HandleNearGraveCommand`.
    NearGrave,
    /// `.showarea <area>` — lights an area's exploration bit for the caller. upstream:
    /// `HandleShowAreaCommand`.
    ShowArea {
        /// `AreaTable.dbc` id.
        area: u32,
    },
    /// `.hidearea <area>` — clears an area's exploration bit for the caller. upstream:
    /// `HandleHideAreaCommand`.
    HideArea {
        /// `AreaTable.dbc` id.
        area: u32,
    },
    /// `.gps` — position/zone readout. upstream: `HandleGPSCommand`.
    Gps,
    /// `.go xyz <x> <y> <z> [mapid]` (and the bare `.go <x> <y> <z> [mapid]`) — z is REQUIRED and
    /// the optional map id defaults to the caster's; a battleground map id is refused.
    /// upstream: `HandleGoXYZCommand` / `HandleGoCommand`.
    GoXyz {
        /// Destination x.
        x: f32,
        /// Destination y.
        y: f32,
        /// Destination z.
        z: f32,
        /// Destination map (`None` = the caster's current map).
        map: Option<u32>,
    },
    /// `.go xy <x> <y> [mapid]` — as `.go xyz` but with no z: the caster lands on the
    /// destination's ground (or water) level.
    /// upstream: `HandleGoXYCommand` (`HandleGoHelper` with a null `zPtr`).
    GoXy {
        /// Destination x.
        x: f32,
        /// Destination y.
        y: f32,
        /// Destination map (`None` = the caster's current map).
        map: Option<u32>,
    },
    /// `.go zonexy <x> <y> [areaid]` — the two 0..100 client-map coordinates of a zone, converted
    /// to world coordinates by that zone's `WorldMapArea.dbc` box. The area defaults to the
    /// caster's current zone. upstream: `HandleGoZoneXYCommand` → `Zone2MapCoordinates`.
    GoZoneXy {
        /// The zone-local x, 0..100.
        x: f32,
        /// The zone-local y, 0..100.
        y: f32,
        /// `AreaTable.dbc` area id (`None` = the caster's current zone).
        area: Option<u32>,
    },
    /// `.go graveyard <id>` — teleport to a `world_safe_locs` row. upstream:
    /// `HandleGoGraveyardCommand`.
    GoGraveyard {
        /// The `world_safe_locs` id.
        id: u32,
    },
    /// `.go creature <guid>` / `.go object <guid>` — teleport to a spawn's location.
    /// upstream: `HandleGoCreatureCommand` / `HandleGoObjectCommand`.
    GoSpawn {
        /// `true` = a gameobject spawn, `false` = a creature spawn.
        object: bool,
        /// The spawn's low guid.
        guid: u32,
    },
    /// `.go taxinode <id>` — teleport to a flight master's node position. upstream:
    /// `HandleGoTaxinodeCommand` (`TaxiNodes.dbc`).
    GoTaxinode {
        /// `TaxiNodes.dbc` id.
        node: u32,
    },
    /// `.go trigger <id>` — teleport to an area trigger's location. upstream:
    /// `HandleGoTriggerCommand` (`AreaTrigger.dbc`).
    GoTrigger {
        /// `AreaTrigger.dbc` id.
        id: u32,
    },
    /// `.go grid <gx> <gy>` — teleport to the centre of a map grid cell on the current map.
    /// upstream: `HandleGoGridCommand`.
    GoGrid {
        /// Grid x coordinate.
        gx: f32,
        /// Grid y coordinate.
        gy: f32,
    },
    /// `.go warp <x|y|z|o> <value>` — nudge the caster relative to their current position/facing.
    /// upstream: `HandleGoWarpCommand`.
    GoWarp {
        /// Which axis to nudge.
        axis: WarpAxis,
        /// The signed distance (or, for `o`, degrees).
        value: f32,
    },
    /// `.go next [<guid> <isgo>]` — teleport to the next spawn by db guid. With no args it continues
    /// from the caller's last `.go creature`/`.go object`/`.go next` cursor; with `<guid> <isgo>` it
    /// seeds the cursor (`isgo` non-zero = a game object) and scans from there. upstream:
    /// `HandleGoNextCommand`.
    GoNext {
        /// `Some((guid, is_gameobject))` to seed the cursor, `None` to continue from the last one.
        cursor: Option<(u32, bool)>,
    },
    /// `.cometome` — the selected creature walks to the GM (a movement, not a teleport). upstream:
    /// `HandleComeToMeCommand` → `MotionMaster::MovePoint`.
    ComeToMe,
    /// `.recall` — teleports the caller back to their pre-teleport position. upstream:
    /// `HandleRecallCommand`.
    Recall,
    /// `.tele <name>` — a `game_tele` location. upstream: `HandleTeleCommand`.
    Tele {
        /// The location name (case-insensitive).
        name: String,
    },
    /// `.tele group <name>` — teleport every member of the caller's group to a `game_tele`
    /// location. upstream: `HandleTeleGroupCommand`.
    TeleGroup {
        /// The location name (case-insensitive).
        name: String,
    },
    /// `.tele add <name>` — records the caller's exact position as a new `game_tele` row under
    /// `name`. Writes to the content database. upstream: `HandleTeleAddCommand`.
    TeleAdd {
        /// The new location's name (refused if a location already matches it).
        name: String,
    },
    /// `.tele del <name>` — deletes the `game_tele` row whose name matches exactly (no prefix
    /// match, unlike the lookup). Writes to the content database. upstream:
    /// `HandleTeleDelCommand`.
    TeleDel {
        /// The location name (case-insensitive, but exact).
        name: String,
    },
    /// `.tele name [player] <location>` — teleports another character, online or offline, to a
    /// `game_tele` location. An offline character's saved position is rewritten in place.
    /// upstream: `HandleTeleNameCommand`.
    TeleName {
        /// The character to move; `None` moves the caller's selection (or the caller).
        player: Option<String>,
        /// The location name (case-insensitive).
        name: String,
    },
    /// `.channel list [max] [static]` — the custom channels on the caller's faction side, busiest
    /// first, capped at `max` (default 10). The `static` literal flips the filter from ordinary
    /// custom channels to converted ones; built-ins are never listed either way. upstream:
    /// `HandleChannelListCommand`.
    ChannelList {
        /// Row cap (default 10).
        max: u32,
        /// List STATIC channels instead of ordinary custom ones.
        statics: bool,
    },
    /// `.channel static <name> <on|off>` — converts a custom channel to or from static: nobody
    /// owns it, joining and leaving stop reassigning an owner, moderation and announcements are
    /// switched off, and it outlives its last member. Refused while the channel has a password.
    /// upstream: `HandleChannelStaticCommand`.
    ChannelStatic {
        /// The channel name (case-insensitive).
        name: String,
        /// `on` converts to static, `off` back.
        state: bool,
    },
    /// `.trigger [<id>]` — prints one `AreaTrigger.dbc` volume: where it is, how far away, its
    /// tavern/quest flags, and — when `areatrigger_teleport` has a row for it — the destination and
    /// every level/item/quest requirement it gates on. With no id it picks the nearest trigger on
    /// the caller's map. upstream: `HandleTriggerCommand`.
    Trigger {
        /// `AreaTrigger.dbc` id, or `None` for "the nearest one on this map".
        id: Option<u32>,
    },
    /// `.trigger active` — every area-trigger volume the caller is standing inside, geometry and
    /// all. upstream: `HandleTriggerActiveCommand`.
    TriggerActive,
    /// `.trigger near [distance]` — the area triggers, and the teleport *destinations* of area
    /// triggers, within `distance` yards (2D) of the caller on this map. upstream:
    /// `HandleTriggerNearCommand`.
    TriggerNear {
        /// Search radius in yards (default 10).
        distance: f32,
    },
    /// `.list <areatriggers|auras|creature|item|object|talents>` — the read-only content
    /// inventories. upstream: `listCommandTable`.
    List(ListCommand),
    /// `.link <add|remove|edit|toggle|check>` — `creature_linking` administration.
    /// upstream: `linkCommandTable`.
    Link(LinkCommand),
    /// `.instance <listbinds|unbind|stats|savedata>` — dungeon/raid binding administration.
    /// upstream: `instanceCommandTable`.
    Instance(InstanceCommand),
    /// `.worldstate <wareffort|scourgeinvasion|variables|set>` — the world-event and per-map
    /// world-state variable administration. upstream: `worldStateTable`.
    WorldState(WorldStateCommand),
    /// `.auction item …` — the auction-house administration family. upstream:
    /// `auctionCommandTable`.
    Auction(AuctionCommand),
    /// `.groupgo <name>` — summon every member of the named player's group to the caller's
    /// position. upstream: `HandleGroupgoCommand`.
    GroupGo {
        /// A character on the group to summon.
        name: String,
    },
    /// `.quest <sub> <id>` — the quest family. upstream: `questCommandTable`.
    Quest(QuestCommand),
    /// `.respawn` — respawns nearby dead creatures. upstream: `HandleRespawnCommand`.
    Respawn,
    /// `.aura <spell>` (selection or self) — upstream: `HandleAuraCommand`.
    Aura {
        /// Spell whose aura effects apply.
        spell: u32,
    },
    /// `.unaura <spell>` (selection or self) — upstream: `HandleUnAuraCommand`.
    Unaura {
        /// Spell whose aura is removed.
        spell: u32,
    },
    /// `.npc <sub>` — the npc family. upstream: `npcCommandTable`.
    Npc(NpcCommand),
    /// `.gobject <sub>` — the game-object family. upstream: `gobjectCommandTable`.
    Gobject(GobjectCommand),
    /// `.wp` (selection) — the creature's waypoint path readout (inspection only).
    /// upstream: the `wp` table's show flavor.
    WpInfo,
    /// `.wp show <on|off|info|first|last>` — the marker sub-verbs of upstream's `show` leaf.
    /// upstream: `HandleWpShowCommand` over `VISUAL_WAYPOINT`.
    WpShow(WpShow),
    /// `.wp <add|modify|export>` — the three editing leaves.
    /// upstream: `wpCommandTable`'s `add` / `modify` / `export` rows.
    Wp(WpCommand),
    /// `.lookup <kind> <text>` — content searches. upstream: the `lookup` command table.
    Lookup {
        /// What to search.
        kind: LookupKind,
        /// Case-insensitive name fragment.
        query: String,
    },
    /// `.lookup account <email|ip|name> <pattern> [limit]` — the accounts whose email, last logon
    /// IP or username contains `pattern`, newest logon first, each with its in-world character (or
    /// `[OFFLINE]`); `.lookup account all` lists every account that ever logged on, up to 1000.
    /// upstream: `lookupAccountCommandTable` →
    /// `HandleLookupAccount{Email,Ip,Name,All}Command` → `ShowAccountListHelper`.
    LookupAccount {
        /// Which account field `pattern` is matched against.
        by: AccountLookup,
        /// The fragment (empty for `all`); an account name is already upper-cased.
        pattern: String,
        /// At most this many accounts (`100` unless given, `1000` for `all`).
        limit: u32,
    },
    /// `.lookup player <account|email|ip> <pattern> [limit]` — every character of the accounts whose
    /// username, email or last logon IP contains `pattern`, at most `limit` characters in all.
    /// upstream: `lookupPlayerCommandTable` → `HandleLookupPlayer{Account,Email,Ip}Command` →
    /// `LookupPlayerSearchCommand`.
    LookupPlayer {
        /// Which account field `pattern` is matched against.
        by: PlayerLookup,
        /// The fragment; an account name is already upper-cased.
        pattern: String,
        /// At most this many characters (`100` unless given).
        limit: u32,
    },
    /// `.announce <text>` — a system line to every online player.
    /// upstream: `HandleAnnounceCommand`.
    Announce {
        /// The broadcast text.
        text: String,
    },
    /// `.notify <text>` — a red center-screen notice to every online player. upstream:
    /// `HandleNotifyCommand`.
    Notify {
        /// The notice text.
        text: String,
    },
    /// `.kick <player>` — disconnects an online player. upstream: `HandleKickPlayerCommand`.
    Kick {
        /// The character name to kick.
        name: String,
    },
    /// `.mute <player> <minutes>` — mutes the target's account for `minutes`. upstream:
    /// `HandleMuteCommand`.
    Mute {
        /// A character name on the account to mute.
        name: String,
        /// Mute duration in minutes.
        minutes: u32,
    },
    /// `.unmute <player>` — clears the target account's mute. upstream: `HandleUnmuteCommand`.
    Unmute {
        /// A character name on the account to unmute.
        name: String,
    },
    /// `.whispers <on|off>` — toggles whether the caller accepts whispers from non-GMs. upstream:
    /// `HandleWhispersCommand`.
    Whispers {
        /// `true` to accept whispers, `false` to block them.
        on: bool,
    },
    /// `.wr <on|off>` — toggles the caller's whisper restriction (only friends/group/guild may
    /// whisper). upstream: `HandleWhisperRestrictionCommand`.
    WhisperRestriction {
        /// `true` to restrict incoming whispers.
        on: bool,
    },
    /// `.scourge <on|off>` — arms or stops the Scourge Invasion world event (the six zone
    /// attack timers + the Mouth of Kel'Thuzad orchestration). upstream: the
    /// `scourge_invasion start/stop` server command (`WorldState::SetScourgeInvasionState`).
    Scourge {
        /// `true` to start the invasion, `false` to stop it.
        on: bool,
    },
    /// `.summon <name>` (alias `.namego`) — brings the player to the GM.
    /// upstream: `HandleNamegoCommand`.
    Summon {
        /// The target character's name.
        name: String,
    },
    /// `.appear <name>` (alias `.goname`) — takes the GM to the player.
    /// upstream: `HandleGonameCommand`.
    Appear {
        /// The target character's name.
        name: String,
    },
    /// `.morph <display>` (selection or self) — overrides the model. upstream: `HandleMorphCommand`.
    Morph {
        /// `CreatureDisplayInfo.dbc` id.
        display: u32,
    },
    /// `.demorph` (selection or self) — restores the native model. upstream: `HandleDeMorphCommand`.
    Demorph,
    /// `.mount <display>` — mounts the GM on a creature model; `0` mounts nothing. Getting on
    /// cancels the auras that end on mounting. A shorthand for `.gm mountup <displayid>` that
    /// skips its display-id check. upstream: none — this port's own row; the mount is
    /// classic/src/game/Entities/Unit.cpp `Unit::Mount(displayid)`, as `HandleGMMountUpCommand`
    /// calls it.
    Mount {
        /// `CreatureDisplayInfo.dbc` id.
        display: u32,
    },
    /// `.dismount` — removes the mount. upstream: `HandleDismountCommand`.
    Dismount,
    /// `.maxskill` — raises every known skill to its cap for the level. upstream:
    /// `HandleMaxSkillCommand`.
    MaxSkill,
    /// `.damage <amount>` (selection) — deals raw damage. upstream: `HandleDamageCommand`.
    Damage {
        /// Damage to deal.
        amount: u32,
    },
    /// `.kill` (selection) — kills the selected unit outright. upstream: the `damage` table's kill.
    Kill,
    /// `.combat stop` (selection or self) — drops combat. upstream: `HandleCombatStopCommand`.
    CombatStop,
    /// `.combat list` (selection or self) — lists who the target is in combat with. upstream:
    /// `HandleCombatListCommand`.
    CombatList,
    /// `.event list [all]` — lists the currently active game events, or with `all` every valid
    /// event with its active/inactive state. upstream: `HandleEventListCommand` (its lone argument
    /// is the literal `all`).
    EventList {
        /// Pass the literal `all` to list inactive events too, not just the running ones.
        all: bool,
    },
    /// `.character rename [$name]` — flags the selected or named character for a forced rename, so
    /// the character screen offers them a new name at their next login. Works on an offline name.
    ///
    /// With no name the target is the current selection (the issuer when nothing is selected) —
    /// upstream: `ExtractPlayerTarget`'s empty-args arm.
    /// upstream: `HandleCharacterRenameCommand`.
    CharacterRename {
        /// The character to flag. Omit to act on the current selection.
        name: Option<String>,
    },
    /// `.character reputation [$name]` — dumps every faction the target has a standing with: the
    /// faction id and name, the visible/at-war/hidden flags it carries, and the current rank plus
    /// the raw standing. With no name the target is the current selection, falling back to the
    /// issuer. The target must be online — the standings live on the in-memory character.
    /// upstream: `HandleCharacterReputationCommand` → `ShowFactionListHelper`.
    CharacterReputation {
        /// The character to dump. Omit to act on the current selection.
        name: Option<String>,
    },
    /// `.character deleted list [$search]` — lists the soft-deleted characters
    /// (`CharDelete.Method = 1`) still sitting in the database, with the guid, the name they had,
    /// the account that owned it and when it was deleted. `search` is either a guid or part of the
    /// deleted name; with no search every deleted character is listed. Over 100 matches is refused
    /// rather than listed.
    ///
    /// Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.
    /// upstream: `HandleCharacterDeletedListCommand` → `GetDeletedCharacterInfoList`.
    CharacterDeletedList {
        /// A guid, or a substring of the deleted name. Omit to list every deleted character.
        search: Option<String>,
    },
    /// `.character deleted restore <$search> [$newname [$newaccount]]` — puts soft-deleted
    /// characters back. With only a search string every match is restored under its original name
    /// and account; a `newname` (and optionally a `newaccount`) may be given only when the search
    /// matched exactly one character. A restore is skipped when the destination account already has
    /// ten characters or the name is taken in the meantime.
    /// upstream: `HandleCharacterDeletedRestoreCommand` → `HandleCharacterDeletedRestoreHelper`.
    CharacterDeletedRestore {
        /// A guid, or a substring of the deleted name.
        search: String,
        /// Restore under this name instead of the original. Only legal for a single match.
        new_name: Option<String>,
        /// Restore onto this account instead of the original. Only legal with `new_name`.
        new_account: Option<u32>,
    },
    /// `.character deleted delete <$search>` — removes the matching soft-deleted characters from
    /// the database for good; there is no undo. `search` is a guid or part of the deleted name, and
    /// unlike `list` it is required, so a bare command cannot wipe every deleted character.
    ///
    /// Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.
    /// upstream: `HandleCharacterDeletedDeleteCommand`.
    CharacterDeletedDelete {
        /// A guid, or a substring of the deleted name.
        search: String,
    },
    /// `.character deleted old [$days]` — runs the `CharDelete.KeepDays` sweep now, removing every
    /// character soft-deleted more than `days` ago. Omitted, `days` is the configured `KeepDays`;
    /// `0` removes every soft-deleted character regardless of age.
    ///
    /// Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.
    /// upstream: `HandleCharacterDeletedOldCommand` → `Player::DeleteOldCharacters(keepDays)`.
    CharacterDeletedOld {
        /// How many days of soft-deleted characters to keep. `None` uses `CharDelete.KeepDays`.
        days: Option<u32>,
    },
    /// `.bg <start|stop>` — battleground control. upstream: the `bg` command table.
    Bg(BgCommand),
    /// `.pool <list|spawns <id>|<id>>` — spawn-pool diagnostics. upstream: the `pool` command
    /// table.
    Pool(PoolCommand),
    /// `.tickets queue <on|off>` — opens or closes the in-game help-ticket queue. While closed the
    /// client's help window reports the queue unavailable and every create/update/read/abandon is
    /// refused; the switch is broadcast to everyone online the moment it flips. upstream:
    /// `HandleTicketsQueueCommand` → `GMTicketMgr::SetSystemStatus`.
    TicketsQueue {
        /// `true` opens the queue, `false` closes it.
        on: bool,
    },
    /// `.send <mail|money|items|message>` — the GM out-of-band delivery family. upstream:
    /// `sendCommandTable`.
    Send(SendCommand),
    /// `.loot stats [<store> <id>] [rolls]` — rolls a loot table `rolls` times (default 100000) and
    /// reports how often each item dropped. With a creature selected the store and id come from
    /// that creature's `LootId`; otherwise both are required. upstream: `HandleLootStatsCommand` →
    /// `LootStatsHelper` → `LootMgr::CheckDropStats`.
    LootStats {
        /// Which loot store to roll, `None` to take the selected creature's creature-loot id.
        store: Option<LootStoreKind>,
        /// The loot template id, `None` to take the selected creature's `LootId`.
        id: Option<u32>,
        /// How many simulated rolls to run.
        rolls: u32,
    },
    /// `.debug <sub>` — the developer diagnostics family. upstream: `debugCommandTable`.
    Debug(DebugCommand),
    /// `.event start <id>` — force-starts a game event server-wide. upstream:
    /// `HandleEventStartCommand`.
    EventStart {
        /// The `game_event` id.
        id: u16,
    },
    /// `.event stop <id>` — force-stops a game event server-wide. upstream:
    /// `HandleEventStopCommand`.
    EventStop {
        /// The `game_event` id.
        id: u16,
    },
    /// `.distance` (selection) — reports the distance to the selected unit. upstream:
    /// `HandleGetDistanceCommand`.
    Distance,
    /// `.pinfo [name]` — account/level/zone readout for the selected or named player.
    /// upstream: `HandlePInfoCommand`.
    PInfo {
        /// An optional character name (defaults to the selection / self).
        name: Option<String>,
    },
    /// `.guid` (selection) — the selected unit's guid. upstream: `HandleGUIDCommand`.
    Guid,
    /// `.taxicheat <on|off>` — offers every flight path for the rest of the session without
    /// learning any of them; `off` only lifts the override and leaves the character's discovered
    /// nodes untouched. upstream: `HandleTaxiCheatCommand`.
    TaxiCheat {
        /// `true` offers every node.
        on: bool,
    },
    /// `.explorecheat <on|off>` — reveals or hides the whole map. upstream:
    /// `HandleExploreCheatCommand`.
    ExploreCheat {
        /// `true` reveals every area.
        on: bool,
    },
    /// `.save` — persists the caster's live state. A GM is saved at once and gets a confirmation.
    /// A plain player is saved silently, and only when the periodic save (`PlayerSave.Interval`)
    /// is off, or is longer than 20 seconds (the logout delay) and the player's last save is at
    /// least that old; otherwise the periodic save does the work. No message says which happened,
    /// so the command cannot be used to plan around a save. upstream: `HandleSaveCommand`.
    Save,
    /// `.saveall` — persists every online player on every map. World-routed. upstream:
    /// `HandleSaveAllCommand` → `ObjectAccessor::SaveAllPlayers`.
    SaveAll,
    /// `.start` — casts Stuck (spell 7355), which ports the caster to their home inn. Refused
    /// while taxi-flying or in combat. upstream: `HandleStartCommand`.
    Start,
    /// `.los` (selection) — reports whether the caster has line of sight to the selected unit.
    /// upstream: `HandleGetLosCommand` → `WorldObject::IsWithinLOS`.
    Los,
    /// `.event <id>` — details of one game event (description, active state, occurrence/length).
    /// upstream: `HandleEventInfoCommand`.
    EventInfo {
        /// The `game_event` id.
        id: u16,
    },
}

/// The `.modify` subcommands. upstream: `modifyCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Modify {
    /// `.modify money <delta>` (copper; negative takes) — upstream: `HandleModifyMoneyCommand`.
    Money {
        /// Copper to add (or remove when negative).
        delta: i64,
    },
    /// `.modify hp <value>` — upstream: `HandleModifyHPCommand`.
    Hp {
        /// New current and maximum health.
        value: u32,
    },
    /// `.modify mana <value>` — upstream: `HandleModifyManaCommand`.
    Mana {
        /// New current and maximum mana.
        value: u32,
    },
    /// `.modify speed <rate>` (0.1–10.0) — upstream: `HandleModifySpeedCommand`.
    Speed {
        /// Run-speed multiplier.
        rate: f32,
    },
    /// `.modify scale <scale>` (0.1–10.0) — upstream: `HandleModifyScaleCommand`.
    Scale {
        /// Model scale.
        scale: f32,
    },
    /// `.modify rage <value>` (rage ×10 raw) — upstream: `HandleModifyRageCommand`.
    Rage {
        /// New current and maximum rage (display value; stored ×10).
        value: u32,
    },
    /// `.modify energy <value>` — upstream: `HandleModifyEnergyCommand`.
    Energy {
        /// New current and maximum energy.
        value: u32,
    },
    /// `.modify swim <rate>` (0.1–10.0) — upstream: `HandleModifySwimCommand`.
    Swim {
        /// Swim-speed multiplier.
        rate: f32,
    },
    /// `.modify bwalk <rate>` (0.1–10.0) — back-walk speed. upstream: `HandleModifyBWalkCommand`.
    Bwalk {
        /// Back-walk-speed multiplier.
        rate: f32,
    },
    /// `.modify aspeed <rate>` (0.1–10.0) — sets walk, run, swim and back-walk at once.
    /// upstream: `HandleModifyASpeedCommand`.
    Aspeed {
        /// The all-speeds multiplier.
        rate: f32,
    },
    /// `.modify faction <template>` — the unit's faction template. upstream:
    /// `HandleModifyFactionCommand`.
    Faction {
        /// `FactionTemplate.dbc` id.
        template: u32,
    },
    /// `.modify drunk <0-100>` — inebriation level. upstream: `HandleDrunkCommand`.
    Drunk {
        /// 0–100 drunkenness.
        value: u8,
    },
    /// `.modify standstate <id>` — the stand state byte. upstream: `HandleModifyStandStateCommand`.
    StandState {
        /// `UnitStandStateType` value.
        state: u8,
    },
    /// `.modify mount [fast|slow]` — casts a random unusual mount on the selected player (yourself
    /// when nothing is selected). The pool is the mounts of the asked speed — by default the
    /// fastest the target's level rides, `fast` from 60 and `slow` from 40, else a slow novelty
    /// one — for their faction, rarer the higher your security level. upstream:
    /// `HandleModifyMountCommand` → `ModifyMountCommandHelper`.
    Mount {
        /// Which speed of mount the pool holds.
        speed: MountSpeed,
    },
    /// `.modify honor <amount>` — grants honor points. upstream: `HandleModifyHonorCommand`.
    Honor {
        /// Honor points to add (negative removes).
        amount: i32,
    },
    /// `.modify rep <faction> <standing>` — sets the standing toward a faction.
    /// upstream: `HandleModifyRepCommand`.
    Rep {
        /// Faction id.
        faction: u32,
        /// Absolute standing to set.
        standing: i32,
    },
    /// `.modify tp <points>` — free talent points. upstream: `HandleModifyTalentCommand`.
    TalentPoints {
        /// The free-talent-point count.
        points: u32,
    },
    /// `.modify <stat> <amount>` — one of the 23 stat / resistance / combat-rating leaves
    /// (`strength`, `agility`, `stamina`, `intellect`, `spirit`, `armor`, `holyresist`,
    /// `fireresist`, `natureresist`, `frostresist`, `shadowresist`, `arcaneresist`, `ap`,
    /// `rangeap`, `spellpower`, `crit`, `spellcrit`, `meleehaste`, `rangehaste`, `spellhaste`,
    /// `block`, `dodge`, `parry`). Each strips its QA spell's aura and re-casts it with `amount`
    /// as the base points; an `amount` of `0` only strips. upstream:
    /// `ChatHandler::ModifyStatCommandHelper`.
    Stat {
        /// Which leaf, and so which `ModSpells` spell.
        stat: ModStat,
        /// The aura amount. `0` removes the aura instead of applying one.
        amount: i32,
    },
    /// `.modify gender <male|female>` — swaps the player's gender byte and native display model.
    /// upstream: `HandleModifyGenderCommand`.
    Gender {
        /// `true` for female, `false` for male.
        female: bool,
    },
    /// `.modify morph <display>` — overrides the selected unit's model. `.morph <display>` is
    /// the same command under a shorter name.
    /// upstream: `HandleModifyMorphCommand`.
    Morph {
        /// `CreatureDisplayInfo.dbc` id.
        display: u32,
    },
}

/// How far out `.list creature`/`.list object` reports spawns. Upstream matches the literal on its
/// FIRST LETTER only, so `w`, `world` and `whatever` all mean the same thing.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand`'s
/// `restrictZone`/`restrictArea`/`restrictMap`/`noRestriction` quartet (:2186-2214)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListScope {
    /// `w` — every spawn on the realm (the default when no literal is given at all).
    World,
    /// `a` — only spawns in the caller's area.
    Area,
    /// `z` — only spawns in the caller's zone (also the fallback for an unrecognised literal).
    Zone,
    /// `m` — only spawns on the caller's map.
    Map,
}

/// The `.list` subcommands (content inventories). upstream: `listCommandTable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListCommand {
    /// `.list creature <id> [scope] [count]` — where a creature entry is spawned, nearest first,
    /// with per-scope totals. upstream: `HandleListCreatureCommand`.
    Creature {
        /// `creature_template` entry.
        id: u32,
        /// How far out to report.
        scope: ListScope,
        /// Maximum rows printed (default 200).
        count: u32,
    },
    /// `.list object <id> [scope] [count]` — the gameobject twin of
    /// [`Creature`](Self::Creature). upstream: `HandleListObjectCommand`.
    Object {
        /// `gameobject_template` entry.
        id: u32,
        /// How far out to report.
        scope: ListScope,
        /// Maximum rows printed (default 200).
        count: u32,
    },
    /// `.list item <id> [count]` — who owns an item entry: in bags, in the mail, and on the
    /// auction house. upstream: `HandleListItemCommand`.
    Item {
        /// `item_template` entry.
        id: u32,
        /// Maximum rows printed across the three sources (default 10).
        count: u32,
    },
    /// `.list areatriggers` — every area trigger in the caller's area (on a continent) or on the
    /// caller's map (anywhere else). upstream: `HandleListAreaTriggerCommand`.
    AreaTriggers,
    /// `.list auras [type]` — the selected unit's auras. With no argument it prints every holder
    /// effect and then the by-type index; with one, only that aura type's list. upstream:
    /// `HandleListAurasCommand`.
    Auras {
        /// `SPELL_AURA_*` type, or `0` for "all of them".
        aura_type: u32,
    },
    /// `.list talents` — the selected player's known talent-rank spells and the points they cost.
    /// upstream: `HandleListTalentsCommand`.
    Talents,
}

/// The `.link` subcommands — `creature_linking` administration, editing the master/slave links that
/// make one spawn react to another's aggro, death, evade or respawn.
///
/// Every leaf keys on the caller's **raw selection** and a master spawn guid. Upstream reads
/// `GetSelectionGuid()` rather than `getSelectedCreature()`, so a *player* selection is accepted and
/// writes a character guid into `creature_linking.guid`; that permissiveness is reproduced.
///
/// **Three of upstream's five leaves cannot ever have worked**, and the port fixes rather than
/// transcribes them — see each variant. The intent is written down three times in the same tree (the
/// sibling `add`, the loader, and the DDL), so a fixed handler invents nothing; a literal
/// transcription would ship two commands whose only behaviour is to print success after a statement
/// the database rejected.
///
/// upstream: classic/src/game/Chat/Chat.cpp `linkCommandTable` (:384-391)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkCommand {
    /// `.link add <master_guid> <flag>` — links the selection to `master`, if no link exists yet.
    /// upstream: `HandleLinkAddCommand`.
    Add {
        /// The master spawn's `creature.guid`.
        master: u32,
        /// The `CreatureLinkingFlags` mask to store.
        flags: u32,
    },
    /// `.link remove <master_guid>` — drops the selection's link to `master`.
    /// upstream: `HandleLinkRemoveCommand`.
    Remove {
        /// The master spawn's `creature.guid`.
        master: u32,
    },
    /// `.link edit <master_guid> <flag>` — ORs `flag` into an existing link, deletes the link when
    /// `flag` is 0, or inserts one when none existed. upstream: `HandleLinkEditCommand`.
    Edit {
        /// The master spawn's `creature.guid`.
        master: u32,
        /// The flag mask to OR in; `0` deletes the link.
        flags: u32,
    },
    /// `.link toggle <master_guid> <flag> <toggle>` — adds (`toggle = 0`) or removes
    /// (`toggle` non-zero) `flag` on an existing link.
    /// upstream: `HandleLinkToggleCommand`, whose own in-source comment gives the third argument's
    /// sense — `uint32 toggle; // 0 add flags, 1 remove flags`.
    Toggle {
        /// The master spawn's `creature.guid`.
        master: u32,
        /// The flag mask to add or remove.
        flags: u32,
        /// `0` adds the flags, anything else removes them.
        remove: u32,
    },
    /// `.link check <master_guid>` — prints the link in BOTH directions, read-only.
    /// upstream: `HandleLinkCheckCommand`.
    Check {
        /// The other spawn's `creature.guid`.
        master: u32,
    },
}

/// The `.instance` subcommands (dungeon/raid binding administration).
///
/// upstream: classic/src/game/Chat/Chat.cpp `instanceCommandTable` (:360-366)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceCommand {
    /// `.instance listbinds` — the selected player's (else the caller's) instance binds, their own
    /// section then their group's, each followed by its count. upstream:
    /// `HandleInstanceListBindsCommand`.
    ListBinds,
    /// `.instance unbind <all|mapid>` — drops the selected player's (else the caller's) own binds,
    /// never the copy they are standing in. upstream: `HandleInstanceUnbindCommand`.
    Unbind {
        /// The map id to unbind from, e.g. `.instance unbind 33`. `None` is the `all` form, which
        /// `all` selects — as do its prefixes `a` and `al`.
        map: Option<u32>,
    },
    /// `.instance stats` — the five realm-wide instance counters. upstream:
    /// `HandleInstanceStatsCommand`.
    Stats,
    /// `.instance savedata` — writes the caller's map's instance-script state to the database now.
    /// upstream: `HandleInstanceSaveDataCommand`.
    SaveData,
}

/// Which `AuctionHouse.dbc` house a `.auction item` listing is posted to, as its `alliance` /
/// `horde` / `goblin` literal names it.
///
/// The literals map to house **ids 1, 6 and 7** — the human, orc and goblin rows. They are not a
/// pool index: `AuctionHouseMgr::GetAuctionHouseTeam` folds ids 1-3 to ALLIANCE, 4-6 to HORDE and 7
/// to neutral, and `GetAuctionsMap` then picks one of the three `AuctionHouseObject`s (which is
/// what this port's [`crate::auction::HouseType`] is). The fold is why `alliance` (1) and `horde`
/// (6) reach the same two pools this port already has.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand` (:4010-4018)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuctionHouseArg {
    /// `alliance` — `AuctionHouse.dbc` house id 1 (the human house).
    Alliance,
    /// `horde` — house id 6 (the orc house).
    Horde,
    /// `goblin` — house id 7 (the neutral house).
    Goblin,
}

/// An `.auction` sub-command.
///
/// upstream: classic/src/game/Chat/Chat.cpp `auctionCommandTable` (:106-114)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuctionCommand {
    /// `.auction` — opens the auction window on the caller's OWN faction house with no auctioneer
    /// NPC present, and clears any `.auction alliance|horde|goblin` override.
    ///
    /// The reference spells this as the `""`-named row of `auctionCommandTable`: a real leaf whose
    /// name is the empty string, reached by the bare command.
    /// upstream: `HandleAuctionCommand`.
    Own,
    /// `.auction alliance` — view the Alliance house: access mode `-1` (enemy) for a Horde caller,
    /// `0` (own) for an Alliance one, then the self-addressed window.
    /// upstream: `HandleAuctionAllianceCommand`.
    Alliance,
    /// `.auction horde` — the mirror of [`Self::Alliance`]. upstream: `HandleAuctionHordeCommand`.
    Horde,
    /// `.auction goblin` — access mode `1` (neutral), which resolves to house 7 for either faction.
    /// upstream: `HandleAuctionGoblinCommand`.
    Goblin,
    /// `.auction item (alliance|horde|goblin) item[:count] price [buyout] [short|long|verylong]` —
    /// posts a **sellerless** listing conjured from nothing, split into as many auctions as the
    /// stack size needs. upstream: `HandleAuctionItemCommand`.
    Item {
        /// Which house the listing goes to.
        house: AuctionHouseArg,
        /// The `item_template` entry to conjure.
        entry: u32,
        /// How many units to list in total (split into max-stack lots).
        count: u32,
        /// The starting bid for each lot.
        price: u32,
        /// The buyout for each lot (`0` = none).
        buyout: u32,
        /// The listing lifetime in seconds — `MIN_AUCTION_TIME` (2 h) times 1 (`short`), 2
        /// (`long`) or 4 (`verylong`, and the default).
        etime_secs: u32,
    },
}

/// A `.worldstate` sub-command: the Ahn'Qiraj War Effort and Scourge Invasion administration
/// leaves plus the per-map world-state variable store's read/write pair.
///
/// upstream: classic/src/game/Chat/Chat.cpp `worldStateTable` (:860-867) with its
/// `warEffortTable` (:843-849) and `scourgeInvasionTable` (:851-858)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldStateCommand {
    /// `.worldstate wareffort show` — the War Effort phase, its countdown in milliseconds and
    /// every resource counter. upstream: `HandleWarEffortCommand`.
    WarEffortShow,
    /// `.worldstate wareffort phase [n]` — jumps the War Effort to phase `n`. A missing or
    /// non-numeric argument prints the same readout `show` does and stops; it is not a usage
    /// refusal. upstream: `HandleWarEffortPhaseCommand`.
    WarEffortPhase {
        /// The phase to jump to, or `None` for the readout-only form.
        phase: Option<u32>,
    },
    /// `.worldstate wareffort counter <index> <value>` — credits `value` turn-ins to War Effort
    /// resource `index`. upstream: `HandleWarEffortCounterCommand`.
    WarEffortCounter {
        /// The `AQResources` index (`< RESOURCE_MAX`).
        index: u32,
        /// How many turn-ins to credit.
        value: u32,
    },
    /// `.worldstate scourgeinvasion show` — prints nothing at all; the reference handler's body
    /// is empty. upstream: `HandleScourgeInvasionCommand`.
    ScourgeInvasionShow,
    /// `.worldstate scourgeinvasion state <value>` — sets the invasion state
    /// (0 disabled, 1 enabled, 2 debug). upstream: `HandleScourgeInvasionStateCommand`.
    ScourgeInvasionState {
        /// The `SIState` ordinal (`< SI_STATE_MAX`).
        value: u32,
    },
    /// `.worldstate scourgeinvasion battleswon <count>` — adds `count` (signed) to the
    /// defended-zone tally. upstream: `HandleScourgeInvasionBattlesWonCommand`.
    ScourgeInvasionBattlesWon {
        /// The signed delta; `ExtractInt32`, so negatives are accepted.
        count: i32,
    },
    /// `.worldstate scourgeinvasion startzone <id>` — opens an invasion (or capital raid) in the
    /// `SIZoneIds` slot right now. The id is signed and is NOT range-checked: the reference's
    /// `StartZoneEvent` switch carries its `default:` label on the Azshara case, so anything
    /// outside 0-7 invades Azshara. upstream: `HandleScourgeInvasionStartZone`.
    ScourgeInvasionStartZone {
        /// The `SIZoneIds` slot; any value outside 0-7 lands on the `default:` (Azshara) arm.
        zone: i32,
    },
    /// `.worldstate variables` — every world-state variable this map holds, id/value/name.
    /// upstream: `HandleVariablePrint` → `WorldStateVariableManager::GetVariableList`.
    Variables,
    /// `.worldstate set <id> <value>` — writes one of this map's world-state variables. Both
    /// arguments are `ExtractInt32`, so both may be negative. upstream: `HandleSetVariable`.
    Set {
        /// The world-state variable id.
        id: i32,
        /// The value to store.
        value: i32,
    },
}

/// The `.pool` subcommands (spawn-pool diagnostics). upstream: the `pool` command table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolCommand {
    /// `.pool list` — lists the map's pools with their limit and spawned count. upstream:
    /// `HandlePoolListCommand`.
    List,
    /// `.pool spawns <id>` — lists the currently spawned members of a pool. upstream:
    /// `HandlePoolSpawnsCommand`.
    Spawns {
        /// The `pool_template` id.
        id: u16,
    },
    /// `.pool <id>` — one pool in full: its limit, its mother pool if it is nested, and every
    /// member (creature and game object) with its roll chance and whether it is spawned right now.
    /// upstream: `HandlePoolInfoCommand` (the table's bare `""` row).
    Info {
        /// The `pool_template` id.
        id: u16,
    },
}

/// Which loot store a `.loot stats` roll draws from. upstream: the `lootStore` string
/// `LootStatsHelper` matches on prefixes of, resolved to a `LootStore*` by `CheckDropStats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LootStoreKind {
    /// `creature_loot_template` (prefix `c`).
    Creature,
    /// `gameobject_loot_template` (prefix `g`).
    GameObject,
    /// `fishing_loot_template` (prefix `f`).
    Fishing,
    /// `item_loot_template` (prefix `i`).
    Item,
    /// `pickpocketing_loot_template` (prefix `pi`).
    Pickpocketing,
    /// `skinning_loot_template` (prefix `s`).
    Skinning,
    /// `disenchant_loot_template` (prefix `dis`).
    Disenchanting,
    /// `reference_loot_template` (prefix `r`).
    Reference,
}

impl LootStoreKind {
    /// Resolves the store token the way `LootStatsHelper` does — by *prefix*, so `.loot stats c
    /// 448` and `.loot stats creature 448` both name the creature store. The order matters: `pi`
    /// is tested before `p`-anything else, and `dis` before `d`, exactly as upstream's `rfind(…, 0)
    /// == 0` ladder runs.
    ///
    /// Upstream's `mail` arm is deliberately absent: `mail_loot_template` is a
    /// later-expansion store that vanilla never fills, and this port has no mail loot to roll.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `LootStatsHelper` (:5205-5228)
    #[must_use]
    pub fn from_token(token: &str) -> Option<Self> {
        if token.starts_with("pi") {
            Some(Self::Pickpocketing)
        } else if token.starts_with("dis") {
            Some(Self::Disenchanting)
        } else if token.starts_with('c') {
            Some(Self::Creature)
        } else if token.starts_with('g') {
            Some(Self::GameObject)
        } else if token.starts_with('f') {
            Some(Self::Fishing)
        } else if token.starts_with('i') {
            Some(Self::Item)
        } else if token.starts_with('s') {
            Some(Self::Skinning)
        } else if token.starts_with('r') {
            Some(Self::Reference)
        } else {
            None
        }
    }

    /// The store's name, for the readout header.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Creature => "creature",
            Self::GameObject => "gameobject",
            Self::Fishing => "fishing",
            Self::Item => "item",
            Self::Pickpocketing => "pickpocketing",
            Self::Skinning => "skinning",
            Self::Disenchanting => "disenchanting",
            Self::Reference => "reference",
        }
    }
}

/// The `.send` leaves — GM-authored mail and out-of-band messages. upstream: `sendCommandTable`
/// plus its `sendMassCommandTable` sub-table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendCommand {
    /// `.send mail <player> "subject" "body"` — posts a bodied GM letter to a character, online or
    /// offline. upstream: `HandleSendMailCommand` → `HandleSendMailHelper`.
    Mail {
        /// The receiving character's name.
        player: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
    },
    /// `.send money <player> "subject" "body" <copper>` — mails a character the given copper.
    /// upstream: `HandleSendMoneyCommand` → `HandleSendMoneyHelper`.
    Money {
        /// The receiving character's name.
        player: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
        /// How much copper to attach; must be positive.
        money: u32,
    },
    /// `.send items <player> "subject" "body" <item>[:<count>]` — mails a character a freshly
    /// created stack. Classic's `MAX_MAIL_ITEMS` is 1, so exactly one item may be attached and a
    /// count over the item's stack size is refused rather than split. upstream:
    /// `HandleSendItemsCommand` → `HandleSendItemsHelper`.
    Items {
        /// The receiving character's name.
        player: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
        /// The `item_template` entry to create.
        entry: u32,
        /// How many to put in the stack.
        count: u32,
    },
    /// `.send message <player> <text>` — pops the text on an online character's screen as an
    /// area-trigger message, followed by the red administrator banner. upstream:
    /// `HandleSendMessageCommand` → `SendAreaTriggerMessage`.
    Message {
        /// The receiving character's name.
        player: String,
        /// The message text.
        text: String,
    },
    /// `.send mass mail <racemask> "subject" "body"` — queues the same letter to every character of
    /// the named races, online or offline. `racemask` is one of `human`, `orc`, `dwarf`, `nightelf`,
    /// `undead`, `tauren`, `gnome`, `troll`, `alliance`, `horde`, `all`, or a raw numeric mask. The
    /// send is paced by `MassMailer.SendPerTick`, so a realm-wide mailing lands over several
    /// seconds rather than in one tick. upstream: `HandleSendMassMailCommand`.
    MassMail {
        /// The `1 << (race - 1)` bit mask of receiving races.
        race_mask: u32,
        /// What the mask was typed as, echoed in the confirmation.
        mask_name: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
    },
    /// `.send mass money <racemask> "subject" "body" <copper>` — mails the given copper to every
    /// character of the named races. upstream: `HandleSendMassMoneyCommand`.
    MassMoney {
        /// The `1 << (race - 1)` bit mask of receiving races.
        race_mask: u32,
        /// What the mask was typed as, echoed in the confirmation.
        mask_name: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
        /// How much copper to attach; must be positive.
        money: u32,
    },
    /// `.send mass items <racemask> "subject" "body" <item>[:<count>]` — mails a freshly created
    /// stack to every character of the named races. As with `.send items`, classic's
    /// `MAX_MAIL_ITEMS` is 1, so exactly one item may be attached. upstream:
    /// `HandleSendMassItemsCommand`.
    MassItems {
        /// The `1 << (race - 1)` bit mask of receiving races.
        race_mask: u32,
        /// What the mask was typed as, echoed in the confirmation.
        mask_name: String,
        /// The mail subject (quoted on the command line).
        subject: String,
        /// The mail body (quoted on the command line).
        body: String,
        /// The `item_template` entry to create.
        entry: u32,
        /// How many to put in the stack.
        count: u32,
    },
}

/// The `.debug` leaves this port carries.
///
/// `debugCommandTable` (classic/src/game/Chat/Chat.cpp:238-281) has ~45 leaves. Two families are
/// deliberately **not** ported because this port answers them better outside the client: the
/// `visibility` (`atclient`/`isvisible`), `perf` (`tempspawn`/`gridsloaded`), `spawn list` and
/// `transports` read-outs are all served by the read-only `WorldInspectService` and the
/// `omangos-mcp` / `bot-inspector` tools that sit on it (see `docs/inspection.md`), which can answer
/// them for any entity on any map rather than only for the GM's own selection. The rest of the
/// table is either present here or recorded as unported in `docs/porting/MAPPING.md`.
///
/// upstream: classic/src/game/Chat/Chat.cpp `debugCommandTable` (:238)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugCommand {
    /// `.debug bg` — toggles battleground debug mode realm-wide: matches form at one player per
    /// team (and even 1v0), and the premature-finish countdown stops running so a debug match is
    /// never ended out from under you. Announced to every online player, both ways.
    /// upstream: `HandleDebugBattlegroundCommand` → `BattleGroundMgr::ToggleTesting`.
    Bg,
    /// `.debug play petdismiss <soundid>` — plays a pet's dismissal sound at your feet, for you and
    /// everyone around you. The id is not checked against `SoundEntries.dbc`.
    /// upstream: `HandleDebugPetDismissSound` → `Unit::SendPetDismiss`.
    PlayPetDismiss {
        /// The `SoundEntries.dbc` id to play.
        sound: u32,
    },
}

/// The `.bg` subcommands (battleground control). upstream: the `bg` command table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgCommand {
    /// `.bg start` — ends the warmup immediately so the match begins. upstream:
    /// `HandleBattlegroundStartCommand`.
    Start,
    /// `.bg stop` — force-ends the match with no winner. upstream:
    /// `HandleBattlegroundStopCommand`.
    Stop,
}

/// The `.honor` subcommands. upstream: `honorCommandTable`.
// `Add` carries the reference's `float amount`, so this family is `PartialEq` but not `Eq`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HonorCommand {
    /// `.honor show` (selection or self) — prints the target's honor standing. upstream:
    /// `HandleHonorShow`.
    Show,
    /// `.honor addkill` — the caster is rewarded as if they alone had killed the selected unit: an
    /// enemy player not trivial to the caster's level is an honorable kill, a racial leader pays
    /// its fixed honor, an enemy civilian is a dishonorable kill, and anything else (a same-team
    /// player, an Honorless Target) pays nothing. The caster's group gets nothing. upstream:
    /// `HandleHonorAddKillCommand` → `Player::RewardHonor(target, 1)`.
    AddKill,
    /// `.honor update` — recomputes the selected player's yesterday/last-week honor from the dated
    /// log. upstream: `HandleHonorUpdateCommand` → `Player::UpdateHonor`.
    Update,
    /// `.honor add <amount>` — adds `amount` rank points to the selected player's stored honor and
    /// recomputes their standing. upstream: `HandleHonorAddCommand` → `SetStoredHonor` +
    /// `UpdateHonor`.
    Add {
        /// Rank points to add (negative removes).
        amount: f32,
    },
}

/// The player-facing `.server` leaves.
///
/// The rest of `serverCommandTable` — `shutdown`, `restart`, `idleshutdown`, `idlerestart`,
/// `plimit`, `set`, `resetallraid`, `exit`, `log` — is server administration
/// (`SEC_ADMINISTRATOR` or `SEC_CONSOLE`) and stays out of scope; these three are neither.
///
/// upstream: classic/src/game/Chat/Chat.cpp `serverCommandTable` (:790-804)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCommand {
    /// `.server info` — the build banner, world-DB version, connected/peak player counts and
    /// uptime. upstream: `HandleServerInfoCommand` (Level0.cpp:88).
    Info,
    /// `.server motd` — the live message of the day. upstream: `HandleServerMotdCommand`
    /// (Level0.cpp:280).
    Motd,
    /// `.server corpses` — runs the stale-corpse sweep now instead of waiting for its timer:
    /// every unreclaimed body whose owner is offline and past the resurrectable lifetime decays to
    /// bones. upstream: `HandleServerCorpsesCommand` → `ObjectAccessor::RemoveOldCorpses`.
    Corpses,
}

/// The bulk `.learn all*` variants. upstream: the `HandleLearnAll*Command` family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LearnAll {
    /// `.learn all` — every spell reachable through a `SPELL_EFFECT_LEARN_SPELL` effect with no
    /// implicit target, skipping talents and their ranks. upstream: `HandleLearnAllCommand`.
    All,
    /// `.learn all_gm` — the fixed GM utility spell list. upstream: `HandleLearnAllGMCommand`.
    Gm,
    /// `.learn all_lang` — every player language. upstream: `HandleLearnAllLangCommand`.
    Languages,
    /// `.learn all_mytalents` — the highest rank of every talent for the caster's class. upstream:
    /// `HandleLearnAllMyTalentsCommand`.
    MyTalents,
    /// `.learn all_myspells` — every class-family spell fit for the caster's race/class. upstream:
    /// `HandleLearnAllMySpellsCommand`.
    MySpells,
    /// `.learn all_myclass` — `all_myspells` + `all_mytalents`. upstream:
    /// `HandleLearnAllMyClassCommand`.
    MyClass,
    /// `.learn all_default` — the caller's default skills + default spells + quest-reward spells.
    /// upstream: `HandleLearnAllDefaultCommand`.
    Default,
    /// `.learn all_crafts` — every profession / secondary-skill recipe spell. upstream:
    /// `HandleLearnAllCraftsCommand`.
    Crafts,
    /// `.learn all_recipes <profession>` — every recipe of one named profession, then max its
    /// skill. upstream: `HandleLearnAllRecipesCommand`.
    Recipes {
        /// The profession/secondary-skill name fragment (case-insensitive).
        skill: String,
    },
}

/// One `resetCommandTable` row that acts on a single character — the six whose handler opens with
/// `ExtractPlayerTarget`. Split out of [`ResetCommand`] so the world registry can carry "which
/// reset" to the map task owning a named target once the name itself has been resolved.
///
/// upstream: classic/src/game/Chat/Chat.cpp `resetCommandTable` (Chat.cpp:702-712)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetLeaf {
    /// `.reset talents`. upstream: `HandleResetTalentsCommand`.
    Talents,
    /// `.reset stats`. upstream: `HandleResetStatsCommand`.
    Stats,
    /// `.reset level`. upstream: `HandleResetLevelCommand`.
    Level,
    /// `.reset honor`. upstream: `HandleResetHonorCommand`.
    Honor,
    /// `.reset spells`. upstream: `HandleResetSpellsCommand`.
    Spells,
    /// `.reset taxinodes`. upstream: `HandleResetTaxiNodesCommand`.
    TaxiNodes,
}

impl ResetLeaf {
    /// The `at_login` bit a named OFFLINE character is stamped with, so their next login pays the
    /// reset — or `None` for the leaves that refuse an offline target outright.
    ///
    /// It is exactly the three handlers that pass the `player_guid` / `player_name` out-params to
    /// `ExtractPlayerTarget`, which is what makes that helper fall back to `GetPlayerGuidByName`.
    /// `stats`, `level` and `honor` pass only `&target`, so for them a named offline character is
    /// `LANG_PLAYER_NOT_FOUND`.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp
    /// `HandleResetTalentsCommand` (:4510) / `HandleResetSpellsCommand` (:4485) /
    /// `HandleResetTaxiNodesCommand` (:4541), against `HandleResetStatsCommand` (:4470),
    /// `HandleResetLevelCommand` (:4445) and `HandleResetHonorCommand` (:4394)
    #[must_use]
    pub const fn at_login_flag(self) -> Option<u32> {
        match self {
            Self::Talents => Some(crate::entities::AT_LOGIN_RESET_TALENTS),
            Self::Spells => Some(crate::entities::AT_LOGIN_RESET_SPELLS),
            Self::TaxiNodes => Some(crate::entities::AT_LOGIN_RESET_TAXINODES),
            Self::Stats | Self::Level | Self::Honor => None,
        }
    }
}

/// The `.reset` subcommands. upstream: `resetCommandTable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetCommand {
    /// `.reset talents [player name]` — wipes talents and refunds the points. upstream:
    /// `HandleResetTalentsCommand`.
    Talents {
        /// The character to reset. Omitted, it is the selected player (the issuer when nothing is
        /// selected); offline, the wipe is deferred to their next login.
        name: Option<String>,
    },
    /// `.reset stats [player name]` — re-initialises stats for the current level. upstream:
    /// `HandleResetStatsCommand`.
    Stats {
        /// The character to reset; must be online. Omitted, it is the selected player.
        name: Option<String>,
    },
    /// `.reset level [player name]` — sets the character back to the configured start level.
    /// upstream: `HandleResetLevelCommand`.
    Level {
        /// The character to reset; must be online. Omitted, it is the selected player.
        name: Option<String>,
    },
    /// `.reset honor [player name]` — clears all honor progress and the dated log. upstream:
    /// `HandleResetHonorCommand` → `Player::ResetHonor`.
    Honor {
        /// The character to reset; must be online. Omitted, it is the selected player.
        name: Option<String>,
    },
    /// `.reset spells [player name]` — unlearns the whole spellbook and relearns the class/race
    /// defaults plus the quest-rewarded spells. upstream: `HandleResetSpellsCommand` →
    /// `Player::resetSpells`.
    Spells {
        /// The character to reset. Omitted, it is the selected player (the issuer when nothing is
        /// selected); offline, the relearn is deferred to their next login.
        name: Option<String>,
    },
    /// `.reset taxinodes [player name]` — throws the discovered flight map away and re-seeds the
    /// race's starting nodes. upstream: `HandleResetTaxiNodesCommand` → `PlayerTaxi::InitTaxiNodes`.
    TaxiNodes {
        /// The character to reset. Omitted, it is the selected player (the issuer when nothing is
        /// selected); offline, the re-seed is deferred to their next login.
        name: Option<String>,
    },
    /// `.reset mods` — strips every `.modify` QA stat aura from the selected unit (a creature
    /// counts). upstream: `HandleResetModsCommand`.
    Mods,
    /// `.reset all <spells|talents>` — arms that reset for EVERY character on the realm, online or
    /// not, to be paid at their next login. upstream: `HandleResetAllCommand`.
    All {
        /// `spells` or `talents`, spelled in full — the reference refuses abbreviations on purpose
        /// ("Command specially created as single command to prevent using short case names") and
        /// names what was typed back in its refusal, so the case reaches the handler unvalidated.
        case: String,
    },
}

/// The axis a `.go warp` nudge acts on. upstream: the `x/y/z/o` switch in `HandleGoWarpCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarpAxis {
    /// Forward/back along the facing.
    X,
    /// Left/right of the facing.
    Y,
    /// Up/down.
    Z,
    /// Rotate the facing (value in degrees).
    O,
}

/// One `.modify` stat/combat leaf. Every arm of the family routes through a single reference
/// helper that strips and re-casts a *spell* — five client buffs plus eighteen custom "Custom QA
/// Mod …" server spells — so the leaf is identified by its spell id, not by an update field. That
/// is what makes `spellpower`/`spellcrit`/`meleehaste`/`rangehaste` expressible on 1.12 at all:
/// they have no client field, but they do have ordinary auras (22747 → `MOD_DAMAGE_DONE` +
/// `MOD_HEALING_DONE`, 15180 → `MOD_SPELL_CRIT_CHANCE`, 15181 → `MOD_MELEE_HASTE`, 15182 →
/// `MOD_RANGED_HASTE`).
///
/// upstream: classic/src/game/Chat/Level3.cpp `ModSpells` + the
/// `ChatHandler::HandleModify*Command` callers of `ModifyStatCommandHelper`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModStat {
    /// `.modify strength` — spell 13372.
    Strength,
    /// `.modify agility` — spell 13365.
    Agility,
    /// `.modify stamina` — spell 13370; the reference also refills health to 100%.
    Stamina,
    /// `.modify intellect` — spell 13366; the reference also refills mana to full.
    Intellect,
    /// `.modify spirit` — spell 13368.
    Spirit,
    /// `.modify armor` — spell 15170.
    Armor,
    /// `.modify holyresist` — spell 15171.
    HolyResist,
    /// `.modify fireresist` — spell 15172.
    FireResist,
    /// `.modify natureresist` — spell 15173.
    NatureResist,
    /// `.modify frostresist` — spell 15174.
    FrostResist,
    /// `.modify shadowresist` — spell 15175.
    ShadowResist,
    /// `.modify arcaneresist` — spell 15176.
    ArcaneResist,
    /// `.modify ap` — spell 15177.
    MeleeAttackPower,
    /// `.modify rangeap` — spell 15178.
    RangedAttackPower,
    /// `.modify spellpower` — spell 22747.
    SpellPower,
    /// `.modify crit` — spell 15179.
    MeleeCrit,
    /// `.modify spellcrit` — spell 15180.
    SpellCrit,
    /// `.modify meleehaste` — spell 15181.
    MeleeHaste,
    /// `.modify rangehaste` — spell 15182.
    RangedHaste,
    /// `.modify spellhaste` — spell 15183.
    SpellHaste,
    /// `.modify parry` — spell 15184.
    ParryChance,
    /// `.modify dodge` — spell 15185.
    DodgeChance,
    /// `.modify block` — spell 15186.
    BlockChance,
}

impl ModStat {
    /// Every leaf of the family, in the order `HandleResetModsCommand` strips them — the order
    /// `enum ModSpells` declares, except that the strip block moves `SPELL_MOD_SPELL_POWER` from
    /// after `SPELL_MOD_SPIRIT` to between the two attack-power rows. `.reset mods` walks this to
    /// remove all 23.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleResetModsCommand`'s
    /// `RemoveAurasDueToSpell` block (Level3.cpp:7113-7135)
    pub const ALL: [Self; 23] = [
        Self::Strength,
        Self::Agility,
        Self::Stamina,
        Self::Intellect,
        Self::Spirit,
        Self::Armor,
        Self::HolyResist,
        Self::FireResist,
        Self::NatureResist,
        Self::FrostResist,
        Self::ShadowResist,
        Self::ArcaneResist,
        Self::MeleeAttackPower,
        Self::RangedAttackPower,
        Self::SpellPower,
        Self::MeleeCrit,
        Self::SpellCrit,
        Self::MeleeHaste,
        Self::RangedHaste,
        Self::SpellHaste,
        Self::ParryChance,
        Self::DodgeChance,
        Self::BlockChance,
    ];

    /// The `ModSpells` id this leaf strips and re-casts.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ModSpells` (Level3.cpp:7072-7100)
    #[must_use]
    pub fn spell(self) -> u32 {
        match self {
            Self::Strength => 13372,
            Self::Agility => 13365,
            Self::Stamina => 13370,
            Self::Intellect => 13366,
            Self::Spirit => 13368,
            Self::SpellPower => 22747,
            Self::Armor => 15170,
            Self::HolyResist => 15171,
            Self::FireResist => 15172,
            Self::NatureResist => 15173,
            Self::FrostResist => 15174,
            Self::ShadowResist => 15175,
            Self::ArcaneResist => 15176,
            Self::MeleeAttackPower => 15177,
            Self::RangedAttackPower => 15178,
            Self::MeleeCrit => 15179,
            Self::SpellCrit => 15180,
            Self::MeleeHaste => 15181,
            Self::RangedHaste => 15182,
            Self::SpellHaste => 15183,
            Self::ParryChance => 15184,
            Self::DodgeChance => 15185,
            Self::BlockChance => 15186,
        }
    }

    /// The name the confirmation line reports ("You changed `<name>` of `<target>` to `<n>`.").
    ///
    /// upstream: the `statName` literal each `HandleModify*Command` passes to
    /// `ModifyStatCommandHelper`
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Strength => "Strength",
            Self::Agility => "Agility",
            Self::Stamina => "Stamina",
            Self::Intellect => "Intellect",
            Self::Spirit => "Spirit",
            Self::Armor => "Armor",
            Self::HolyResist => "Holy Resistance",
            Self::FireResist => "Fire Resistance",
            Self::NatureResist => "Nature Resistance",
            Self::FrostResist => "Frost Resistance",
            Self::ShadowResist => "Shadow Resistance",
            Self::ArcaneResist => "Arcane Resistance",
            Self::MeleeAttackPower => "Melee Attack Power",
            Self::RangedAttackPower => "Ranged Attack Power",
            Self::SpellPower => "Spell Power",
            Self::MeleeCrit => "Melee Crit",
            Self::SpellCrit => "Spell Crit",
            Self::MeleeHaste => "Melee Haste",
            Self::RangedHaste => "Ranged Haste",
            Self::SpellHaste => "Spell Haste",
            Self::BlockChance => "Block Chance",
            Self::DodgeChance => "Dodge Chance",
            Self::ParryChance => "Parry Chance",
        }
    }

    /// The `modifyCommandTable` row name this leaf answers to, or `None` if `name` is not one.
    ///
    /// upstream: the `modifyCommandTable` stat/combat rows (Chat.cpp:479-501)
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "strength" => Self::Strength,
            "agility" => Self::Agility,
            "stamina" => Self::Stamina,
            "intellect" => Self::Intellect,
            "spirit" => Self::Spirit,
            "armor" => Self::Armor,
            "holyresist" => Self::HolyResist,
            "fireresist" => Self::FireResist,
            "natureresist" => Self::NatureResist,
            "frostresist" => Self::FrostResist,
            "shadowresist" => Self::ShadowResist,
            "arcaneresist" => Self::ArcaneResist,
            "ap" => Self::MeleeAttackPower,
            "rangeap" => Self::RangedAttackPower,
            "spellpower" => Self::SpellPower,
            "crit" => Self::MeleeCrit,
            "spellcrit" => Self::SpellCrit,
            "meleehaste" => Self::MeleeHaste,
            "rangehaste" => Self::RangedHaste,
            "spellhaste" => Self::SpellHaste,
            "block" => Self::BlockChance,
            "dodge" => Self::DodgeChance,
            "parry" => Self::ParryChance,
            _ => return None,
        })
    }
}

/// The `.quest` subcommands. upstream: `questCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestCommand {
    /// `.quest add <id>` — upstream: `HandleQuestAddCommand`.
    Add {
        /// Quest id.
        quest: u32,
    },
    /// `.quest complete <id>` — upstream: `HandleQuestCompleteCommand`.
    Complete {
        /// Quest id.
        quest: u32,
    },
    /// `.quest remove <id>` — upstream: `HandleQuestRemoveCommand`.
    Remove {
        /// Quest id.
        quest: u32,
    },
    /// `.quest start <id>` — adds the quest AND fires the accept script on the selected
    /// giver, the way a live accept does. A test affordance with no reference counterpart
    /// (`.quest add` passes a null giver), for exercising quest-accept scripts through the
    /// headless client harness.
    Start {
        /// Quest id.
        quest: u32,
    },
}

/// The `.npc` subcommands. upstream: `npcCommandTable`.
#[derive(Debug, Clone, PartialEq)]
pub enum NpcCommand {
    /// `.npc info` (selection) — upstream: `HandleNpcInfoCommand`.
    Info,
    /// `.npc add <entry>` — spawns and persists. upstream: `HandleNpcAddCommand`.
    Add {
        /// `creature_template` entry.
        entry: u32,
    },
    /// `.npc delete` (selection) — despawns and removes the spawn row.
    /// upstream: `HandleNpcDeleteCommand`.
    Delete,
    /// `.npc factionid <id>` (selection) — sets the creature's faction template.
    /// upstream: `HandleNpcFactionIdCommand`.
    FactionId {
        /// `FactionTemplate.dbc` id.
        faction: u32,
    },
    /// `.npc flag <flags>` (selection) — sets `npcflags`. upstream: `HandleNpcFlagCommand`.
    Flag {
        /// The `npcflags` bitmask.
        flags: u32,
    },
    /// `.npc setmodel <display>` (selection) — upstream: `HandleNpcSetModelCommand`.
    SetModel {
        /// `CreatureDisplayInfo.dbc` id.
        display: u32,
    },
    /// `.npc changelevel <level>` (selection) — upstream: `HandleNpcChangeLevelCommand`.
    ChangeLevel {
        /// New level.
        level: u8,
    },
    /// `.npc changeentry <entry>` (selection) — re-templates the creature in place, keeping its
    /// guid. upstream: `HandleNpcChangeEntryCommand`.
    ChangeEntry {
        /// The `creature_template` entry to become.
        entry: u32,
    },
    /// `.npc allowmove` — toggles the server-wide creature-movement switch. upstream:
    /// `HandleNpcAllowMovementCommand`.
    AllowMove,
    /// `.npc group info` (selection) — the selected creature's spawn group: id, name, whether the
    /// creature holds the formation master slot, and the group's live membership.
    /// upstream: `HandleNpcGroupInfoCommand`.
    GroupInfo,
    /// `.npc formation info` (selection) — the formation the selected creature stands in: current
    /// shape, spread, master movement, options, comment and the slot map.
    /// upstream: `HandleNpcFormationInfoCommand`.
    FormationInfo,
    /// `.npc formation reset` (selection) — puts the formation's shape back to its
    /// `spawn_group_formation` template. upstream: `HandleNpcFormationResetCommand`.
    FormationReset,
    /// `.npc formation switch <shape>` (selection) — re-shapes the live formation.
    /// upstream: `HandleNpcFormationSwitchCommand`.
    FormationSwitch {
        /// `SpawnGroupFormationType`: 0 random … 6 circle the leader.
        shape: u32,
    },
    /// `.npc additem <item> [maxcount] [incrtime]` (selection) — adds a row to the selected
    /// creature's `npc_vendor` list, live and on disk. upstream: `HandleNpcAddVendorItemCommand`.
    AddItem {
        /// `item_template` entry (a bare id or a chat item link).
        item: u32,
        /// Limited stock (`0` = unlimited); requires a non-zero `incrtime`.
        max_count: u32,
        /// Seconds per restock step (`0` = never restocks); requires a non-zero `maxcount`.
        incr_time: u32,
    },
    /// `.npc delitem <item>` (selection) — removes a row from the selected vendor's `npc_vendor`
    /// list, live and on disk. upstream: `HandleNpcDelVendorItemCommand`.
    DelItem {
        /// `item_template` entry (a bare id or a chat item link).
        item: u32,
    },
    /// `.npc setmovetype <0|1|2>` (selection) — idle / random / waypoint.
    /// upstream: `HandleNpcSetMoveTypeCommand`.
    SetMoveType {
        /// `MovementGeneratorType`: 0 idle, 1 random, 2 waypoint.
        kind: u8,
    },
    /// `.npc spawndist <dist>` (selection) — the wander radius. upstream: `HandleNpcSpawnDistCommand`.
    SpawnDist {
        /// Wander radius in yards.
        dist: f32,
    },
    /// `.npc spawntime <secs>` (selection) — the respawn delay. upstream: `HandleNpcSpawnTimeCommand`.
    SpawnTime {
        /// Respawn delay in seconds.
        secs: u32,
    },
    /// `.npc say <text>` (selection) — upstream: `HandleNpcSayCommand`.
    Say {
        /// The line to speak.
        text: String,
    },
    /// `.npc yell <text>` (selection) — upstream: `HandleNpcYellCommand`.
    Yell {
        /// The line to yell.
        text: String,
    },
    /// `.npc textemote <text>` (selection) — upstream: `HandleNpcTextEmoteCommand`.
    TextEmote {
        /// The emote line.
        text: String,
    },
    /// `.npc move` (selection) — relocates the spawn to the GM's position.
    /// upstream: `HandleNpcMoveCommand`.
    Move,
    /// `.npc evade` (selection) — forces the creature to evade home. upstream: `HandleNpcEvadeCommand`.
    Evade,
    /// `.npc despawn` (selection) — despawns the creature. upstream: the `despawn` arm.
    Despawn,
    /// `.npc follow` (selection) — the creature follows the GM. upstream: `HandleNpcFollowCommand`.
    Follow,
    /// `.npc unfollow` (selection) — stops the creature following. upstream:
    /// `HandleNpcUnFollowCommand`.
    Unfollow,
    /// `.npc tame` (selection) — tames the selected beast as the GM's pet. upstream:
    /// `HandleNpcTameCommand`.
    Tame,
    /// `.npc tempspawn <entry> <secs>` — summons a timed creature at the GM. upstream:
    /// `HandleNpcTempSpawnCommand`.
    TempSpawn {
        /// `creature_template` entry.
        entry: u32,
        /// Despawn timer in seconds.
        secs: u32,
    },
    /// `.npc playemote <emote>` (selection) — plays a one-shot emote. upstream:
    /// `HandleNpcPlayEmoteCommand`.
    PlayEmote {
        /// The `Emote.dbc` id.
        emote: u32,
    },
    /// `.npc addweapon` — a faithful no-op: classic's handler is commented out and returns true.
    /// upstream: `HandleNpcAddWeaponCommand`.
    AddWeapon,
    /// `.npc name` — a faithful no-op: classic's handler is commented out. upstream:
    /// `HandleNpcNameCommand`.
    Name,
    /// `.npc subname` — a faithful no-op: classic's handler is commented out. upstream:
    /// `HandleNpcSubNameCommand`.
    SubName,
    /// `.npc threat` (selection) — prints the creature's threat list. upstream:
    /// `HandleNpcThreatCommand`.
    Threat,
    /// `.npc showloot` (selection) — prints the creature's current loot. upstream:
    /// `HandleNpcShowLootCommand`.
    ShowLoot,
    /// `.npc aiinfo` (selection) — prints the creature's script name and spell-list id. upstream:
    /// `HandleNpcAIInfoCommand`.
    AiInfo,
    /// `.npc spelllist` (selection) — prints the creature's data-driven spell list. upstream:
    /// `HandleNpcListSpells`.
    SpellList,
    /// `.npc whisper <player> <text>` (selection) — the creature whispers to a named player.
    /// upstream: `HandleNpcWhisperCommand`.
    Whisper {
        /// The recipient player's name.
        player: String,
        /// The whispered line.
        text: String,
    },
}

/// The `.gobject` subcommands. upstream: `gobjectCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GobjectCommand {
    /// `.gobject add <entry>` — spawns and persists. upstream: `HandleGameObjectAddCommand`.
    Add {
        /// `gameobject_template` entry.
        entry: u32,
    },
    /// `.gobject delete <guid>` — upstream: `HandleGameObjectDeleteCommand`.
    Delete {
        /// The spawn's low guid.
        guid: u32,
    },
    /// `.gobject activate <guid>` — toggles the object's state (open/close, on/off).
    /// upstream: `HandleGameObjectActivateCommand`.
    Activate {
        /// The spawn's low guid.
        guid: u32,
    },
    /// `.gobject despawn <guid>` — removes the object from the map without deleting its spawn row
    /// (it returns on the next reload). upstream: the `despawn` arm.
    Despawn {
        /// The spawn's low guid.
        guid: u32,
    },
    /// `.gobject near [dist]` — lists the *spawn table* rows within `dist` yards of the GM
    /// (default 10), nearest first, each with its spawn-group id and whether it is in the world
    /// right now. A row marked not spawned exists in the database but is despawned or waiting out
    /// a respawn timer, which is exactly what `.gobject nearspawned` cannot show you.
    /// upstream: `HandleGameObjectNearCommand`, which queries the `gameobject` table rather than
    /// the grid.
    Near {
        /// Search radius in yards.
        distance: f32,
    },
    /// `.gobject nearspawned [dist]` — lists the game objects actually *in the world* within
    /// `dist` yards of the GM (default 10), each with its spawn-group id. The difference from
    /// `.gobject near` is the source: this one walks the grid, so a database spawn that is
    /// despawned right now does not appear. upstream: `HandleGameObjectNearSpawnedCommand`, a
    /// `Cell::VisitGridObjects` search.
    NearSpawned {
        /// Search radius in yards.
        distance: f32,
    },
    /// `.gobject target [entry]` — details of the nearest loaded object (optionally filtered by
    /// entry). upstream: `HandleGameObjectTargetCommand`.
    Target {
        /// Restrict to this `gameobject_template` entry, if given.
        entry: Option<u32>,
    },
    /// `.gobject move <guid> [x y z]` — repositions the object (to the GM if no coords given).
    /// upstream: `HandleGameObjectMoveCommand`.
    Move {
        /// The spawn's low guid.
        guid: u32,
        /// The destination, or `None` to use the GM's position.
        pos: Option<(f32, f32, f32)>,
    },
    /// `.gobject respawn <guid> [seconds]` — raises a despawned object. An already-spawned object
    /// is left alone; a spawned-by-default one comes straight back; a script-spawned one is
    /// refused without the `seconds` up-time. upstream:
    /// `HandleGameObjectRespawnCommand` (`IsSpawned` → ok, `IsSpawnedByDefault` → `Respawn`, else
    /// `SetRespawnTime` + `Refresh`).
    Respawn {
        /// The spawn's low guid.
        guid: u32,
        /// The up-time for a script-spawned object, in seconds.
        despawn_secs: Option<u32>,
    },
    /// `.gobject turn <guid> [orientation]` — reorients the object (to the GM's facing if omitted).
    /// upstream: `HandleGameObjectTurnCommand`.
    Turn {
        /// The spawn's low guid.
        guid: u32,
        /// The new orientation in radians, or `None` to use the GM's facing.
        orientation: Option<f32>,
    },
}

/// Which account field a `.lookup account` matches. upstream: `lookupAccountCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountLookup {
    /// `email` — the account's email address.
    Email,
    /// `ip` — the account's last logon address.
    Ip,
    /// `name` — the account's username.
    Name,
    /// `all` — every account that ever logged on.
    All,
}

/// Which account field a `.lookup player` matches. upstream: `lookupPlayerCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerLookup {
    /// `account` — the account's username.
    Account,
    /// `email` — the account's email address.
    Email,
    /// `ip` — the account's last logon address.
    Ip,
}

/// What a `.lookup` searches. upstream: `lookupCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKind {
    /// `item_template` names → item links.
    Item,
    /// `creature_template` names.
    Creature,
    /// `gameobject_template` names.
    Object,
    /// `quest_template` titles → quest links.
    Quest,
    /// `spell_template` names → spell links.
    Spell,
    /// `game_tele` location names.
    Tele,
    /// `SkillLine.dbc` names.
    Skill,
    /// `AreaTable.dbc` names.
    Area,
    /// `Faction.dbc` names.
    Faction,
    /// `TaxiNodes.dbc` names.
    TaxiNode,
    /// `ItemSet.dbc` names.
    ItemSet,
    /// `game_event` descriptions.
    Event,
    /// `pool_template` descriptions.
    Pool,
}

impl GmCommand {
    /// The `security_level` tier required, transcribed row by row from the reference's command
    /// table. **Per leaf, not per family**: sibling rows under one parent routinely differ
    /// (`.npc say` is `SEC_MODERATOR` while `.npc info` is `SEC_ADMINISTRATOR`), and the parent
    /// row's own `SEC_*` never gates anything — `ChatHandler::FindCommand` skips `isAvailable`
    /// for any entry carrying a `ChildCommands` table, so only the leaf's column is checked.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `getCommandTable` (the `SEC_*` column of every
    /// row of `commandTable` and its sub-tables).
    // One arm per leaf; the length is the command table, not complexity.
    #[expect(clippy::too_many_lines)]
    // Two families need a tier arm apiece BEFORE their catch-all, so a leaf that shares a tier with
    // an earlier arm cannot simply join it: `.npc info` is ADMINISTRATOR while `.npc <most>` is
    // GAMEMASTER, and match order is what makes both true.
    #[expect(
        clippy::match_same_arms,
        reason = "sub-family arms are ordered, not mergeable"
    )]
    #[must_use]
    pub fn required_level(&self) -> u8 {
        match self {
            // ---- SEC_PLAYER ----
            // `{ "wr", SEC_PLAYER, … }`, `{ "dismount", SEC_PLAYER, … }`,
            // combatCommandTable `{ "list", SEC_PLAYER, … }`.
            // `{ "wr", SEC_PLAYER }`, `{ "dismount", SEC_PLAYER }`, `{ "save", SEC_PLAYER }`,
            // `{ "start", SEC_PLAYER }` and combatCommandTable's `{ "list", SEC_PLAYER }`.
            // `{ "wr", SEC_PLAYER }`, `{ "dismount", SEC_PLAYER }`, `{ "save", SEC_PLAYER }`,
            // `{ "start", SEC_PLAYER }`, `{ "help", SEC_PLAYER }`, `{ "commands", SEC_PLAYER }`
            // and combatCommandTable's `{ "list", SEC_PLAYER }`.
            Self::WhisperRestriction { .. }
            | Self::Dismount
            | Self::CombatList
            | Self::Save
            | Self::Start
            | Self::Help { .. }
            // `{ "info", SEC_PLAYER }` (Chat.cpp:797) and `{ "motd", SEC_PLAYER }` (:799).
            | Self::Server(ServerCommand::Info | ServerCommand::Motd)
            | Self::Commands => security::PLAYER,

            // ---- SEC_MODERATOR ----
            // modifyCommandTable's MODERATOR rows: hp/mana/rage/energy/money/speed/swim/scale/
            // bwalk/aspeed/faction/tp/mount/honor/drunk.
            Self::Modify(
                Modify::Money { .. }
                | Modify::Hp { .. }
                | Modify::Mana { .. }
                | Modify::Speed { .. }
                | Modify::Scale { .. }
                | Modify::Rage { .. }
                | Modify::Energy { .. }
                | Modify::Swim { .. }
                | Modify::Bwalk { .. }
                | Modify::Aspeed { .. }
                | Modify::Faction { .. }
                | Modify::Drunk { .. }
                | Modify::Mount { .. }
                | Modify::Honor { .. }
                | Modify::TalentPoints { .. },
            )
            // `.mount <display>` is this port's display-id mount (there is no top-level `mount`
            // row upstream), so it inherits the `.modify mount` row's tier.
            | Self::Mount { .. }
            // goCommandTable: every row but `next` is SEC_MODERATOR, including the bare `""`.
            | Self::Gps
            | Self::GoXyz { .. }
            | Self::GoSpawn { .. }
            | Self::GoTaxinode { .. }
            | Self::GoTrigger { .. }
            | Self::GoGrid { .. }
            | Self::GoWarp { .. }
            | Self::GoXy { .. }
            | Self::GoZoneXy { .. }
            | Self::GoGraveyard { .. }
            | Self::Recall
            // channelCommandTable: both rows are SEC_MODERATOR (Chat.cpp:173-174).
            | Self::ChannelList { .. }
            | Self::ChannelStatic { .. }
            | Self::SaveAll
            // teleCommandTable `name`/`group`/`""`.
            | Self::Tele { .. }
            | Self::TeleGroup { .. }
            | Self::TeleName { .. }
            | Self::GroupGo { .. }
            // lookupCommandTable's two MODERATOR rows.
            | Self::Lookup {
                kind: LookupKind::Tele | LookupKind::Area,
                ..
            }
            // learnCommandTable `all_lang`/`all_default`.
            | Self::LearnAll(LearnAll::Languages | LearnAll::Default)
            // npcCommandTable's MODERATOR rows: say/yell/textemote/whisper.
            | Self::Npc(
                NpcCommand::Say { .. }
                | NpcCommand::Yell { .. }
                | NpcCommand::TextEmote { .. }
                | NpcCommand::Whisper { .. },
            )
            // sendCommandTable `{ "mail", SEC_MODERATOR, … }` (Chat.cpp:725) — the one leaf of the
            // family below SEC_ADMINISTRATOR.
            | Self::Send(SendCommand::Mail { .. })
            | Self::Announce { .. }
            | Self::Notify { .. }
            | Self::Mute { .. }
            | Self::Unmute { .. }
            | Self::Whispers { .. }
            | Self::Summon { .. }
            | Self::Appear { .. }
            // debugPlayCommandTable `{ "petdismiss", SEC_MODERATOR, … }` (Chat.cpp:188).
            | Self::Debug(DebugCommand::PlayPetDismiss { .. })
            | Self::TaxiCheat { .. } => security::MODERATOR,

            // ---- SEC_GAMEMASTER ----
            // modifyCommandTable's GAMEMASTER rows: rep/standstate/morph/gender.
            Self::Modify(
                Modify::Rep { .. }
                | Modify::StandState { .. }
                | Modify::Gender { .. }
                | Modify::Morph { .. },
            )
            // `.morph <display>`/`.demorph`: `modify morph` and the top-level `demorph` row.
            | Self::Morph { .. }
            | Self::Demorph
            | Self::RepairItems
            | Self::Kick { .. }
            | Self::WaterWalk { .. }
            | Self::ItemMove { .. }
            // testingCommandTable `{ "bags", SEC_GAMEMASTER, … }`.
            | Self::Bags
            | Self::Guid
            // gobjectCommandTable: every row is SEC_GAMEMASTER.
            | Self::Gobject(_)
            | Self::CombatStop
            // eventCommandTable / poolCommandTable / battlegroundCommandTable / honorCommandTable /
            // petCommandTable: every row is SEC_GAMEMASTER.
            | Self::EventList { .. }
            | Self::EventInfo { .. }
            // characterCommandTable `{ "rename", SEC_GAMEMASTER, … }` (Chat.cpp:163) and
            // `{ "reputation", SEC_GAMEMASTER, … }` (:164).
            | Self::CharacterRename { .. }
            | Self::CharacterReputation { .. }
            // lootCommandTable `{ "stats", SEC_GAMEMASTER, … }` (Chat.cpp:441).
            | Self::LootStats { .. }
            // `.server corpses` is `{ "corpses", SEC_GAMEMASTER, … }` (Chat.cpp:791) — the one
            // `serverCommandTable` row above SEC_PLAYER that is not administration.
            | Self::Server(ServerCommand::Corpses)
            | Self::Bg(_)
            | Self::Pool(_)
            | Self::EventStart { .. }
            | Self::EventStop { .. }
            | Self::Honor(_)
            | Self::PetLevelLoyalty { .. }
            | Self::PInfo { .. }
            // guildCommandTable: every row is SEC_GAMEMASTER.
            | Self::Guild(_)
            // learnCommandTable `all_gm`/`all_crafts`/`all_recipes`.
            | Self::LearnAll(LearnAll::Gm | LearnAll::Crafts | LearnAll::Recipes { .. })
            // lookupCommandTable `event`/`pool`.
            | Self::Lookup {
                kind: LookupKind::Event | LookupKind::Pool,
                ..
            }
            // lookupCommandTable `account`/`player` and every row beneath them (Chat.cpp:402-421).
            | Self::LookupAccount { .. }
            | Self::LookupPlayer { .. }
            // wpCommandTable `{ "show", SEC_GAMEMASTER, … }` (`Chat.cpp:836`), and the same tier
            // on `add` (:837) and `modify` (:838). `export` is SEC_ADMINISTRATOR (:839) and is
            // matched separately below — folding it in here compiles, passes every functional test,
            // and silently drops the leaf a tier.
            | Self::WpInfo
            | Self::WpShow(_)
            | Self::Wp(WpCommand::Add { .. } | WpCommand::Modify(_))
            // triggerCommandTable: all three rows are SEC_GAMEMASTER (Chat.cpp:820-822).
            | Self::Trigger { .. }
            | Self::TriggerActive
            | Self::TriggerNear { .. } => security::GAMEMASTER,
            // `.bot self` and `.bot pol` target the player's own live character (used by
            // SilvermoonBrain's Auto toggle and Rotation/Policy panel).
            Self::Bot(BotAction::SelfToggle { .. } | BotAction::Policy(_)) => security::PLAYER,
            // `.bot` roster / factory / AHbot operations remain GM-only.
            Self::Bot(_) => security::GAMEMASTER,

            // The npc rows that are NOT SEC_GAMEMASTER are enumerated above (say/yell/textemote/
            // whisper at MODERATOR) and below (info/threat/playemote/addweapon/allowmove/
            // changeentry at ADMINISTRATOR); every remaining npcCommandTable row is SEC_GAMEMASTER
            // — including `additem`/`delitem` (Chat.cpp:533/:539).
            Self::Npc(
                NpcCommand::Info
                | NpcCommand::Threat
                | NpcCommand::PlayEmote { .. }
                | NpcCommand::AddWeapon
                | NpcCommand::AllowMove
                | NpcCommand::ChangeEntry { .. },
            ) => security::ADMINISTRATOR,
            Self::Npc(_) => security::GAMEMASTER,

            // ---- SEC_ADMINISTRATOR ----
            // modifyCommandTable's ADMINISTRATOR rows: every `ModifyStatCommandHelper` leaf —
            // the five primary stats, armor and the six resistances, ap/rangeap, spellpower,
            // crit/spellcrit, meleehaste/rangehaste/spellhaste, block/dodge/parry. All 23 carry
            // `SEC_ADMINISTRATOR` in `modifyCommandTable` (Chat.cpp:479-501), verified row by row.
            Self::Modify(Modify::Stat { .. })
            | Self::AddItem { .. }
            // characterDeletedCommandTable `{ "restore", SEC_ADMINISTRATOR, … }` (Chat.cpp:153) —
            // the one leaf of that table an in-game administrator can reach; its three siblings are
            // SEC_CONSOLE and are matched below.
            | Self::CharacterDeletedRestore { .. }
            // sendCommandTable's other three rows (Chat.cpp:724, :726, :727); `mail` is matched a
            // tier above, so this arm must stay below it. The three `sendMassCommandTable` rows
            // (Chat.cpp:715-717) are all SEC_ADMINISTRATOR too — including `mass mail`, whose
            // single-target sibling is the family's one SEC_MODERATOR row.
            | Self::Send(
                SendCommand::Items { .. }
                    | SendCommand::Money { .. }
                    | SendCommand::Message { .. }
                    | SendCommand::MassMail { .. }
                    | SendCommand::MassMoney { .. }
                    | SendCommand::MassItems { .. },
            )
            // ticketsCommandTable `{ "queue", SEC_ADMINISTRATOR, … }` (Chat.cpp:891) — the row
            // itself is SEC_GAMEMASTER, but closing the queue is an administrator's switch.
            | Self::TicketsQueue { .. }
            // debugCommandTable `{ "bg", SEC_ADMINISTRATOR, … }` (Chat.cpp:242). The `debug`
            // head row is SEC_MODERATOR, but a head row's tier never gates a leaf.
            | Self::Debug(DebugCommand::Bg)
            | Self::LevelUp { .. }
            // learnCommandTable's bare `""` row and `all_myclass`/`all_myspells`/`all_mytalents`.
            | Self::Learn { .. }
            | Self::LearnAll(
                LearnAll::All | LearnAll::MyTalents | LearnAll::MySpells | LearnAll::MyClass,
            )
            | Self::Unlearn { .. }
            | Self::SetSkill { .. }
            | Self::Die
            // `.kill` has no upstream row; it is `.die` applied to a selection, and takes that tier.
            | Self::Kill
            | Self::Weather { .. }
            // castCommandTable: all five rows (`back`/`dist`/`self`/`target` and the bare `""`)
            // carry `SEC_ADMINISTRATOR` (Chat.cpp:144-148), verified row by row.
            | Self::Cast { .. }
            | Self::CastBack { .. }
            | Self::CastDist { .. }
            | Self::CastSelf { .. }
            | Self::CastTarget { .. }
            | Self::Revive
            // cooldownCommandTable: all three rows are `SEC_ADMINISTRATOR` (Chat.cpp:180-182).
            | Self::ClearCooldowns { .. }
            | Self::CooldownList
            | Self::CooldownClearClientSide
            | Self::Quest(_)
            // listCommandTable: all six rows are SEC_ADMINISTRATOR (Chat.cpp:396-401).
            | Self::List(_)
            // instanceCommandTable: all four rows are SEC_ADMINISTRATOR (Chat.cpp:362-365).
            | Self::Link(_)
            | Self::Instance(_)
            // teleCommandTable's two content-editing rows (Chat.cpp:810-811).
            | Self::TeleAdd { .. }
            | Self::TeleDel { .. }
            | Self::Respawn
            | Self::Aura { .. }
            | Self::Unaura { .. }
            | Self::MaxSkill
            // gmCommandTable: every row is SEC_ADMINISTRATOR, the bare `""` arm included.
            | Self::GmMode { .. }
            | Self::GmChat { .. }
            | Self::GmUnkillable { .. }
            | Self::GmFly { .. }
            | Self::GmMountUp { .. }
            | Self::GmSetView
            | Self::GmIngame
            | Self::GmList
            | Self::GmVisible { .. }
            // resetCommandTable: every row is SEC_ADMINISTRATOR.
            | Self::Reset(_)
            // movementCommandTable `{ "cometome", SEC_ADMINISTRATOR, … }`.
            | Self::ComeToMe
            | Self::Bank
            | Self::AddItemSet { .. }
            | Self::Stable
            | Self::LinkGrave { .. }
            | Self::NearGrave
            | Self::ShowArea { .. }
            | Self::HideArea { .. }
            | Self::ExploreCheat { .. }
            | Self::Distance
            | Self::Los
            | Self::Damage { .. }
            // goCommandTable's one ADMINISTRATOR row.
            | Self::GoNext { .. }
            // worldStateTable `scourgeinvasion` — every row of it is SEC_ADMINISTRATOR.
            | Self::Scourge { .. }
            // worldStateTable and both its child tables are SEC_ADMINISTRATOR throughout
            // (Chat.cpp:843-867), the `{ "worldstate", SEC_ADMINISTRATOR, … }` head included.
            | Self::WorldState(_)
            // auctionCommandTable: every row is SEC_ADMINISTRATOR, the `{ "auction", … }` head
            // included (Chat.cpp:106-114, :911).
            | Self::Auction(_)
            // wpCommandTable `{ "export", SEC_ADMINISTRATOR, … }` (`Chat.cpp:839`) — the ONE row of
            // that table above GAMEMASTER, and the reason `.wp` cannot take a single tier arm.
            | Self::Wp(WpCommand::Export { .. })
            | Self::Lookup { .. } => security::ADMINISTRATOR,

            // ---- SEC_CONSOLE ----
            // characterDeletedCommandTable `{ "delete", SEC_CONSOLE, … }` (Chat.cpp:151),
            // `{ "list", SEC_CONSOLE, … }` (:152) and `{ "old", SEC_CONSOLE, … }` (:154). Above
            // every in-game tier by design: listing and permanently erasing deleted characters is
            // an operator action, run through the admin endpoint.
            Self::CharacterDeletedList { .. }
            | Self::CharacterDeletedDelete { .. }
            | Self::CharacterDeletedOld { .. } => security::CONSOLE,
        }
    }
}

/// Where `.gm mountup` reads the mount from. upstream: the arg forms of
/// `HandleGMMountUpCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GmMountSource {
    /// `.gm mountup <displayid>` — an explicit `CreatureDisplayInfo.dbc` id.
    Display(u32),
    /// `.gm mountup target` — the selected creature's current display id.
    Target,
    /// `.gm mountup [fast|slow]` — a random unusual mount cast on the GM.
    /// upstream: `ModifyMountCommandHelper(m_session->GetPlayer(), args)`
    Random(MountSpeed),
}

/// Which speed of mount `.modify mount` and `.gm mountup` draw a random one from. upstream: the
/// `fast` / `slow` literals of `ModifyMountCommandHelper`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountSpeed {
    /// No literal: `fast` from level 60, `slow` from 40, else neither (a novelty mount).
    ByLevel,
    /// `fast` — an epic-speed mount.
    Fast,
    /// `slow` — a normal-speed mount.
    Slow,
}

impl MountSpeed {
    /// The speed an argument word asks for, read as `ModifyMountCommandHelper`'s two
    /// `ExtractLiteralArg` calls read it: `fast` first, then `slow`, and anything else (or no word)
    /// leaves it to the target's level.
    /// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::ModifyMountCommandHelper`
    /// (:2022-2033)
    fn from_word(word: Option<&str>) -> Self {
        match word {
            Some(word) if is_literal_arg(word, "fast") => Self::Fast,
            Some(word) if is_literal_arg(word, "slow") => Self::Slow,
            _ => Self::ByLevel,
        }
    }
}

/// A `.guild` sub-command. The guild is named in quotes wherever the leaf needs one, and the
/// optional `[$player]` defaults to your selection, else yourself — so `.guild invite "My Guild"`
/// with nothing selected invites you. Only `uninvite` and `rank` take no guild name: they act on
/// whichever guild the target is already in, which need not be the issuer's.
///
/// upstream: classic/src/game/Chat/Chat.cpp `guildCommandTable` (:338)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuildGmAction {
    /// `.guild create [$player] "guildname"` — found a guild led by the target.
    Create {
        /// The character who becomes its guild master; omitted means your selection, else yourself.
        player: Option<String>,
        /// The new guild's name, in quotes.
        guild: String,
    },
    /// `.guild invite [$player] "guildname"` — add a character to the named guild.
    Invite {
        /// The character to add; omitted means your selection, else yourself.
        player: Option<String>,
        /// The guild to add them to, in quotes.
        guild: String,
    },
    /// `.guild uninvite [$player]` — remove a character from whichever guild they belong to.
    Uninvite {
        /// The character to remove; omitted means your selection, else yourself.
        player: Option<String>,
    },
    /// `.guild rank [$player] <rank>` — set a character's rank in their own guild.
    Rank {
        /// The character whose rank changes; omitted means your selection, else yourself.
        player: Option<String>,
        /// The new rank index; `0` is guild master and hands leadership over, demoting the old
        /// master to officer.
        rank: u32,
    },
    /// `.guild delete "guildname"` — disband the named guild.
    Delete {
        /// The guild to disband, in quotes.
        guild: String,
    },
}

/// A `.bot` sub-command: drive the server-side playerbot population on demand. The name-bearing
/// variants carry the bot's character name (resolved to a guid on the manager thread); `List` and
/// `SelfToggle` carry none — `SelfToggle` targets the issuing player's own character in-map.
/// upstream: the `add|init|remove|list` arguments of `PlayerbotMgr::HandlePlayerbotMgrCommand` and
/// the `self` arm of `PlayerbotMgr::HandlePlayerbotCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotAction {
    /// `.bot self` (and `.bot self login`) — toggle bot AI on the commander's own live character.
    /// Unlike the other sub-commands it targets the issuing player (not a named server bot) and is
    /// handled in-map by the bot host. `persist` (the `login` suffix) also stores the choice so the
    /// AI re-attaches automatically the next time the player logs in.
    SelfToggle {
        /// `.bot self login` — persist the self-bot so it re-attaches on the next login.
        persist: bool,
    },
    /// `.bot list` — list the currently-online bots back to the commander.
    List,
    /// `.bot add <name>` — log the named bot into the world on demand.
    Add(String),
    /// `.bot remove <name>` — log the named online bot out.
    Remove(String),
    /// `.bot init <name>` / `.bot random <name>` — trigger a full gear/spell factory re-roll on the
    /// named online bot (the manager's `Randomize`).
    Init(String),
    /// `.bot <op> <name>` — run one operator factory action (gear/equip/upgrade/train/food/drink/
    /// potions/consumables/reagents/prepare/enchants/ammo/pet/levelup, and their quality variants)
    /// on the named online bot. upstream: `PlayerbotHolder::ProcessBotCommand`.
    Factory {
        /// Which factory action to run.
        op: crate::bot_host::FactoryOp,
        /// The bot character's name (resolved to a guid on the manager thread).
        name: String,
    },
    /// `.bot always <name>` — toggle "offline player ai" on the named character: it stays logged in
    /// as a bot regardless of the population target, persisted across restarts. A player's own
    /// character plays as a bot whenever its owner is not playing it, and steps aside when they log
    /// it in. upstream: the
    /// `always` arm of `PlayerbotMgr::HandlePlayerbotCommand` (`BotAlwaysOnline` + `freeAltBots`).
    Always {
        /// The character's name (resolved on the manager thread).
        name: String,
    },
    /// `.bot pol <subcommand>` — player-owned `SilvermoonBrain` policy/rotation query & update
    /// (`rotdefault`, `rot ...`, `rot+ ...`, `rot clear`, `show`).
    Policy(String),
    /// `.bot ahbot <stats|update|expire|<itemId>>` — drive the server-side AuctionHouseBot. The raw
    /// subcommand tail travels to the manager thread, which owns the AHbot state/store. upstream:
    /// `AhBot::HandleCommand`.
    Ahbot(String),
}

/// Maps a `.bot` factory sub-command token (lower-cased, may carry an `=<quality>`/`=<variant>`
/// suffix) to its [`FactoryOp`](crate::bot_host::FactoryOp), or `None` if it is not a factory op.
/// upstream: the `cmd == "..."` ladder in `PlayerbotHolder::ProcessBotCommand`.
fn parse_factory_op(token: &str) -> Option<crate::bot_host::FactoryOp> {
    use crate::bot_host::FactoryOp;
    // `ITEM_QUALITY_*`: normal/white 1, uncommon/green 2, rare/blue 3, epic/purple 4, legendary 5.
    Some(match token {
        "gear" | "equip" | "gear=best" | "equip=best" => FactoryOp::EquipGear { quality: 0 },
        "gear=green" | "gear=uncommon" | "equip=green" | "equip=uncommon" => {
            FactoryOp::EquipGear { quality: 2 }
        }
        "gear=blue" | "gear=rare" | "equip=blue" | "equip=rare" => {
            FactoryOp::EquipGear { quality: 3 }
        }
        "gear=purple" | "gear=epic" | "equip=purple" | "equip=epic" => {
            FactoryOp::EquipGear { quality: 4 }
        }
        "gear=partial" | "equip=partial" => FactoryOp::EquipPartial,
        "upgrade" | "gear=upgrade" | "equip=upgrade" => FactoryOp::UpgradeGear { sync: false },
        "equip=sync" => FactoryOp::UpgradeGear { sync: true },
        "train" | "learn" => FactoryOp::Train,
        "food" | "drink" => FactoryOp::Food,
        "potions" | "pots" => FactoryOp::Potions,
        "consumes" | "consumables" | "consums" => FactoryOp::Consumes,
        "regs" | "reg" | "reagents" => FactoryOp::Reagents,
        "prepare" | "prep" | "refresh" => FactoryOp::Prepare,
        "init=white" | "init=common" => FactoryOp::Init {
            quality: 1,
            sync: false,
        },
        "init=green" | "init=uncommon" => FactoryOp::Init {
            quality: 2,
            sync: false,
        },
        "init=blue" | "init=rare" => FactoryOp::Init {
            quality: 3,
            sync: false,
        },
        "init=epic" | "init=purple" => FactoryOp::Init {
            quality: 4,
            sync: false,
        },
        "init=legendary" | "init=yellow" => FactoryOp::Init {
            quality: 5,
            sync: false,
        },
        "init=sync" => FactoryOp::Init {
            quality: 5,
            sync: true,
        },
        "enchants" => FactoryOp::Enchants,
        "ammo" => FactoryOp::Ammo,
        "pet" => FactoryOp::Pet,
        "levelup" | "level" => FactoryOp::LevelUp,
        _ => return None,
    })
}

/// Why a command line did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// No such command. upstream: `LANG_NO_CMD` ("There is no such command").
    Unknown,
    /// Recognized, but the arguments are wrong; carries the usage line.
    Usage(&'static str),
}

/// `.lookup account …` / `.lookup player …` — the account-search leaves.
///
/// The pattern is `ExtractQuotedOrLiteralArg` (a quoted phrase, else one word), then an optional
/// `u32` limit defaulting to 100. An account name is `AccountMgr::normalizeString`ed — at most 16
/// characters, Latin letters upper-cased — and one that fails it is refused. `all` takes nothing
/// and always lists up to 1000.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleLookupAccount{Email,Ip,Name,All}Command` /
/// `HandleLookupPlayer{Ip,Account,Email}Command` (:4254-4435)
fn parse_lookup_accounts(sub: &str, mut args: &str) -> Result<GmCommand, ParseError> {
    const USAGE_ACCOUNT: &str =
        "Usage: .lookup account <email|ip|name> <pattern> [limit] | .lookup account all";
    const USAGE_PLAYER: &str = "Usage: .lookup player <account|email|ip> <pattern> [limit]";
    /// upstream: classic/src/game/Accounts/AccountMgr.h `MAX_ACCOUNT_STR` (:34).
    const MAX_ACCOUNT_STR: usize = 16;
    let usage = if sub == "account" {
        USAGE_ACCOUNT
    } else {
        USAGE_PLAYER
    };
    let leaf = extract_word(&mut args).ok_or(ParseError::Usage(usage))?;
    if sub == "account" && leaf == "all" {
        return Ok(GmCommand::LookupAccount {
            by: AccountLookup::All,
            pattern: String::new(),
            limit: 1000,
        });
    }
    let (account, player) = match (sub, leaf) {
        ("account", "email") => (Some(AccountLookup::Email), None),
        ("account", "ip") => (Some(AccountLookup::Ip), None),
        ("account", "name") => (Some(AccountLookup::Name), None),
        ("player", "account") => (None, Some(PlayerLookup::Account)),
        ("player", "email") => (None, Some(PlayerLookup::Email)),
        ("player", "ip") => (None, Some(PlayerLookup::Ip)),
        _ => return Err(ParseError::Usage(usage)),
    };
    // `ExtractQuotedOrLiteralArg`.
    let raw = if args.trim_start().starts_with(['\'', '"', '[']) {
        extract_quoted(&mut args)
    } else {
        extract_word(&mut args)
    }
    .ok_or(ParseError::Usage(usage))?;
    // `ExtractOptUInt32(&args, limit, 100)`.
    let limit = match extract_word(&mut args) {
        None => 100,
        Some(word) => word
            .parse::<u32>()
            .map_err(|_parse| ParseError::Usage(usage))?,
    };
    let by_name = account == Some(AccountLookup::Name) || player == Some(PlayerLookup::Account);
    let pattern = if by_name {
        // `AccountMgr::normalizeString`: too long refuses; `wcharToUpperOnlyLatin` upper-cases.
        if raw.chars().count() > MAX_ACCOUNT_STR {
            return Err(ParseError::Usage(usage));
        }
        raw.to_ascii_uppercase()
    } else {
        raw.to_owned()
    };
    Ok(match (account, player) {
        (Some(by), _) => GmCommand::LookupAccount { by, pattern, limit },
        (_, Some(by)) => GmCommand::LookupPlayer { by, pattern, limit },
        (None, None) => return Err(ParseError::Usage(usage)),
    })
}

/// An optional trailing `u32` argument, as upstream's `ExtractOptUInt32` reads one: absent is
/// `None`, present-but-unparsable is a usage error rather than a silent default.
fn opt_u32(arg: Option<&str>) -> Result<Option<u32>, ParseError> {
    match arg {
        None => Ok(None),
        Some(raw) => raw
            .parse::<u32>()
            .map(Some)
            .map_err(|_parse| ParseError::Usage("Usage: .wp <sub> [dbGuid [pathId [origin]]]")),
    }
}

/// `.wp modify`'s five sub-verbs. `del` and `move` take no argument; the other three take exactly
/// one. upstream: classic/src/game/Chat/Level2.cpp `HandleWpModifyCommand` (:3036)
fn parse_wp_modify(sub: &str, arg: Option<&str>) -> Result<WpModify, ParseError> {
    /// `LANG_WAYPOINT_ARGUMENTREQ` (`mangos_string` 233) is upstream's refusal for a missing
    /// sub-verb argument; the port surfaces it as the leaf's usage line.
    const USAGE: &str =
        "Usage: .wp modify <waittime <ms>|scriptid <id>|orientation <ori>|del|move>";
    let value = || arg.ok_or(ParseError::Usage(USAGE));
    match sub {
        "del" => Ok(WpModify::Del),
        "move" => Ok(WpModify::Move),
        "waittime" => value()?
            .parse::<u32>()
            .map(WpModify::WaitTime)
            .map_err(|_parse| ParseError::Usage(USAGE)),
        "scriptid" => value()?
            .parse::<u32>()
            .map(WpModify::ScriptId)
            .map_err(|_parse| ParseError::Usage(USAGE)),
        "orientation" => value()?
            .parse::<f32>()
            .ok()
            .filter(|ori| ori.is_finite())
            .map(WpModify::Orientation)
            .ok_or(ParseError::Usage(USAGE)),
        _ => Err(ParseError::Usage(USAGE)),
    }
}

/// The command line with its head word removed — what upstream's handlers receive as `args`, and
/// what the quoted-argument families below need because [`parse`]'s whitespace split would tear a
/// quoted phrase apart.
fn raw_tail<'a>(line: &'a str, head: &str) -> &'a str {
    line.trim_start()
        .get(head.len()..)
        .unwrap_or_default()
        .trim_start()
}

/// Takes one quoted argument off the front of `args`, advancing it past the closing guard.
///
/// The guard is whatever opened the argument — `'`, `"`, or `[` (which closes on `]`) — and the
/// character after the closing guard must be whitespace or the end of the line, so `"a"b` is a
/// refusal rather than a silently truncated `a`.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractQuotedArg` (:2435)
fn extract_quoted<'a>(args: &mut &'a str) -> Option<&'a str> {
    let text = args.trim_start();
    let open = text.chars().next()?;
    let guard = match open {
        '\'' => '\'',
        '"' => '"',
        '[' => ']',
        _ => return None,
    };
    let body = text.get(open.len_utf8()..)?;
    let end = body.find(guard)?;
    let after = body.get(end + guard.len_utf8()..)?;
    // `tail[1] && !isWhiteSpace(tail[1])` — a closing guard glued to more text fails the extract.
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    *args = after.trim_start();
    Some(&body[..end])
}

/// Takes one whitespace-delimited word off the front of `args`. upstream: `ChatHandler::ExtractArg`.
fn extract_word<'a>(args: &mut &'a str) -> Option<&'a str> {
    let text = args.trim_start();
    if text.is_empty() {
        return None;
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    *args = text[end..].trim_start();
    Some(&text[..end])
}

/// Takes one argument off the front of `args` **only if more text follows it**, leaving `args`
/// untouched when it is the last one.
///
/// This is how upstream spells an optional leading argument in front of a mandatory trailing one:
/// `.guild invite Bob "My Guild"` binds `Bob`, while `.guild invite "My Guild"` binds nothing and
/// pushes the quoted name back for the caller's own extract. Upstream extracts with `asis = true`
/// so the pushed-back argument keeps its quote wrappers; here the refusal path simply never
/// advances `args`, which has the same effect and cannot lose bytes.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractOptNotLastArg` (:2730)
fn extract_opt_not_last<'a>(args: &mut &'a str) -> Option<&'a str> {
    let mut rest = *args;
    // `ExtractArg` — a quoted/bracketed argument, else a bare word.
    let arg = if rest.trim_start().starts_with(['\'', '"', '[']) {
        extract_quoted(&mut rest)?
    } else {
        extract_word(&mut rest)?
    };
    // upstream: `if (*args && **args) return arg;` — with nothing behind it the argument belongs to
    // whatever the caller extracts next, so it is not the optional one.
    if rest.trim().is_empty() {
        return None;
    }
    *args = rest;
    Some(arg)
}

/// The usage line every `.guild` leaf falls back to; upstream answers a malformed `.guild` with the
/// sub-table listing, which is this same set of forms.
const GUILD_USAGE: &str = "Usage: .guild <create [$player] \"guildname\"|invite [$player] \
                           \"guildname\"|uninvite [$player]|rank [$player] <rank>|delete \
                           \"guildname\">";

/// Parses the `.guild` sub-table off the raw (unsplit) tail, because three of its five leaves end
/// in a quoted guild name that a whitespace split would tear apart.
///
/// upstream: classic/src/game/Chat/Level3.cpp the `guildCommandTable` handlers (:2945-3088)
fn parse_guild(tail: &str) -> Result<GmCommand, ParseError> {
    let mut args = tail;
    let leaf = extract_word(&mut args).ok_or(ParseError::Usage(GUILD_USAGE))?;
    // The optional `[$player]` sits in front of a mandatory trailing argument, and the quoted guild
    // name behind it. upstream: `ExtractOptNotLastArg` then `ExtractQuotedArg`.
    let action = match leaf.to_ascii_lowercase().as_str() {
        "create" => {
            let player = extract_opt_not_last(&mut args).map(str::to_owned);
            let guild = extract_quoted(&mut args).ok_or(ParseError::Usage(GUILD_USAGE))?;
            GuildGmAction::Create {
                player,
                guild: guild.to_owned(),
            }
        }
        "invite" => {
            let player = extract_opt_not_last(&mut args).map(str::to_owned);
            let guild = extract_quoted(&mut args).ok_or(ParseError::Usage(GUILD_USAGE))?;
            GuildGmAction::Invite {
                player,
                guild: guild.to_owned(),
            }
        }
        // upstream: `ExtractPlayerTarget(&args, ...)` on the whole tail — no optional/last split,
        // because nothing follows the name.
        "uninvite" => GuildGmAction::Uninvite {
            player: extract_word(&mut args).map(str::to_owned),
        },
        "rank" => {
            let player = extract_opt_not_last(&mut args).map(str::to_owned);
            // upstream: `ExtractUInt32(&args, newrank)`.
            let rank = extract_word(&mut args)
                .and_then(|word| word.parse().ok())
                .ok_or(ParseError::Usage(GUILD_USAGE))?;
            GuildGmAction::Rank { player, rank }
        }
        "delete" => GuildGmAction::Delete {
            guild: extract_quoted(&mut args)
                .ok_or(ParseError::Usage(GUILD_USAGE))?
                .to_owned(),
        },
        _ => return Err(ParseError::Usage(GUILD_USAGE)),
    };
    Ok(GmCommand::Guild(action))
}

/// The usage line every `.send` leaf falls back to; upstream answers a malformed `.send` with the
/// sub-table listing, which is this same set of forms.
const SEND_USAGE: &str = "Usage: .send <mail <player> \"subject\" \"body\"|money <player> \
                          \"subject\" \"body\" <copper>|items <player> \"subject\" \"body\" \
                          <item>[:<count>]|message <player> <text>|mass <mail|money|items> \
                          <racemask> …>";

/// The usage line the three `.send mass` leaves fall back to. upstream answers a malformed
/// `.send mass` with the `sendMassCommandTable` listing, which is this same set of forms.
const SEND_MASS_USAGE: &str = "Usage: .send mass <mail <racemask> \"subject\" \"body\"|money \
                               <racemask> \"subject\" \"body\" <copper>|items <racemask> \
                               \"subject\" \"body\" <item>[:<count>]>";

/// The named race masks `.send mass` accepts, in upstream's table order. The eight race literals
/// come first so a prefix like `troll` cannot be swallowed by a mask name.
///
/// upstream: classic/src/game/Chat/Chat.cpp `raceMaskNames` (:3381)
const RACE_MASK_NAMES: [(&str, u32); 11] = [
    ("human", 1 << 0),
    ("orc", 1 << 1),
    ("dwarf", 1 << 2),
    ("nightelf", 1 << 3),
    ("undead", 1 << 4),
    ("tauren", 1 << 5),
    ("gnome", 1 << 6),
    ("troll", 1 << 7),
    ("alliance", crate::mass_mail::RACEMASK_ALLIANCE),
    ("horde", crate::mass_mail::RACEMASK_HORDE),
    ("all", crate::mass_mail::RACEMASK_ALL_PLAYABLE),
];

/// Reads the leading race mask of a `.send mass` line: a raw number first, then one of the named
/// masks. Returns the mask and the literal it was typed as, which the confirmation echoes.
///
/// A raw `0` is accepted by upstream's numeric branch (`ExtractUInt32` succeeded, so the
/// `if (!raceMask) return false` guard below it is never reached) and yields a mailing to nobody;
/// a *name* that is not in the table leaves the mask at 0 and fails the command. Both are
/// reproduced.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractRaceMask` (:3402)
fn extract_race_mask(args: &mut &str) -> Option<(u32, String)> {
    let word = extract_word(args)?;
    if let Ok(mask) = word.parse::<u32>() {
        // upstream: `*maskName = "custom mask";`
        return Some((mask, "custom mask".to_owned()));
    }
    RACE_MASK_NAMES
        .iter()
        .find(|(literal, _)| *literal == word)
        .map(|&(literal, mask)| (mask, literal.to_owned()))
}

/// `<racemask>` then the two quoted `"subject" "body"` arguments every `.send mass` leaf opens
/// with. upstream: `ExtractRaceMask` followed by the two `ExtractQuotedArg` calls of
/// `HandleSendMailHelper` / `HandleSendMoneyHelper` / `HandleSendItemsHelper`.
fn send_mass_head(args: &mut &str) -> Result<(u32, String, String, String), ParseError> {
    let (race_mask, mask_name) =
        extract_race_mask(args).ok_or(ParseError::Usage(SEND_MASS_USAGE))?;
    let subject = extract_quoted(args).ok_or(ParseError::Usage(SEND_MASS_USAGE))?;
    let body = extract_quoted(args).ok_or(ParseError::Usage(SEND_MASS_USAGE))?;
    Ok((race_mask, mask_name, subject.to_owned(), body.to_owned()))
}

/// `.send mass`'s three leaves. upstream: classic/src/game/Chat/Chat.cpp `sendMassCommandTable`
/// (:713)
fn parse_send_mass(args: &mut &str) -> Result<GmCommand, ParseError> {
    let leaf = extract_word(args).ok_or(ParseError::Usage(SEND_MASS_USAGE))?;
    match leaf {
        "mail" => {
            let (race_mask, mask_name, subject, body) = send_mass_head(args)?;
            Ok(GmCommand::Send(SendCommand::MassMail {
                race_mask,
                mask_name,
                subject,
                body,
            }))
        }
        "money" => {
            let (race_mask, mask_name, subject, body) = send_mass_head(args)?;
            let money: u32 = extract_word(args)
                .and_then(|word| word.parse().ok())
                // upstream: `if (money <= 0) return false;`.
                .filter(|&money| money > 0)
                .ok_or(ParseError::Usage(SEND_MASS_USAGE))?;
            Ok(GmCommand::Send(SendCommand::MassMoney {
                race_mask,
                mask_name,
                subject,
                body,
                money,
            }))
        }
        "items" => {
            let (race_mask, mask_name, subject, body) = send_mass_head(args)?;
            let (entry, count) = parse_mail_item_spec(args, SEND_MASS_USAGE)?;
            Ok(GmCommand::Send(SendCommand::MassItems {
                race_mask,
                mask_name,
                subject,
                body,
                entry,
                count,
            }))
        }
        _ => Err(ParseError::Usage(SEND_MASS_USAGE)),
    }
}

/// The trailing `<item>[:<count>]` both `.send items` and `.send mass items` end with.
///
/// `sscanf(itemStr, "%u:%u")` then `sscanf(itemStr, "%u")` — `entry:count`, or a bare entry meaning
/// one. Classic's `MAX_MAIL_ITEMS` is 1, so a second attachment could never fit and a trailing
/// argument is a usage error rather than a second item.
///
/// upstream: the item loop of classic/src/game/Chat/Level3.cpp `HandleSendItemsHelper` (:6337)
fn parse_mail_item_spec(args: &mut &str, usage: &'static str) -> Result<(u32, u32), ParseError> {
    let spec = extract_word(args).ok_or(ParseError::Usage(usage))?;
    let (entry, count) = match spec.split_once(':') {
        Some((entry, count)) => (entry, count.parse().ok()),
        None => (spec, Some(1)),
    };
    let entry: u32 = entry.parse().map_err(|_bad| ParseError::Usage(usage))?;
    let count = count.filter(|&count| count >= 1);
    if entry == 0 || count.is_none() || !args.trim().is_empty() {
        return Err(ParseError::Usage(usage));
    }
    Ok((entry, count.unwrap_or(1)))
}

/// `<player>` then the two quoted `"subject" "body"` arguments every mailing `.send` leaf opens
/// with. upstream: `ExtractPlayerTarget` followed by the two `ExtractQuotedArg` calls of
/// `HandleSendMailHelper` / `HandleSendMoneyHelper` / `HandleSendItemsHelper`.
fn send_mail_head(args: &mut &str) -> Result<(String, String, String), ParseError> {
    let player = extract_word(args).ok_or(ParseError::Usage(SEND_USAGE))?;
    let subject = extract_quoted(args).ok_or(ParseError::Usage(SEND_USAGE))?;
    let body = extract_quoted(args).ok_or(ParseError::Usage(SEND_USAGE))?;
    Ok((player.to_owned(), subject.to_owned(), body.to_owned()))
}

/// `.send`'s four leaves plus the `mass` sub-table. Takes the raw tail rather than the word split
/// because most of them carry quoted arguments. upstream: classic/src/game/Chat/Chat.cpp
/// `sendCommandTable` (:721)
fn parse_send(tail: &str) -> Result<GmCommand, ParseError> {
    let mut args = tail;
    let leaf = extract_word(&mut args).ok_or(ParseError::Usage(SEND_USAGE))?;
    match leaf {
        "mass" => parse_send_mass(&mut args),
        "mail" => {
            let (player, subject, body) = send_mail_head(&mut args)?;
            Ok(GmCommand::Send(SendCommand::Mail {
                player,
                subject,
                body,
            }))
        }
        "money" => {
            let (player, subject, body) = send_mail_head(&mut args)?;
            let money: u32 = extract_word(&mut args)
                .and_then(|word| word.parse().ok())
                // upstream: `if (money <= 0) return false;` — a zero-copper mail is refused.
                .filter(|&money| money > 0)
                .ok_or(ParseError::Usage(SEND_USAGE))?;
            Ok(GmCommand::Send(SendCommand::Money {
                player,
                subject,
                body,
                money,
            }))
        }
        "items" => {
            let (player, subject, body) = send_mail_head(&mut args)?;
            let (entry, count) = parse_mail_item_spec(&mut args, SEND_USAGE)?;
            Ok(GmCommand::Send(SendCommand::Items {
                player,
                subject,
                body,
                entry,
                count,
            }))
        }
        "message" => {
            let player = extract_word(&mut args)
                .ok_or(ParseError::Usage(SEND_USAGE))?
                .to_owned();
            // upstream: `if (!*args) return false;` — the whole remaining tail is the message.
            let text = args.trim().to_owned();
            if text.is_empty() {
                return Err(ParseError::Usage(SEND_USAGE));
            }
            Ok(GmCommand::Send(SendCommand::Message { player, text }))
        }
        _ => Err(ParseError::Usage(SEND_USAGE)),
    }
}

/// The `.loot stats` usage line. Upstream prints a five-line block; this is the same contract on
/// one line.
const LOOT_STATS_USAGE: &str = "Usage: .loot stats [<creature|gameobject|fishing|item|pickpocketing|skinning|disenchanting|\
     reference> <id>] [rolls]";

/// `.loot stats [store id] [rolls]`. With a creature selected both the store and the id may be
/// omitted (they come from the creature); otherwise upstream requires the pair.
/// upstream: classic/src/game/Chat/Chat.cpp `lootCommandTable` (:439) → `LootStatsHelper`
fn parse_loot_stats(rest: &[&str]) -> Result<GmCommand, ParseError> {
    /// `uint32 amountOfCheck = 100000;` — the default roll count.
    const DEFAULT_ROLLS: u32 = 100_000;
    // The bare form defers both the store and the id to the selected creature.
    let Some(&token) = rest.first() else {
        return Ok(GmCommand::LootStats {
            store: None,
            id: None,
            rolls: DEFAULT_ROLLS,
        });
    };
    // `.loot stats <rolls>` — with a creature selected the only argument is the roll count.
    if let Ok(rolls) = token.parse::<u32>() {
        return Ok(GmCommand::LootStats {
            store: None,
            id: None,
            // `if (amountOfCheck < 1) amountOfCheck = 1;`
            rolls: rolls.max(1),
        });
    }
    let store = LootStoreKind::from_token(token).ok_or(ParseError::Usage(LOOT_STATS_USAGE))?;
    let id: u32 = arg(rest, 1, LOOT_STATS_USAGE)?;
    let rolls = match rest.get(2) {
        Some(word) => word
            .parse::<u32>()
            .map_err(|_bad| ParseError::Usage(LOOT_STATS_USAGE))?
            .max(1),
        None => DEFAULT_ROLLS,
    };
    Ok(GmCommand::LootStats {
        store: Some(store),
        id: Some(id),
        rolls,
    })
}

/// Usage for the ported half of `debugCommandTable`.
const DEBUG_USAGE: &str = "Usage: .debug bg | .debug play petdismiss <soundid>";

/// Usage for the `.character` sub-table.
const CHARACTER_USAGE: &str =
    "Usage: .character <deleted <list|restore|delete|old>|rename|reputation>";
/// Usage for the `.character deleted` sub-table.
const CHARACTER_DELETED_USAGE: &str = "Usage: .character deleted <list [$search]|restore <$search> \
     [$newname [$newaccount]]|delete <$search>|old [$days]>";

/// `.character deleted <list|restore|delete|old>`.
///
/// `list` and `old` take an optional argument; `restore` and `delete` require the search string —
/// upstream opens both with `if (!*args) return false;` precisely so a bare `.character deleted
/// delete` cannot wipe every soft-deleted character at once.
///
/// upstream: classic/src/game/Chat/Chat.cpp `characterDeletedCommandTable` (:149-156) →
/// `HandleCharacterDeleted{List,Restore,Delete,Old}Command` (:3858-3999)
fn parse_character_deleted(rest: &[&str]) -> Result<GmCommand, ParseError> {
    match rest.first().copied() {
        Some("list") => Ok(GmCommand::CharacterDeletedList {
            search: rest.get(1).map(|term| (*term).to_owned()),
        }),
        Some("restore") => {
            // upstream: `params >> searchString >> newCharName >> newAccount;` — a missing trailing
            // token leaves its variable untouched (empty / 0), and a non-numeric account reads as 0,
            // which the helper then treats as "keep the original account".
            let search = rest
                .get(1)
                .map(|term| (*term).to_owned())
                .ok_or(ParseError::Usage(CHARACTER_DELETED_USAGE))?;
            Ok(GmCommand::CharacterDeletedRestore {
                search,
                new_name: rest.get(2).map(|name| (*name).to_owned()),
                new_account: rest.get(3).and_then(|word| word.parse().ok()),
            })
        }
        Some("delete") => Ok(GmCommand::CharacterDeletedDelete {
            search: rest
                .get(1)
                .map(|term| (*term).to_owned())
                .ok_or(ParseError::Usage(CHARACTER_DELETED_USAGE))?,
        }),
        Some("old") => match rest.get(1) {
            // upstream: `ExtractOptInt32(&args, keepDays, <config>)` then `if (keepDays < 0) return
            // false;` — a negative or unparsable day count is a usage error, not a zero.
            Some(word) => Ok(GmCommand::CharacterDeletedOld {
                days: Some(
                    word.parse::<u32>()
                        .map_err(|_bad| ParseError::Usage(CHARACTER_DELETED_USAGE))?,
                ),
            }),
            None => Ok(GmCommand::CharacterDeletedOld { days: None }),
        },
        _ => Err(ParseError::Usage(CHARACTER_DELETED_USAGE)),
    }
}

/// Parses a command line (the text after the leading `.`).
///
/// # Errors
/// [`ParseError::Unknown`] for unrecognized commands, [`ParseError::Usage`] with the usage
/// string when arguments are missing or malformed.
// One arm per command; the length is the command surface, not complexity.
#[expect(clippy::too_many_lines)]
pub fn parse(line: &str) -> Result<GmCommand, ParseError> {
    let mut words = line.split_whitespace();
    let head = words.next().ok_or(ParseError::Unknown)?;
    // A head with no first-level row is not a command, exactly as `FindCommand` reports when it
    // walks `commandTable` off the end. Gating here also keeps [`COMMAND_TABLE`] load-bearing: a
    // name added to the match below but not to the table simply does not parse, so `.commands`
    // and `.help` cannot drift out of step with what the parser accepts.
    // upstream: `ChatHandler::FindCommand`'s `CHAT_COMMAND_UNKNOWN` tail.
    if command_row(head).is_none() {
        return Err(ParseError::Unknown);
    }
    let rest: Vec<&str> = words.collect();
    match head {
        // upstream: `HandleCommandsCommand`.
        "commands" => Ok(GmCommand::Commands),
        // upstream: `HandleHelpCommand` — the bare form takes no topic.
        "help" => Ok(GmCommand::Help {
            topic: rest.first().map(|word| (*word).to_owned()),
        }),
        "additem" => {
            const USAGE: &str = "Usage: .additem <entry or [item link]> [count]";
            let entry = rest
                .first()
                .and_then(|word| parse_item_ref(word))
                .ok_or(ParseError::Usage(USAGE))?;
            // Item links contain spaces ("[Linen Cloth]"), so the count is the trailing word
            // when it is a number — like the reference's lenient ExtractUInt32 tail.
            let count = match rest.last() {
                Some(word) if rest.len() > 1 => word.parse().unwrap_or(1),
                _ => 1,
            };
            Ok(GmCommand::AddItem { entry, count })
        }
        "modify" | "mod" => {
            let sub = rest.first().ok_or(ParseError::Usage(
                "Usage: .modify <money|hp|mana|speed|scale> <value>",
            ))?;
            match *sub {
                "money" => Ok(GmCommand::Modify(Modify::Money {
                    delta: arg(&rest, 1, "Usage: .modify money <copper>")?,
                })),
                "hp" => Ok(GmCommand::Modify(Modify::Hp {
                    value: arg(&rest, 1, "Usage: .modify hp <value>")?,
                })),
                "mana" => Ok(GmCommand::Modify(Modify::Mana {
                    value: arg(&rest, 1, "Usage: .modify mana <value>")?,
                })),
                "speed" => {
                    let rate: f32 = arg(&rest, 1, "Usage: .modify speed <0.1-10>")?;
                    if !(0.1..=10.0).contains(&rate) {
                        return Err(ParseError::Usage("Usage: .modify speed <0.1-10>"));
                    }
                    Ok(GmCommand::Modify(Modify::Speed { rate }))
                }
                "scale" => Ok(GmCommand::Modify(Modify::Scale {
                    scale: speed_rate(&rest, "scale")?,
                })),
                "rage" => Ok(GmCommand::Modify(Modify::Rage {
                    value: arg(&rest, 1, "Usage: .modify rage <value>")?,
                })),
                "energy" => Ok(GmCommand::Modify(Modify::Energy {
                    value: arg(&rest, 1, "Usage: .modify energy <value>")?,
                })),
                "swim" => Ok(GmCommand::Modify(Modify::Swim {
                    rate: speed_rate(&rest, "swim")?,
                })),
                "bwalk" => Ok(GmCommand::Modify(Modify::Bwalk {
                    rate: speed_rate(&rest, "bwalk")?,
                })),
                "aspeed" => Ok(GmCommand::Modify(Modify::Aspeed {
                    rate: speed_rate(&rest, "aspeed")?,
                })),
                "faction" => Ok(GmCommand::Modify(Modify::Faction {
                    template: arg(&rest, 1, "Usage: .modify faction <template>")?,
                })),
                "drunk" => {
                    let value: u32 = arg(&rest, 1, "Usage: .modify drunk <0-100>")?;
                    Ok(GmCommand::Modify(Modify::Drunk {
                        value: value.min(100) as u8,
                    }))
                }
                "standstate" => Ok(GmCommand::Modify(Modify::StandState {
                    state: arg(&rest, 1, "Usage: .modify standstate <id>")?,
                })),
                "mount" => Ok(GmCommand::Modify(Modify::Mount {
                    speed: MountSpeed::from_word(rest.get(1).copied()),
                })),
                "honor" => Ok(GmCommand::Modify(Modify::Honor {
                    amount: arg(&rest, 1, "Usage: .modify honor <amount>")?,
                })),
                "rep" => {
                    const USAGE: &str = "Usage: .modify rep <faction> <standing>";
                    Ok(GmCommand::Modify(Modify::Rep {
                        faction: arg(&rest, 1, USAGE)?,
                        standing: arg(&rest, 2, USAGE)?,
                    }))
                }
                "tp" => Ok(GmCommand::Modify(Modify::TalentPoints {
                    points: arg(&rest, 1, "Usage: .modify tp <points>")?,
                })),
                "morph" => Ok(GmCommand::Modify(Modify::Morph {
                    display: arg(&rest, 1, "Usage: .modify morph <display id>")?,
                })),
                "gender" => {
                    let female = match rest.get(1).copied() {
                        Some("female" | "f") => true,
                        Some("male" | "m") => false,
                        _ => return Err(ParseError::Usage("Usage: .modify gender <male|female>")),
                    };
                    Ok(GmCommand::Modify(Modify::Gender { female }))
                }
                // The whole stat / resistance / combat-rating family in one arm — the reference
                // routes all 23 rows through `ModifyStatCommandHelper`, differing only in the
                // `ModSpells` id and the reported name. upstream: `ModifyStatCommandHelper`.
                _ => match ModStat::from_name(sub) {
                    Some(stat) => Ok(GmCommand::Modify(Modify::Stat {
                        stat,
                        amount: arg(&rest, 1, "Usage: .modify <stat> <amount>")?,
                    })),
                    None => Err(ParseError::Unknown),
                },
            }
        }
        "levelup" => {
            let levels = match rest.first() {
                Some(word) => word
                    .parse()
                    .map_err(|_bad| ParseError::Usage("Usage: .levelup [levels]"))?,
                None => 1,
            };
            Ok(GmCommand::LevelUp { levels })
        }
        "learn" => match rest.first().copied() {
            Some("all") => Ok(GmCommand::LearnAll(LearnAll::All)),
            Some("all_gm") => Ok(GmCommand::LearnAll(LearnAll::Gm)),
            Some("all_lang") => Ok(GmCommand::LearnAll(LearnAll::Languages)),
            Some("all_mytalents") => Ok(GmCommand::LearnAll(LearnAll::MyTalents)),
            Some("all_myspells") => Ok(GmCommand::LearnAll(LearnAll::MySpells)),
            Some("all_myclass") => Ok(GmCommand::LearnAll(LearnAll::MyClass)),
            Some("all_default") => Ok(GmCommand::LearnAll(LearnAll::Default)),
            Some("all_crafts") => Ok(GmCommand::LearnAll(LearnAll::Crafts)),
            Some("all_recipes") => {
                let skill = rest
                    .get(1..)
                    .map(|words| words.join(" "))
                    .unwrap_or_default();
                if skill.is_empty() {
                    return Err(ParseError::Usage("Usage: .learn all_recipes <profession>"));
                }
                Ok(GmCommand::LearnAll(LearnAll::Recipes { skill }))
            }
            _ => Ok(GmCommand::Learn {
                spell: arg(
                    &rest,
                    0,
                    "Usage: .learn <spell id> | .learn all_gm|all_lang|all_mytalents|\
                     all_myspells|all_myclass|all_default|all_crafts|all|all_recipes <profession>",
                )?,
            }),
        },
        "unlearn" => Ok(GmCommand::Unlearn {
            spell: arg(&rest, 0, "Usage: .unlearn <spell id>")?,
        }),
        "setskill" => {
            const USAGE: &str = "Usage: .setskill <skill id> <value> [max]";
            Ok(GmCommand::SetSkill {
                skill: arg(&rest, 0, USAGE)?,
                value: arg(&rest, 1, USAGE)?,
                max: match rest.get(2) {
                    Some(word) => Some(word.parse().map_err(|_bad| ParseError::Usage(USAGE))?),
                    None => None,
                },
            })
        }
        "gm" => match rest.first() {
            None => Ok(GmCommand::GmMode { on: None }),
            Some(&"on") => Ok(GmCommand::GmMode { on: Some(true) }),
            Some(&"off") => Ok(GmCommand::GmMode { on: Some(false) }),
            Some(&"chat") => match rest.get(1) {
                None => Ok(GmCommand::GmChat { on: None }),
                Some(&"on") => Ok(GmCommand::GmChat { on: Some(true) }),
                Some(&"off") => Ok(GmCommand::GmChat { on: Some(false) }),
                Some(_) => Err(ParseError::Usage("Usage: .gm chat [on|off]")),
            },
            Some(&"unkillable") => match rest.get(1) {
                None => Ok(GmCommand::GmUnkillable { on: None }),
                Some(&"on") => Ok(GmCommand::GmUnkillable { on: Some(true) }),
                Some(&"off") => Ok(GmCommand::GmUnkillable { on: Some(false) }),
                Some(_) => Err(ParseError::Usage("Usage: .gm unkillable [on|off]")),
            },
            Some(&"fly") => match rest.get(1) {
                None => Ok(GmCommand::GmFly { on: None }),
                Some(&"on") => Ok(GmCommand::GmFly { on: Some(true) }),
                Some(&"off") => Ok(GmCommand::GmFly { on: Some(false) }),
                Some(_) => Err(ParseError::Usage("Usage: .gm fly [on|off]")),
            },
            // `target` first, then a display id; any other word (or none) is the random mount,
            // which reads `fast` / `slow` off it. upstream: `HandleGMMountUpCommand`.
            Some(&"mountup") => {
                let word = rest.get(1).copied();
                let source = match word {
                    Some(target) if is_literal_arg(target, "target") => GmMountSource::Target,
                    Some(token) => token.parse::<u32>().map_or_else(
                        |_| GmMountSource::Random(MountSpeed::from_word(word)),
                        GmMountSource::Display,
                    ),
                    None => GmMountSource::Random(MountSpeed::ByLevel),
                };
                Ok(GmCommand::GmMountUp { source })
            }
            Some(&"setview") => Ok(GmCommand::GmSetView),
            Some(&"ingame") => Ok(GmCommand::GmIngame),
            Some(&"list") => Ok(GmCommand::GmList),
            Some(&"visible") => match rest.get(1) {
                None => Ok(GmCommand::GmVisible { on: None }),
                Some(&"on") => Ok(GmCommand::GmVisible { on: Some(true) }),
                Some(&"off") => Ok(GmCommand::GmVisible { on: Some(false) }),
                Some(_) => Err(ParseError::Usage("Usage: .gm visible [on|off]")),
            },
            Some(_) => Err(ParseError::Usage(
                "Usage: .gm [on|off] | .gm chat|unkillable|fly|visible [on|off] | .gm mountup [<displayid>|target|fast|slow] | .gm setview",
            )),
        },
        "itemmove" => {
            const USAGE: &str = "Usage: .itemmove <src slot> <dst slot>";
            Ok(GmCommand::ItemMove {
                src: arg(&rest, 0, USAGE)?,
                dst: arg(&rest, 1, USAGE)?,
            })
        }
        "notify" => {
            let text = rest.join(" ");
            if text.is_empty() {
                return Err(ParseError::Usage("Usage: .notify <text>"));
            }
            Ok(GmCommand::Notify { text })
        }
        "kick" => Ok(GmCommand::Kick {
            name: arg::<String>(&rest, 0, "Usage: .kick <player>")?,
        }),
        "mute" => {
            const USAGE: &str = "Usage: .mute <player> <minutes>";
            Ok(GmCommand::Mute {
                name: arg::<String>(&rest, 0, USAGE)?,
                minutes: arg(&rest, 1, USAGE)?,
            })
        }
        "unmute" => Ok(GmCommand::Unmute {
            name: arg::<String>(&rest, 0, "Usage: .unmute <player>")?,
        }),
        "whispers" => match rest.first().copied() {
            Some("on") => Ok(GmCommand::Whispers { on: true }),
            Some("off") => Ok(GmCommand::Whispers { on: false }),
            _ => Err(ParseError::Usage("Usage: .whispers <on|off>")),
        },
        "wr" => match rest.first().copied() {
            Some("on") => Ok(GmCommand::WhisperRestriction { on: true }),
            Some("off") => Ok(GmCommand::WhisperRestriction { on: false }),
            _ => Err(ParseError::Usage("Usage: .wr <on|off>")),
        },
        // upstream: testingCommandTable — its one row is `bags`.
        "testing" => match rest.first().copied() {
            Some("bags") => Ok(GmCommand::Bags),
            _ => Err(ParseError::Usage("Usage: .testing bags")),
        },
        "additemset" => Ok(GmCommand::AddItemSet {
            set_id: arg(&rest, 0, "Usage: .additemset <id>")?,
        }),
        "bank" => Ok(GmCommand::Bank),
        "waterwalk" => match rest.first().copied() {
            Some("on") => Ok(GmCommand::WaterWalk { on: true }),
            Some("off") => Ok(GmCommand::WaterWalk { on: false }),
            _ => Err(ParseError::Usage("Usage: .waterwalk <on|off>")),
        },
        // The count is optional in upstream's parser (`ExtractOptUInt32(…, 1)`) but the handler
        // opens with `if (!*args) return false;`, so a bare `.pet levelloyalty` prints the help
        // rather than granting a rank — the default only ever applies to trailing whitespace.
        // upstream: classic/src/game/Chat/PetCommands.cpp `HandlePetLevelLoyaltyCommand`
        "pet" => match rest.first().copied() {
            Some("levelloyalty") => Ok(GmCommand::PetLevelLoyalty {
                count: arg(&rest, 1, "Usage: .pet levelloyalty <count>")?,
            }),
            _ => Err(ParseError::Usage("Usage: .pet levelloyalty <count>")),
        },
        "stable" => Ok(GmCommand::Stable),
        "server" => match rest.first().copied() {
            Some("info") => Ok(GmCommand::Server(ServerCommand::Info)),
            Some("motd") => Ok(GmCommand::Server(ServerCommand::Motd)),
            Some("corpses") => Ok(GmCommand::Server(ServerCommand::Corpses)),
            // The administration leaves are deliberately absent, so an unknown sub-command
            // answers with the three that exist rather than pretending the family is empty.
            _ => Err(ParseError::Usage("Usage: .server <info|motd|corpses>")),
        },
        "honor" => match rest.first().copied() {
            Some("show") => Ok(GmCommand::Honor(HonorCommand::Show)),
            Some("addkill") => Ok(GmCommand::Honor(HonorCommand::AddKill)),
            Some("update") => Ok(GmCommand::Honor(HonorCommand::Update)),
            Some("add") => Ok(GmCommand::Honor(HonorCommand::Add {
                amount: arg(&rest, 1, "Usage: .honor add <amount>")?,
            })),
            _ => Err(ParseError::Usage("Usage: .honor <add|addkill|show|update>")),
        },
        "linkgrave" => {
            const USAGE: &str = "Usage: .linkgrave <id> [alliance|horde]";
            let faction = match rest.get(1).copied() {
                None => 0,
                Some("alliance") => 469,
                Some("horde") => 67,
                Some(_) => return Err(ParseError::Usage(USAGE)),
            };
            Ok(GmCommand::LinkGrave {
                loc_id: arg(&rest, 0, USAGE)?,
                faction,
            })
        }
        "neargrave" => Ok(GmCommand::NearGrave),
        "showarea" => Ok(GmCommand::ShowArea {
            area: arg(&rest, 0, "Usage: .showarea <area id>")?,
        }),
        "hidearea" => Ok(GmCommand::HideArea {
            area: arg(&rest, 0, "Usage: .hidearea <area id>")?,
        }),
        // The six single-character rows take the optional `[player name]` their shared
        // `ExtractPlayerTarget` prologue reads; `mods` takes none (it acts on the selected unit),
        // and `all` takes its case word unvalidated — `HandleResetAllCommand` reads the whole tail
        // as one `std::string casename` and owns `LANG_RESETALL_UNKNOWN_CASE`, which names what was
        // typed.
        // upstream: classic/src/game/Chat/Chat.cpp `resetCommandTable` (Chat.cpp:702-712)
        "reset" => {
            let name = rest.get(1).map(|name| (*name).to_owned());
            match rest.first() {
                Some(&"talents") => Ok(GmCommand::Reset(ResetCommand::Talents { name })),
                Some(&"stats") => Ok(GmCommand::Reset(ResetCommand::Stats { name })),
                Some(&"level") => Ok(GmCommand::Reset(ResetCommand::Level { name })),
                Some(&"honor") => Ok(GmCommand::Reset(ResetCommand::Honor { name })),
                Some(&"spells") => Ok(GmCommand::Reset(ResetCommand::Spells { name })),
                Some(&"taxinodes") => Ok(GmCommand::Reset(ResetCommand::TaxiNodes { name })),
                Some(&"mods") => Ok(GmCommand::Reset(ResetCommand::Mods)),
                // upstream opens with `if (!*args) return false;`, so a bare `.reset all` is a
                // usage error rather than an unknown case.
                Some(&"all") => match rest.get(1..).unwrap_or_default() {
                    [] => Err(ParseError::Usage("Usage: .reset all <spells|talents>")),
                    case => Ok(GmCommand::Reset(ResetCommand::All {
                        case: case.join(" "),
                    })),
                },
                _ => Err(ParseError::Usage(
                    "Usage: .reset <talents|stats|level|honor|spells|taxinodes|mods> \
                     [player name], or .reset all <spells|talents>",
                )),
            }
        }
        "scourge" => match rest.first() {
            Some(&"on") => Ok(GmCommand::Scourge { on: true }),
            Some(&"off") => Ok(GmCommand::Scourge { on: false }),
            _ => Err(ParseError::Usage("Usage: .scourge <on|off>")),
        },
        "die" => Ok(GmCommand::Die),
        "wchange" => {
            const USAGE: &str = "Usage: .wchange <type 0-3> <grade 0-1>";
            Ok(GmCommand::Weather {
                weather_type: arg(&rest, 0, USAGE)?,
                grade: arg(&rest, 1, USAGE)?,
            })
        }
        // upstream: castCommandTable — `back`/`dist`/`self`/`target` plus the bare `""` row, which
        // is what a leading spell id (rather than a sub-command name) selects.
        "cast" => {
            const USAGE: &str = "Usage: .cast <spell id> [triggered] | \
                                 .cast back <spell id> [triggered] | \
                                 .cast dist <spell id> <distance> [triggered] | \
                                 .cast self <spell id> [triggered] | \
                                 .cast target <spell id> [triggered]";
            match rest.first().copied() {
                Some("back") => Ok(GmCommand::CastBack {
                    spell: arg(&rest, 1, USAGE)?,
                    triggered: triggered_suffix(&rest, 2, USAGE)?,
                }),
                Some("dist") => Ok(GmCommand::CastDist {
                    spell: arg(&rest, 1, USAGE)?,
                    distance: arg(&rest, 2, USAGE)?,
                    triggered: triggered_suffix(&rest, 3, USAGE)?,
                }),
                Some("self") => Ok(GmCommand::CastSelf {
                    spell: arg(&rest, 1, USAGE)?,
                    triggered: triggered_suffix(&rest, 2, USAGE)?,
                }),
                Some("target") => Ok(GmCommand::CastTarget {
                    spell: arg(&rest, 1, USAGE)?,
                    triggered: triggered_suffix(&rest, 2, USAGE)?,
                }),
                _ => Ok(GmCommand::Cast {
                    spell: rest
                        .first()
                        .and_then(|word| word.parse().ok())
                        .ok_or(ParseError::Usage(USAGE))?,
                    triggered: triggered_suffix(&rest, 1, USAGE)?,
                }),
            }
        }
        "revive" => Ok(GmCommand::Revive),
        // upstream: cooldownCommandTable — `list`, `clear` and `clearclientside`. There is no bare
        // `""` row, so `.cooldown <spell>` is not an upstream invocation.
        "cooldown" => {
            const USAGE: &str =
                "Usage: .cooldown list | .cooldown clear [spell id] | .cooldown clearclientside";
            match rest.first().copied() {
                Some("list") => Ok(GmCommand::CooldownList),
                Some("clearclientside") => Ok(GmCommand::CooldownClearClientSide),
                Some("clear") => Ok(GmCommand::ClearCooldowns {
                    spell: match rest.get(1) {
                        Some(word) => Some(word.parse().map_err(|_bad| ParseError::Usage(USAGE))?),
                        None => None,
                    },
                }),
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        "repairitems" => Ok(GmCommand::RepairItems),
        "gps" => Ok(GmCommand::Gps),
        "go" => {
            const USAGE: &str = "Usage: .go <x> <y> <z> [mapid] | .go xyz <x> <y> <z> [mapid] | \
                                 .go xy <x> <y> [mapid] | .go zonexy <x> <y> [areaid] | \
                                 .go creature <guid> | .go object <guid> | .go graveyard <id>";
            match rest.first().copied() {
                Some("creature") => Ok(GmCommand::GoSpawn {
                    object: false,
                    guid: arg(&rest, 1, "Usage: .go creature <guid>")?,
                }),
                Some("object") => Ok(GmCommand::GoSpawn {
                    object: true,
                    guid: arg(&rest, 1, "Usage: .go object <guid>")?,
                }),
                Some("graveyard") => Ok(GmCommand::GoGraveyard {
                    id: arg(&rest, 1, "Usage: .go graveyard <id>")?,
                }),
                // `.go xyz` REQUIRES z; the fourth word is an optional MAP id (a battleground map
                // is refused by the handler), not a z. upstream: `HandleGoXYZCommand`.
                Some("xyz") => {
                    const XYZ: &str = "Usage: .go xyz <x> <y> <z> [mapid]";
                    Ok(GmCommand::GoXyz {
                        x: arg(&rest, 1, XYZ)?,
                        y: arg(&rest, 2, XYZ)?,
                        z: arg(&rest, 3, XYZ)?,
                        map: opt_map(&rest, 4, XYZ)?,
                    })
                }
                // `.go xy` takes no z at all — the handler grounds it. upstream: `HandleGoXYCommand`.
                Some("xy") => {
                    const XY: &str = "Usage: .go xy <x> <y> [mapid]";
                    Ok(GmCommand::GoXy {
                        x: arg(&rest, 1, XY)?,
                        y: arg(&rest, 2, XY)?,
                        map: opt_map(&rest, 3, XY)?,
                    })
                }
                Some("zonexy") => {
                    const ZONEXY: &str = "Usage: .go zonexy <x 0-100> <y 0-100> [areaid]";
                    Ok(GmCommand::GoZoneXy {
                        x: arg(&rest, 1, ZONEXY)?,
                        y: arg(&rest, 2, ZONEXY)?,
                        area: opt_map(&rest, 3, ZONEXY)?,
                    })
                }
                Some("taxinode") => Ok(GmCommand::GoTaxinode {
                    node: arg(&rest, 1, "Usage: .go taxinode <id>")?,
                }),
                Some("trigger") => Ok(GmCommand::GoTrigger {
                    id: arg(&rest, 1, "Usage: .go trigger <id>")?,
                }),
                Some("grid") => Ok(GmCommand::GoGrid {
                    gx: arg(&rest, 1, "Usage: .go grid <gx> <gy>")?,
                    gy: arg(&rest, 2, "Usage: .go grid <gx> <gy>")?,
                }),
                Some("next") => {
                    // Both a guid and its is-gameobject flag seed the cursor; anything short of
                    // both continues from the stored cursor. upstream: the `ExtractUInt32` pair.
                    let cursor = match (rest.get(1), rest.get(2)) {
                        (Some(guid), Some(is_go)) => {
                            const USAGE: &str = "Usage: .go next [<guid> <isgo>]";
                            let guid = guid.parse().map_err(|_bad| ParseError::Usage(USAGE))?;
                            let is_go: u32 =
                                is_go.parse().map_err(|_bad| ParseError::Usage(USAGE))?;
                            Some((guid, is_go != 0))
                        }
                        _ => None,
                    };
                    Ok(GmCommand::GoNext { cursor })
                }
                Some("warp") => {
                    const WARP_USAGE: &str = "Usage: .go warp <x|y|z|o> <value>";
                    let axis = match rest.get(1).copied() {
                        Some("x") => WarpAxis::X,
                        Some("y") => WarpAxis::Y,
                        Some("z") => WarpAxis::Z,
                        Some("o") => WarpAxis::O,
                        _ => return Err(ParseError::Usage(WARP_USAGE)),
                    };
                    Ok(GmCommand::GoWarp {
                        axis,
                        value: arg(&rest, 2, WARP_USAGE)?,
                    })
                }
                // The bare `""` row: raw coordinates, z required, optional map id — the same shape
                // as `.go xyz`. upstream: `HandleGoCommand`.
                Some(word) if word.parse::<f32>().is_ok() => Ok(GmCommand::GoXyz {
                    x: arg(&rest, 0, USAGE)?,
                    y: arg(&rest, 1, USAGE)?,
                    z: arg(&rest, 2, USAGE)?,
                    map: opt_map(&rest, 3, USAGE)?,
                }),
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        // upstream: movementCommandTable — the port implements only its `cometome` row.
        "movement" => match rest.first().copied() {
            Some("cometome") => Ok(GmCommand::ComeToMe),
            _ => Err(ParseError::Usage("Usage: .movement cometome")),
        },
        "recall" => Ok(GmCommand::Recall),
        "tele" => {
            // upstream: `teleCommandTable`'s three named rows are matched before the table's own
            // `""` row (the bare `.tele <location>`), so a location literally called `add` is
            // unreachable — as upstream.
            match rest.first().copied() {
                Some("add") => {
                    let name = rest.get(1..).unwrap_or_default().join(" ");
                    if name.is_empty() {
                        return Err(ParseError::Usage("Usage: .tele add <location name>"));
                    }
                    return Ok(GmCommand::TeleAdd { name });
                }
                Some("del") => {
                    let name = rest.get(1..).unwrap_or_default().join(" ");
                    if name.is_empty() {
                        return Err(ParseError::Usage("Usage: .tele del <location name>"));
                    }
                    return Ok(GmCommand::TeleDel { name });
                }
                Some("name") => {
                    // `ExtractOptNotLastArg`: the leading word is the player ONLY when something
                    // follows it; a lone word is the location and the selection is the target.
                    let tail = rest.get(1..).unwrap_or_default();
                    let (player, name) = match tail {
                        [] => {
                            return Err(ParseError::Usage(
                                "Usage: .tele name [player] <location name>",
                            ));
                        }
                        [only] => (None, (*only).to_owned()),
                        [first, remainder @ ..] => (Some((*first).to_owned()), remainder.join(" ")),
                    };
                    return Ok(GmCommand::TeleName { player, name });
                }
                _ => {}
            }
            if rest.first().copied() == Some("group") {
                let name = rest
                    .get(1..)
                    .map(|words| words.join(" "))
                    .unwrap_or_default();
                if name.is_empty() {
                    return Err(ParseError::Usage("Usage: .tele group <location name>"));
                }
                return Ok(GmCommand::TeleGroup { name });
            }
            if rest.is_empty() {
                return Err(ParseError::Usage("Usage: .tele <location name>"));
            }
            Ok(GmCommand::Tele {
                name: rest.join(" "),
            })
        }
        "groupgo" => {
            if rest.is_empty() {
                return Err(ParseError::Usage("Usage: .groupgo <player name>"));
            }
            Ok(GmCommand::GroupGo {
                name: rest.join(" "),
            })
        }
        "quest" => {
            const USAGE: &str = "Usage: .quest <add|complete|remove|start> <quest id>";
            let sub = rest.first().ok_or(ParseError::Usage(USAGE))?;
            let quest = arg(&rest, 1, USAGE)?;
            match *sub {
                "add" => Ok(GmCommand::Quest(QuestCommand::Add { quest })),
                "complete" => Ok(GmCommand::Quest(QuestCommand::Complete { quest })),
                "remove" => Ok(GmCommand::Quest(QuestCommand::Remove { quest })),
                "start" => Ok(GmCommand::Quest(QuestCommand::Start { quest })),
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        // upstream: `channelCommandTable`.
        "channel" => match rest.first().copied() {
            // `ExtractUInt32(&args, max); const bool statics = ExtractLiteralArg(&args, "static");`
            // — both extractors are optional and their failures are discarded, so `max` keeps its
            // 10 and a junk token simply is not the `static` literal.
            Some("list") => {
                let mut cursor = 1;
                let max = match rest.get(cursor).and_then(|word| word.parse::<u32>().ok()) {
                    Some(parsed) => {
                        cursor += 1;
                        parsed
                    }
                    None => 10,
                };
                Ok(GmCommand::ChannelList {
                    max,
                    statics: rest
                        .get(cursor)
                        .is_some_and(|word| is_literal_arg(word, "static")),
                })
            }
            Some("static") => {
                const USAGE: &str = "Usage: .channel static <channel name> <on|off>";
                let name = (*rest.get(1).ok_or(ParseError::Usage(USAGE))?).to_owned();
                let state = match rest.get(2).copied() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err(ParseError::Usage(USAGE)),
                };
                Ok(GmCommand::ChannelStatic { name, state })
            }
            // `channelCommandTable` has no bare `""` row, so `.channel` on its own is a
            // sub-command miss, not a listing.
            None | Some(_) => Err(ParseError::Usage("Usage: .channel <list|static>")),
        },
        // upstream: `linkCommandTable` (Chat.cpp:384-391). No bare `""` row, so a bare `.link` is
        // a sub-command miss. Every leaf takes the master guid first; `edit`/`add` then a flag mask,
        // `toggle` a flag mask and an add/remove selector.
        "link" => {
            const USAGE: &str =
                "Usage: .link <add|remove|edit|toggle|check> <master_guid> [flag] [toggle]";
            match rest.first().copied() {
                Some("add") => Ok(GmCommand::Link(LinkCommand::Add {
                    master: arg(&rest, 1, USAGE)?,
                    flags: arg(&rest, 2, USAGE)?,
                })),
                Some("remove") => Ok(GmCommand::Link(LinkCommand::Remove {
                    master: arg(&rest, 1, USAGE)?,
                })),
                Some("edit") => Ok(GmCommand::Link(LinkCommand::Edit {
                    master: arg(&rest, 1, USAGE)?,
                    flags: arg(&rest, 2, USAGE)?,
                })),
                Some("toggle") => Ok(GmCommand::Link(LinkCommand::Toggle {
                    master: arg(&rest, 1, USAGE)?,
                    flags: arg(&rest, 2, USAGE)?,
                    remove: arg(&rest, 3, USAGE)?,
                })),
                Some("check") => Ok(GmCommand::Link(LinkCommand::Check {
                    master: arg(&rest, 1, USAGE)?,
                })),
                None | Some(_) => Err(ParseError::Usage(USAGE)),
            }
        }
        // upstream: `instanceCommandTable` (Chat.cpp:360-366). It has no bare `""` row, so
        // `.instance` alone is a sub-command miss.
        "instance" => {
            const USAGE: &str = "Usage: .instance <listbinds|unbind|stats|savedata>";
            match rest.first().copied() {
                Some("listbinds") => Ok(GmCommand::Instance(InstanceCommand::ListBinds)),
                Some("unbind") => Ok(GmCommand::Instance(InstanceCommand::Unbind {
                    map: parse_instance_unbind_arg(&rest)?,
                })),
                Some("stats") => Ok(GmCommand::Instance(InstanceCommand::Stats)),
                Some("savedata") => Ok(GmCommand::Instance(InstanceCommand::SaveData)),
                None | Some(_) => Err(ParseError::Usage(USAGE)),
            }
        }
        // upstream: `worldStateTable` (Chat.cpp:860-867). Neither it nor its two child tables
        // carries a bare `""` row, so `.worldstate`, `.worldstate wareffort` and
        // `.worldstate scourgeinvasion` are each a sub-command miss.
        "worldstate" => parse_worldstate(&rest),
        // upstream: `auctionCommandTable` (Chat.cpp:106-114).
        //
        // PARTIAL TABLE, deliberately: only the `item` row is wired. `auctionCommandTable`'s other
        // four rows — `alliance`, `horde`, `goblin` and its bare `""` row — all set the caller's
        // `Player::m_ExtraFlags` auction access mode and then send a self-addressed
        // `MSG_AUCTION_HELLO`, and this port has nowhere to keep that per-player mode yet (it needs
        // a session field on `crate::entities::Player`, whose literals live outside this batch's
        // files). Until they land, a `.auction` line that is not `item` is a sub-command miss
        // rather than upstream's catch-all `""` leaf.
        "auction" => match rest.first().copied() {
            Some("item") => parse_auction_item(rest.get(1..).unwrap_or_default()),
            // The four mode leaves. `""` is a real row in `auctionCommandTable` — a leaf whose name
            // is the empty string, reached by a bare `.auction`. Upstream's sub-table dispatch is
            // prefix-matched, so `.auction all` and `.auction g` reach the same handlers.
            None => Ok(GmCommand::Auction(AuctionCommand::Own)),
            Some(word) if !word.is_empty() && "alliance".starts_with(word) => {
                Ok(GmCommand::Auction(AuctionCommand::Alliance))
            }
            Some(word) if !word.is_empty() && "horde".starts_with(word) => {
                Ok(GmCommand::Auction(AuctionCommand::Horde))
            }
            Some(word) if !word.is_empty() && "goblin".starts_with(word) => {
                Ok(GmCommand::Auction(AuctionCommand::Goblin))
            }
            Some(_) => Err(ParseError::Usage(AUCTION_ITEM_USAGE)),
        },
        // upstream: `triggerCommandTable` — `active` and `near` are matched before the table's own
        // `""` row, so a bare argument can only be an area-trigger id or link.
        "trigger" => match rest.first().copied() {
            Some("active") => Ok(GmCommand::TriggerActive),
            // `float distance = (!*args) ? 10.0f : (float)atof(args);` — `atof` never fails, it
            // yields 0.0 for a non-numeric tail. (C `atof` also accepts a numeric PREFIX, e.g.
            // "25abc" → 25.0; Rust's parse does not, which is the one shape that differs.)
            Some("near") => Ok(GmCommand::TriggerNear {
                distance: rest
                    .get(1)
                    .map_or(10.0, |word| word.parse::<f32>().unwrap_or(0.0)),
            }),
            None => Ok(GmCommand::Trigger { id: None }),
            Some(word) => Ok(GmCommand::Trigger {
                id: Some(
                    parse_link_ref(word, "Hareatrigger")
                        // `if (!atId) return false;` — id zero is refused, not looked up.
                        .filter(|id| *id != 0)
                        .ok_or(ParseError::Usage("Usage: .trigger [#areatrigger_id]"))?,
                ),
            }),
        },
        // upstream: `listCommandTable`.
        "list" => {
            const USAGE: &str = "Usage: .list <areatriggers|auras|creature|item|object|talents>";
            match rest.first().copied() {
                Some("areatriggers") => Ok(GmCommand::List(ListCommand::AreaTriggers)),
                // `uint32 auraNameId; ExtractOptUInt32(&args, auraNameId, 0);` — the return value
                // is discarded upstream and `auraNameId` is never initialised, so a non-numeric
                // argument reads uninitialised stack there. This port takes the no-argument value
                // (0, "list them all") — UPSTREAM_BUGS.md (`.list auras` with a non-numeric filter
                // reads an uninitialised id).
                Some("auras") => Ok(GmCommand::List(ListCommand::Auras {
                    aura_type: rest.get(1).and_then(|word| word.parse().ok()).unwrap_or(0),
                })),
                Some("talents") => Ok(GmCommand::List(ListCommand::Talents)),
                Some("creature") => {
                    let (id, scope, count) = list_spawn_args(
                        &rest,
                        "Hcreature_entry",
                        "Usage: .list creature <creature id> [w|a|z|m] [max count]",
                    )?;
                    Ok(GmCommand::List(ListCommand::Creature { id, scope, count }))
                }
                Some("object") => {
                    let (id, scope, count) = list_spawn_args(
                        &rest,
                        "Hgameobject_entry",
                        "Usage: .list object <gameobject id> [w|a|z|m] [max count]",
                    )?;
                    Ok(GmCommand::List(ListCommand::Object { id, scope, count }))
                }
                Some("item") => {
                    const ITEM_USAGE: &str = "Usage: .list item <item id> [max count]";
                    let id = rest
                        .get(1)
                        .and_then(|word| parse_link_ref(word, "Hitem"))
                        .filter(|id| *id != 0)
                        .ok_or(ParseError::Usage(ITEM_USAGE))?;
                    // `if (!ExtractOptUInt32(&args, count, 10)) return false;` — here the failure
                    // IS checked, unlike the `.list creature` count.
                    let count = match rest.get(2) {
                        None => 10,
                        Some(word) => word.parse().map_err(|_bad| ParseError::Usage(ITEM_USAGE))?,
                    };
                    Ok(GmCommand::List(ListCommand::Item { id, count }))
                }
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        "respawn" => Ok(GmCommand::Respawn),
        "aura" => Ok(GmCommand::Aura {
            spell: arg(&rest, 0, "Usage: .aura <spell id>")?,
        }),
        "unaura" => Ok(GmCommand::Unaura {
            spell: arg(&rest, 0, "Usage: .unaura <spell id>")?,
        }),
        "npc" => {
            const USAGE: &str = "Usage: .npc <info|add|delete|factionid|flag|setmodel|changelevel|\
                                 setmovetype|spawndist|spawntime|say|yell|textemote|move|evade|despawn>";
            match rest.first().copied() {
                Some("info") => Ok(GmCommand::Npc(NpcCommand::Info)),
                Some("add") => Ok(GmCommand::Npc(NpcCommand::Add {
                    entry: arg(&rest, 1, "Usage: .npc add <entry>")?,
                })),
                Some("delete") => Ok(GmCommand::Npc(NpcCommand::Delete)),
                Some("factionid") => Ok(GmCommand::Npc(NpcCommand::FactionId {
                    faction: arg(&rest, 1, "Usage: .npc factionid <id>")?,
                })),
                Some("flag") => Ok(GmCommand::Npc(NpcCommand::Flag {
                    flags: arg(&rest, 1, "Usage: .npc flag <flags>")?,
                })),
                Some("setmodel") => Ok(GmCommand::Npc(NpcCommand::SetModel {
                    display: arg(&rest, 1, "Usage: .npc setmodel <display>")?,
                })),
                Some("changelevel") => Ok(GmCommand::Npc(NpcCommand::ChangeLevel {
                    level: arg(&rest, 1, "Usage: .npc changelevel <level>")?,
                })),
                Some("changeentry") => Ok(GmCommand::Npc(NpcCommand::ChangeEntry {
                    // upstream: `atoi(args)` then `if (!newEntryNum) return false;` — entry 0 is
                    // refused as a usage error, exactly like a missing argument.
                    entry: match arg(&rest, 1, "Usage: .npc changeentry <entry>")? {
                        0 => return Err(ParseError::Usage("Usage: .npc changeentry <entry>")),
                        entry => entry,
                    },
                })),
                Some("allowmove") => Ok(GmCommand::Npc(NpcCommand::AllowMove)),
                // upstream: `npcGroupCommandTable` — a sub-table with `info` as its only live
                // entry (`behavior show`/`set` are commented out in Chat.cpp).
                Some("group") => match rest.get(1).copied() {
                    Some("info") => Ok(GmCommand::Npc(NpcCommand::GroupInfo)),
                    _ => Err(ParseError::Usage("Usage: .npc group info")),
                },
                // upstream: `npcFormationCommandTable` — `info`, `reset`, `switch #formationId`.
                Some("formation") => match rest.get(1).copied() {
                    Some("info") => Ok(GmCommand::Npc(NpcCommand::FormationInfo)),
                    Some("reset") => Ok(GmCommand::Npc(NpcCommand::FormationReset)),
                    Some("switch") => Ok(GmCommand::Npc(NpcCommand::FormationSwitch {
                        shape: arg(
                            &rest,
                            2,
                            "Please provide a valid formation id!\n.npc formation switch #formationId",
                        )?,
                    })),
                    _ => Err(ParseError::Usage(
                        "Usage: .npc formation <info|reset|switch>",
                    )),
                },
                Some("additem") => {
                    const ADDITEM_USAGE: &str = "Usage: .npc additem <item> [maxcount] [incrtime]";
                    // upstream: `ExtractUint32KeyFromLink(&args, "Hitem", itemId)` — required —
                    // then two `ExtractOptUInt32(&args, …, 0)`, which fail the command (rather than
                    // ignore the tail) when an argument that IS there will not parse.
                    let item = rest
                        .get(1)
                        .copied()
                        .and_then(parse_item_ref)
                        .ok_or(ParseError::Usage(ADDITEM_USAGE))?;
                    Ok(GmCommand::Npc(NpcCommand::AddItem {
                        item,
                        max_count: opt_map(&rest, 2, ADDITEM_USAGE)?.unwrap_or(0),
                        incr_time: opt_map(&rest, 3, ADDITEM_USAGE)?.unwrap_or(0),
                    }))
                }
                Some("delitem") => {
                    const DELITEM_USAGE: &str = "Usage: .npc delitem <item>";
                    Ok(GmCommand::Npc(NpcCommand::DelItem {
                        item: rest
                            .get(1)
                            .copied()
                            .and_then(parse_item_ref)
                            .ok_or(ParseError::Usage(DELITEM_USAGE))?,
                    }))
                }
                Some("setmovetype") => Ok(GmCommand::Npc(NpcCommand::SetMoveType {
                    kind: arg(&rest, 1, "Usage: .npc setmovetype <0|1|2>")?,
                })),
                Some("spawndist") => Ok(GmCommand::Npc(NpcCommand::SpawnDist {
                    dist: arg(&rest, 1, "Usage: .npc spawndist <yards>")?,
                })),
                Some("spawntime") => Ok(GmCommand::Npc(NpcCommand::SpawnTime {
                    secs: arg(&rest, 1, "Usage: .npc spawntime <seconds>")?,
                })),
                Some("say") => Ok(GmCommand::Npc(NpcCommand::Say {
                    text: npc_text(&rest)?,
                })),
                Some("yell") => Ok(GmCommand::Npc(NpcCommand::Yell {
                    text: npc_text(&rest)?,
                })),
                Some("textemote") => Ok(GmCommand::Npc(NpcCommand::TextEmote {
                    text: npc_text(&rest)?,
                })),
                Some("move") => Ok(GmCommand::Npc(NpcCommand::Move)),
                Some("evade") => Ok(GmCommand::Npc(NpcCommand::Evade)),
                Some("despawn") => Ok(GmCommand::Npc(NpcCommand::Despawn)),
                Some("follow") => Ok(GmCommand::Npc(NpcCommand::Follow)),
                Some("unfollow") => Ok(GmCommand::Npc(NpcCommand::Unfollow)),
                Some("tame") => Ok(GmCommand::Npc(NpcCommand::Tame)),
                Some("tempspawn") => Ok(GmCommand::Npc(NpcCommand::TempSpawn {
                    entry: arg(&rest, 1, "Usage: .npc tempspawn <entry> <secs>")?,
                    secs: arg(&rest, 2, "Usage: .npc tempspawn <entry> <secs>")?,
                })),
                Some("playemote") => Ok(GmCommand::Npc(NpcCommand::PlayEmote {
                    emote: arg(&rest, 1, "Usage: .npc playemote <emote>")?,
                })),
                Some("addweapon") => Ok(GmCommand::Npc(NpcCommand::AddWeapon)),
                Some("name") => Ok(GmCommand::Npc(NpcCommand::Name)),
                Some("subname") => Ok(GmCommand::Npc(NpcCommand::SubName)),
                Some("threat") => Ok(GmCommand::Npc(NpcCommand::Threat)),
                Some("showloot") => Ok(GmCommand::Npc(NpcCommand::ShowLoot)),
                Some("aiinfo") => Ok(GmCommand::Npc(NpcCommand::AiInfo)),
                Some("spelllist") => Ok(GmCommand::Npc(NpcCommand::SpellList)),
                Some("whisper") => {
                    const WHISPER_USAGE: &str = "Usage: .npc whisper <player> <text>";
                    let player = rest
                        .get(1)
                        .copied()
                        .ok_or(ParseError::Usage(WHISPER_USAGE))?
                        .to_owned();
                    let text = rest.get(2..).unwrap_or_default().join(" ");
                    if text.is_empty() {
                        return Err(ParseError::Usage(WHISPER_USAGE));
                    }
                    Ok(GmCommand::Npc(NpcCommand::Whisper { player, text }))
                }
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        "gobject" => {
            const USAGE: &str = "Usage: .gobject <add <entry>|delete <guid>>";
            match rest.first().copied() {
                Some("add") => Ok(GmCommand::Gobject(GobjectCommand::Add {
                    entry: arg(&rest, 1, "Usage: .gobject add <entry>")?,
                })),
                Some("delete") => Ok(GmCommand::Gobject(GobjectCommand::Delete {
                    guid: arg(&rest, 1, "Usage: .gobject delete <guid>")?,
                })),
                Some("activate") => Ok(GmCommand::Gobject(GobjectCommand::Activate {
                    guid: arg(&rest, 1, "Usage: .gobject activate <guid>")?,
                })),
                Some("despawn") => Ok(GmCommand::Gobject(GobjectCommand::Despawn {
                    guid: arg(&rest, 1, "Usage: .gobject despawn <guid>")?,
                })),
                // Both take `ExtractOptFloat(&args, distance, 10.0f)`; they differ only in where
                // they look for objects.
                Some("near") => Ok(GmCommand::Gobject(GobjectCommand::Near {
                    distance: rest
                        .get(1)
                        .and_then(|word| word.parse().ok())
                        .unwrap_or(10.0),
                })),
                Some("nearspawned") => Ok(GmCommand::Gobject(GobjectCommand::NearSpawned {
                    distance: rest
                        .get(1)
                        .and_then(|word| word.parse().ok())
                        .unwrap_or(10.0),
                })),
                Some("target") => Ok(GmCommand::Gobject(GobjectCommand::Target {
                    entry: rest.get(1).and_then(|word| word.parse().ok()),
                })),
                Some("move") => {
                    const MOVE_USAGE: &str = "Usage: .gobject move <guid> [x y z]";
                    let guid = arg(&rest, 1, MOVE_USAGE)?;
                    let pos = match (rest.get(2), rest.get(3), rest.get(4)) {
                        (Some(x), Some(y), Some(z)) => Some((
                            x.parse().map_err(|_bad| ParseError::Usage(MOVE_USAGE))?,
                            y.parse().map_err(|_bad| ParseError::Usage(MOVE_USAGE))?,
                            z.parse().map_err(|_bad| ParseError::Usage(MOVE_USAGE))?,
                        )),
                        _ => None,
                    };
                    Ok(GmCommand::Gobject(GobjectCommand::Move { guid, pos }))
                }
                Some("respawn") => Ok(GmCommand::Gobject(GobjectCommand::Respawn {
                    guid: arg(&rest, 1, "Usage: .gobject respawn <guid> [seconds]")?,
                    despawn_secs: match rest.get(2) {
                        Some(word) => Some(word.parse().map_err(|_bad| {
                            ParseError::Usage("Usage: .gobject respawn <guid> [seconds]")
                        })?),
                        None => None,
                    },
                })),
                Some("turn") => Ok(GmCommand::Gobject(GobjectCommand::Turn {
                    guid: arg(&rest, 1, "Usage: .gobject turn <guid> [orientation]")?,
                    orientation: rest.get(2).and_then(|word| word.parse().ok()),
                })),
                _ => Err(ParseError::Usage(USAGE)),
            }
        }
        // upstream: `wpCommandTable`. The port implements the `show` row; `show on|off` drives the
        // visual markers, and a bare `show` keeps the port's own path readout.
        "wp" => match (rest.first().copied(), rest.get(1).copied()) {
            (Some("show"), Some("on")) => Ok(GmCommand::WpShow(WpShow::On)),
            (Some("show"), Some("off")) => Ok(GmCommand::WpShow(WpShow::Off)),
            (Some("show"), Some("info")) => Ok(GmCommand::WpShow(WpShow::Info)),
            (Some("show"), Some("first")) => Ok(GmCommand::WpShow(WpShow::First)),
            (Some("show"), Some("last")) => Ok(GmCommand::WpShow(WpShow::Last)),
            // The port's own path readout, kept as an extension: upstream's bare `show` is a usage
            // error, and this line is what `.wp` has answered since it landed.
            (Some("show"), None) => Ok(GmCommand::WpInfo),
            // `.wp add [dbGuid [pathId [origin]]]`. Every argument is optional: with a marker
            // selected the leaf takes its target from the marker, and `ExtractOptUInt32` supplies
            // the defaults otherwise. upstream: `HandleWpAddCommand` (:2861).
            (Some("add"), _) => Ok(GmCommand::Wp(WpCommand::Add {
                db_guid: opt_u32(rest.get(1).copied())?,
                path_id: opt_u32(rest.get(2).copied())?.unwrap_or(0),
                origin: opt_u32(rest.get(3).copied())?,
            })),
            (Some("modify"), Some(sub)) => Ok(GmCommand::Wp(WpCommand::Modify(parse_wp_modify(
                sub,
                rest.get(2).copied(),
            )?))),
            // `.wp export <file> [dbGuid [pathId [origin]]]`. upstream: `HandleWpExportCommand`
            // (:3458) — its `ExtractLiteralArg` makes the file name mandatory and first.
            (Some("export"), Some(file)) => Ok(GmCommand::Wp(WpCommand::Export {
                file: (*file).to_owned(),
                db_guid: opt_u32(rest.get(2).copied())?,
                path_id: opt_u32(rest.get(3).copied())?.unwrap_or(0),
                origin: opt_u32(rest.get(4).copied())?,
            })),
            (Some("export"), None) => Err(ParseError::Usage(
                "Usage: .wp export <file> [dbGuid [pathId [origin]]]",
            )),
            _ => Err(ParseError::Usage(
                "Usage: .wp <show [on|off|info|first|last]|add|modify|export>",
            )),
        },
        "announce" => {
            if rest.is_empty() {
                return Err(ParseError::Usage("Usage: .announce <text>"));
            }
            Ok(GmCommand::Announce {
                text: rest.join(" "),
            })
        }
        "summon" | "namego" => match rest.first() {
            Some(name) => Ok(GmCommand::Summon {
                name: (*name).to_owned(),
            }),
            None => Err(ParseError::Usage("Usage: .summon <character name>")),
        },
        "appear" | "goname" => match rest.first() {
            Some(name) => Ok(GmCommand::Appear {
                name: (*name).to_owned(),
            }),
            None => Err(ParseError::Usage("Usage: .appear <character name>")),
        },
        "lookup" => {
            const USAGE: &str = "Usage: .lookup <item|creature|object|quest|spell|tele|skill|area|faction|taxinode|itemset|event|pool|account|player> <name>";
            if let Some(sub @ ("account" | "player")) = rest.first().copied() {
                return parse_lookup_accounts(sub, raw_tail(raw_tail(line, head), sub));
            }
            let kind = match rest.first().copied() {
                Some("item") => LookupKind::Item,
                Some("creature") => LookupKind::Creature,
                Some("object") => LookupKind::Object,
                Some("quest") => LookupKind::Quest,
                Some("spell") => LookupKind::Spell,
                Some("tele") => LookupKind::Tele,
                Some("skill") => LookupKind::Skill,
                Some("area") => LookupKind::Area,
                Some("faction") => LookupKind::Faction,
                Some("taxinode") => LookupKind::TaxiNode,
                Some("itemset") => LookupKind::ItemSet,
                Some("event") => LookupKind::Event,
                Some("pool") => LookupKind::Pool,
                _ => return Err(ParseError::Usage(USAGE)),
            };
            let query = rest.get(1..).unwrap_or_default().join(" ");
            if query.is_empty() {
                return Err(ParseError::Usage(USAGE));
            }
            Ok(GmCommand::Lookup { kind, query })
        }
        "morph" => Ok(GmCommand::Morph {
            display: arg(&rest, 0, "Usage: .morph <display id>")?,
        }),
        "demorph" => Ok(GmCommand::Demorph),
        "mount" => Ok(GmCommand::Mount {
            display: arg(&rest, 0, "Usage: .mount <display id>")?,
        }),
        "dismount" => Ok(GmCommand::Dismount),
        "maxskill" => Ok(GmCommand::MaxSkill),
        "guild" => parse_guild(raw_tail(line, head)),
        "bot" => {
            const USAGE: &str = "Usage: .bot <self | add <name> | remove <name> | init <name> | \
                always <name> | list | ahbot <stats|update|expire|<itemId>> | \
                <gear|equip|upgrade|train|food|potions|consumables|reagents|\
                prepare|enchants|ammo|pet|levelup> <name>>";
            let action = match rest.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("self") => BotAction::SelfToggle {
                    // `.bot self login` persists the choice across logins.
                    persist: rest.get(1).is_some_and(|s| s.eq_ignore_ascii_case("login")),
                },
                Some("pol") => BotAction::Policy(rest.get(1..).unwrap_or(&[]).join(" ")),
                Some("list") => BotAction::List,
                Some("add" | "login") => BotAction::Add(bot_name(&rest, USAGE)?),
                Some("remove" | "logout" | "rm") => BotAction::Remove(bot_name(&rest, USAGE)?),
                Some("init" | "random") => BotAction::Init(bot_name(&rest, USAGE)?),
                Some("always") => BotAction::Always {
                    name: bot_name(&rest, USAGE)?,
                },
                // `.bot ahbot <sub>` — the subcommand tail (everything after `ahbot`) goes verbatim
                // to the AHbot console handler on the manager thread.
                Some("ahbot") => BotAction::Ahbot(rest.get(1..).unwrap_or(&[]).join(" ")),
                // Everything else: a factory op (`gear`/`food`/`pet`/…, possibly `=<quality>`).
                Some(token) => match parse_factory_op(token) {
                    Some(op) => BotAction::Factory {
                        op,
                        name: bot_name(&rest, USAGE)?,
                    },
                    None => return Err(ParseError::Usage(USAGE)),
                },
                None => return Err(ParseError::Usage(USAGE)),
            };
            Ok(GmCommand::Bot(action))
        }
        "damage" => Ok(GmCommand::Damage {
            amount: arg(&rest, 0, "Usage: .damage <amount>")?,
        }),
        "kill" => Ok(GmCommand::Kill),
        "combat" => match rest.first().copied() {
            Some("stop") => Ok(GmCommand::CombatStop),
            Some("list") => Ok(GmCommand::CombatList),
            _ => Err(ParseError::Usage("Usage: .combat <stop|list>")),
        },
        "bg" => match rest.first().copied() {
            Some("start") => Ok(GmCommand::Bg(BgCommand::Start)),
            Some("stop") => Ok(GmCommand::Bg(BgCommand::Stop)),
            _ => Err(ParseError::Usage("Usage: .bg <start|stop>")),
        },
        "pool" => match rest.first().copied() {
            Some("list") => Ok(GmCommand::Pool(PoolCommand::List)),
            Some("spawns") => Ok(GmCommand::Pool(PoolCommand::Spawns {
                id: arg(&rest, 1, "Usage: .pool spawns <id>")?,
            })),
            // The bare `""` row: `.pool <id>`. upstream: `HandlePoolInfoCommand`.
            _ => Ok(GmCommand::Pool(PoolCommand::Info {
                id: arg(&rest, 0, "Usage: .pool <list|spawns <id>|<id>>")?,
            })),
        },
        // `.character <deleted <…>|rename|reputation>` — the ported leaves of
        // `characterCommandTable` and its nested `characterDeletedCommandTable`.
        // upstream: classic/src/game/Chat/Chat.cpp `characterCommandTable` (:161-166) +
        // `characterDeletedCommandTable` (:149-156).
        "character" => match rest.first().copied() {
            Some("deleted") => parse_character_deleted(rest.get(1..).unwrap_or_default()),
            Some("rename") => Ok(GmCommand::CharacterRename {
                name: rest.get(1).map(|name| (*name).to_owned()),
            }),
            Some("reputation") => Ok(GmCommand::CharacterReputation {
                name: rest.get(1).map(|name| (*name).to_owned()),
            }),
            _ => Err(ParseError::Usage(CHARACTER_USAGE)),
        },
        // The `.debug` family. upstream: classic/src/game/Chat/Chat.cpp `debugCommandTable` (:238).
        "debug" => match rest.first().copied() {
            // `{ "bg", SEC_ADMINISTRATOR, false, &HandleDebugBattlegroundCommand }` — a bare
            // toggle, no on/off argument.
            Some("bg") => Ok(GmCommand::Debug(DebugCommand::Bg)),
            // `{ "play", SEC_MODERATOR, false, nullptr, "", debugPlayCommandTable }` →
            // `{ "petdismiss", SEC_MODERATOR, false, &HandleDebugPetDismissSound }` (Chat.cpp:188);
            // `ExtractUInt32` failing is the handler's `return false` — the usage line.
            Some("play") if rest.get(1).copied() == Some("petdismiss") => {
                Ok(GmCommand::Debug(DebugCommand::PlayPetDismiss {
                    sound: arg(&rest, 2, DEBUG_USAGE)?,
                }))
            }
            _ => Err(ParseError::Usage(DEBUG_USAGE)),
        },
        // Only the `queue` leaf of `ticketsCommandTable` is ported; ticket resolution is the web
        // portal's. upstream: classic/src/game/Chat/Chat.cpp `ticketsCommandTable` (:888).
        "tickets" => match (rest.first().copied(), rest.get(1).copied()) {
            // upstream: `ExtractOnOff`, which takes only these two literals.
            (Some("queue"), Some("on")) => Ok(GmCommand::TicketsQueue { on: true }),
            (Some("queue"), Some("off")) => Ok(GmCommand::TicketsQueue { on: false }),
            _ => Err(ParseError::Usage("Usage: .tickets queue <on|off>")),
        },
        "send" => parse_send(raw_tail(line, head)),
        "loot" => match rest.first().copied() {
            Some("stats") => parse_loot_stats(rest.get(1..).unwrap_or_default()),
            _ => Err(ParseError::Usage(LOOT_STATS_USAGE)),
        },
        "event" => match rest.first().copied() {
            // Upstream's argument test is `std::string(args) == "all"`, so only the bare literal
            // widens the listing; anything else falls through as the active-only form.
            // upstream: `HandleEventListCommand`.
            Some("list") => Ok(GmCommand::EventList {
                all: rest.get(1).copied() == Some("all"),
            }),
            Some("start") => Ok(GmCommand::EventStart {
                id: arg(&rest, 1, "Usage: .event start <id>")?,
            }),
            Some("stop") => Ok(GmCommand::EventStop {
                id: arg(&rest, 1, "Usage: .event stop <id>")?,
            }),
            // The bare `""` row: `.event <id>`. upstream: `HandleEventInfoCommand`.
            _ => Ok(GmCommand::EventInfo {
                id: arg(&rest, 0, "Usage: .event <list|start <id>|stop <id>|<id>>")?,
            }),
        },
        "distance" => Ok(GmCommand::Distance),
        "pinfo" => Ok(GmCommand::PInfo {
            name: rest.first().map(|name| (*name).to_owned()),
        }),
        "guid" => Ok(GmCommand::Guid),
        "taxicheat" => match rest.first().copied() {
            Some("on") => Ok(GmCommand::TaxiCheat { on: true }),
            Some("off") => Ok(GmCommand::TaxiCheat { on: false }),
            _ => Err(ParseError::Usage("Usage: .taxicheat <on|off>")),
        },
        "explorecheat" => match rest.first().copied() {
            Some("on") => Ok(GmCommand::ExploreCheat { on: true }),
            Some("off") => Ok(GmCommand::ExploreCheat { on: false }),
            _ => Err(ParseError::Usage("Usage: .explorecheat <on|off>")),
        },
        "save" => Ok(GmCommand::Save),
        "saveall" => Ok(GmCommand::SaveAll),
        "start" => Ok(GmCommand::Start),
        "los" => Ok(GmCommand::Los),
        _ => Err(ParseError::Unknown),
    }
}

/// The single bot-name argument for `.bot add|remove|init` (the word at `rest[1]`). Bot character
/// names are single tokens, so a missing name fails with the `.bot` usage line.
fn bot_name(rest: &[&str], usage: &'static str) -> Result<String, ParseError> {
    rest.get(1)
        .filter(|name| !name.is_empty())
        .map(|name| (*name).to_owned())
        .ok_or(ParseError::Usage(usage))
}

/// The text argument for `.npc say|yell|textemote` (everything after the sub-command word).
fn npc_text(rest: &[&str]) -> Result<String, ParseError> {
    let text = rest.get(1..).unwrap_or_default().join(" ");
    if text.is_empty() {
        return Err(ParseError::Usage("Usage: .npc <say|yell|textemote> <text>"));
    }
    Ok(text)
}

/// A `0.1..=10.0` speed/scale multiplier at `rest[1]`, or the usage line. upstream: the
/// `.modify` speed handlers' range check.
fn speed_rate(rest: &[&str], what: &'static str) -> Result<f32, ParseError> {
    let usage = match what {
        "swim" => "Usage: .modify swim <0.1-10>",
        "bwalk" => "Usage: .modify bwalk <0.1-10>",
        "aspeed" => "Usage: .modify aspeed <0.1-10>",
        "scale" => "Usage: .modify scale <0.1-10>",
        _ => "Usage: .modify speed <0.1-10>",
    };
    let rate: f32 = arg(rest, 1, usage)?;
    if !(0.1..=10.0).contains(&rate) {
        return Err(ParseError::Usage(usage));
    }
    Ok(rate)
}

/// An optional trailing unsigned id (a `.go` map or area id) at `index`: absent = `None`, present
/// but unparsable = the usage line. upstream: `ChatHandler::ExtractOptUInt32`, which likewise fails
/// the command rather than silently ignoring a malformed tail.
fn opt_map(rest: &[&str], index: usize, usage: &'static str) -> Result<Option<u32>, ParseError> {
    match rest.get(index) {
        Some(word) => word
            .parse()
            .map(Some)
            .map_err(|_bad| ParseError::Usage(usage)),
        None => Ok(None),
    }
}

/// Parses the `.worldstate` sub-table.
///
/// The refusal shapes are upstream's, and they are NOT uniform: `wareffort phase` answers a bad
/// argument with the War Effort readout (not a usage line) and returns true; `counter`, `state`,
/// `battleswon` and `startzone` each print their own custom message and return true, which this
/// port carries verbatim through [`ParseError::Usage`] (whose only effect is to print the string);
/// and `set` alone returns false, i.e. the generic syntax refusal.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleWarEffortCommand` / `HandleWarEffortPhaseCommand` /
/// `HandleWarEffortCounterCommand` / `HandleScourgeInvasionCommand` /
/// `HandleScourgeInvasionStateCommand` / `HandleScourgeInvasionBattlesWonCommand` /
/// `HandleScourgeInvasionStartZone` / `HandleVariablePrint` / `HandleSetVariable`
fn parse_worldstate(rest: &[&str]) -> Result<GmCommand, ParseError> {
    /// upstream: `RESOURCE_MAX` (WorldState.h:175).
    const RESOURCE_MAX: u32 = 30;
    /// upstream: `SI_STATE_MAX` (WorldState.h:227).
    const SI_STATE_MAX: u32 = 3;
    const USAGE: &str = "Usage: .worldstate <wareffort|scourgeinvasion|variables|set>";
    match rest.first().copied() {
        Some("wareffort") => match rest.get(1).copied() {
            // `HandleWarEffortCommand` ignores its args entirely.
            Some("show") => Ok(GmCommand::WorldState(WorldStateCommand::WarEffortShow)),
            // `if (!ExtractUInt32(&args, param)) { print the AQ readout; return true; }` — the
            // transition itself is then run UNVALIDATED on whatever parsed.
            Some("phase") => Ok(GmCommand::WorldState(WorldStateCommand::WarEffortPhase {
                phase: rest.get(2).and_then(|word| word.parse::<u32>().ok()),
            })),
            Some("counter") => {
                let index = rest
                    .get(2)
                    .and_then(|word| word.parse::<u32>().ok())
                    .filter(|index| *index < RESOURCE_MAX)
                    .ok_or(ParseError::Usage("Enter valid index for counter."))?;
                let value = rest
                    .get(3)
                    .and_then(|word| word.parse::<u32>().ok())
                    .ok_or(ParseError::Usage("Enter valid value for counter."))?;
                Ok(GmCommand::WorldState(WorldStateCommand::WarEffortCounter {
                    index,
                    value,
                }))
            }
            None | Some(_) => Err(ParseError::Usage(
                "Usage: .worldstate wareffort <show|phase|counter>",
            )),
        },
        Some("scourgeinvasion") => match rest.get(1).copied() {
            // `HandleScourgeInvasionCommand` is `{ return true; }` — it prints nothing.
            Some("show") => Ok(GmCommand::WorldState(
                WorldStateCommand::ScourgeInvasionShow,
            )),
            Some("state") => {
                let value = rest
                    .get(2)
                    .and_then(|word| word.parse::<u32>().ok())
                    .filter(|value| *value < SI_STATE_MAX)
                    .ok_or(ParseError::Usage("Enter valid value for state."))?;
                Ok(GmCommand::WorldState(
                    WorldStateCommand::ScourgeInvasionState { value },
                ))
            }
            Some("battleswon") => Ok(GmCommand::WorldState(
                WorldStateCommand::ScourgeInvasionBattlesWon {
                    count: arg(rest, 2, "Enter valid count for battles won.")?,
                },
            )),
            // `ExtractInt32` and then `StartZoneEvent(SIZoneIds(value))` with no range check —
            // the message's "(0-7)" is advisory only.
            Some("startzone") => Ok(GmCommand::WorldState(
                WorldStateCommand::ScourgeInvasionStartZone {
                    zone: arg(rest, 2, "Enter valid SIZoneId (0-7).")?,
                },
            )),
            None | Some(_) => Err(ParseError::Usage(
                "Usage: .worldstate scourgeinvasion <show|state|battleswon|startzone>",
            )),
        },
        // `HandleVariablePrint` ignores its args entirely.
        Some("variables") => Ok(GmCommand::WorldState(WorldStateCommand::Variables)),
        // The one leaf of the family that returns FALSE on a bad argument, so a malformed id or
        // value is the generic syntax refusal rather than a custom message.
        Some("set") => Ok(GmCommand::WorldState(WorldStateCommand::Set {
            id: arg(rest, 1, "Usage: .worldstate set <id> <value>")?,
            value: arg(rest, 2, "Usage: .worldstate set <id> <value>")?,
        })),
        None | Some(_) => Err(ParseError::Usage(USAGE)),
    }
}

/// The one usage line `.auction item` can answer with. `auctionCommandTable`'s rows carry an empty
/// `Help`, so upstream's `return false` prints `LANG_CMD_SYNTAX` ("Incorrect syntax.") and then
/// nothing else — the row has no child table for `ShowHelpForSubCommands` to walk. The port spells
/// the argument shape out instead, as its other leaves do.
const AUCTION_ITEM_USAGE: &str = "Usage: .auction item (alliance|horde|goblin) item[:count] price [buyout] \
     [short|long|verylong]";

/// Parses `.auction item`'s arguments: `(alliance|horde|goblin) item[:count] price [buyout]
/// [short|long|verylong]`.
///
/// Three shapes here are upstream's and are easy to get wrong:
///
/// * The house and time words are matched with `strncmp(arg, lit, strlen(arg)) == 0`, so any
///   PREFIX of the literal is accepted — `.auction item a 2589 100` names the alliance house, and
///   `s` / `l` / `v` name the three durations. An argument LONGER than the literal can never match,
///   because the comparison then runs past the literal's terminating NUL.
/// * The buyout is `ExtractOptUInt32(&args, buyout, 0)`, which defaults only when there is nothing
///   left to read; a non-numeric word there is a hard failure. **A duration therefore cannot be
///   given without a buyout** — `.auction item a 2589 100 short` is a usage refusal, not a 2-hour
///   auction.
/// * Anything after the duration word is simply never read, so trailing junk is accepted.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand` (:4004-4054)
fn parse_auction_item(rest: &[&str]) -> Result<GmCommand, ParseError> {
    /// upstream: AuctionHouseMgr.h `MIN_AUCTION_TIME` (`2*HOUR`).
    const MIN_AUCTION_TIME_SECS: u32 = 2 * 3600;
    let usage = || ParseError::Usage(AUCTION_ITEM_USAGE);
    let house_word = rest.first().copied().ok_or_else(usage)?;
    let house = if "alliance".starts_with(house_word) {
        AuctionHouseArg::Alliance
    } else if "horde".starts_with(house_word) {
        AuctionHouseArg::Horde
    } else if "goblin".starts_with(house_word) {
        AuctionHouseArg::Goblin
    } else {
        return Err(usage());
    };
    let (entry, count) = rest
        .get(1)
        .copied()
        .and_then(parse_auction_item_ref)
        .ok_or_else(usage)?;
    let price: u32 = rest
        .get(2)
        .and_then(|word| word.parse().ok())
        .ok_or_else(usage)?;
    let buyout: u32 = match rest.get(3).copied() {
        None => 0,
        Some(word) => word.parse().map_err(|_err| usage())?,
    };
    let etime_secs = match rest.get(4).copied() {
        None => 4 * MIN_AUCTION_TIME_SECS,
        Some(word) if "short".starts_with(word) => MIN_AUCTION_TIME_SECS,
        Some(word) if "long".starts_with(word) => 2 * MIN_AUCTION_TIME_SECS,
        Some(word) if "verylong".starts_with(word) => 4 * MIN_AUCTION_TIME_SECS,
        Some(_) => return Err(usage()),
    };
    Ok(GmCommand::Auction(AuctionCommand::Item {
        house,
        entry,
        count,
        price,
        buyout,
        etime_secs,
    }))
}

/// `.auction item`'s `item[:count]` word, as its two-step `sscanf` reads it: `"%u:%u"` first, then
/// `"%u"` with the count left at 1.
///
/// `sscanf` stops at the first character it cannot consume rather than failing, so `2589abc` is
/// item 2589 and `2589:abc` is item 2589 at count 1 — both are accepted upstream and both are
/// accepted here. `None` (no leading digit at all) is the `return false` usage refusal.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand` (:4026-4030)
fn parse_auction_item_ref(word: &str) -> Option<(u32, u32)> {
    /// The leading decimal run `%u` would consume, or `None` when there is none.
    fn leading_u32(text: &str) -> Option<u32> {
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }
    let (head, tail) = match word.split_once(':') {
        Some((head, tail)) => (head, Some(tail)),
        None => (word, None),
    };
    let entry = leading_u32(head)?;
    Some((entry, tail.and_then(leading_u32).unwrap_or(1)))
}

/// Parses the `index`th word as a number, or fails with the usage line.
fn arg<T: std::str::FromStr>(
    rest: &[&str],
    index: usize,
    usage: &'static str,
) -> Result<T, ParseError> {
    rest.get(index)
        .and_then(|word| word.parse().ok())
        .ok_or(ParseError::Usage(usage))
}

/// The optional trailing `triggered` literal every leaf of the `.cast` sub-table accepts.
///
/// Upstream reads it with `ExtractLiteralArg(&args, "triggered")` and then refuses leftover text
/// with `if (!triggered && *args) return false;` — a guard against a mistyped flag, so it only
/// fires when the literal was absent. Text after the flag is ignored, as every chat command ignores
/// words past its last argument: `.cast self 133 triggered junk` casts, upstream and here.
///
/// `ExtractLiteralArg` clamps its compare length to the word (`if (largs < l) l = largs;`), so
/// any non-empty prefix of the literal names it: `.cast self 133 t` and `trig` are triggered casts.
/// The compare is a case-sensitive `strncmp`, and a word longer than the literal is refused.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleCastBackCommand` / `HandleCastDistCommand` /
/// `HandleCastSelfCommand` / `HandleCastTargetCommand`;
/// classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractLiteralArg`
fn triggered_suffix(rest: &[&str], index: usize, usage: &'static str) -> Result<bool, ParseError> {
    match rest.get(index).copied() {
        None => Ok(false),
        Some(word) if is_literal_arg(word, "triggered") => Ok(true),
        Some(_) => Err(ParseError::Usage(usage)),
    }
}

/// Whether one argument word names the literal `lit` the way `ExtractLiteralArg` reads it: the
/// compare length is clamped to the word (`if (largs < l) l = largs;`), so any non-empty prefix of
/// the literal matches, a word longer than it never does, and the `strncmp` is case-sensitive.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractLiteralArg` (:2383-2397)
fn is_literal_arg(word: &str, lit: &str) -> bool {
    !word.is_empty() && lit.starts_with(word)
}

/// An item argument: a bare entry id, or the id inside a chat item link
/// (`|cff…|Hitem:2589:0:0:0|h[Linen Cloth]|h|r`). upstream: `ChatHandler::ExtractItemId`.
fn parse_item_ref(word: &str) -> Option<u32> {
    parse_link_ref(word, "Hitem")
}

/// A raw id, or the id carried by a shift-click link of the form `|c…|H<key>:<id>|h[name]|h|r`.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractUint32KeyFromLink`
fn parse_link_ref(word: &str, key: &str) -> Option<u32> {
    if let Ok(entry) = word.parse() {
        return Some(entry);
    }
    let after = word.split(&format!("{key}:")).nth(1)?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `.instance unbind`'s one argument: `None` for the "all maps" form, `Some(map)` for a single map.
///
/// The shape is deliberately odd, and it is upstream's. `strncmp(args, "all", strlen(args)) != 0`
/// compares only as many characters as the ARGUMENT is long, so `a` and `al` are "all" too; an
/// argument longer than three characters can never match, because it runs past `"all"`'s terminating
/// NUL. Anything else must begin with a digit (`isNumeric(args[0])`) or the handler returns false —
/// the usage line — and the map id is then `atoi`, which takes the leading digit run and stops.
/// `args` is the whole untokenised remainder, which is why this joins the words back together:
/// `.instance unbind a b` is `strlen == 3` and therefore NOT "all", where matching on the first word
/// alone would wrongly accept it.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceUnbindCommand` (:6068)
fn parse_instance_unbind_arg(rest: &[&str]) -> Result<Option<u32>, ParseError> {
    const USAGE: &str = "Usage: .instance unbind <all|map id>";
    let args = rest.get(1..).unwrap_or_default().join(" ");
    // `if (!*args) return false;`
    if args.is_empty() {
        return Err(ParseError::Usage(USAGE));
    }
    if "all".starts_with(args.as_str()) {
        return Ok(None);
    }
    // `if (!isNumeric(args[0])) return false;` then `mapid = atoi(args)`.
    let digits: String = args.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return Err(ParseError::Usage(USAGE));
    }
    Ok(Some(digits.parse().unwrap_or(0)))
}

/// The `<id> [w|a|z|m] [count]` argument shape `.list creature` and `.list object` share.
///
/// The scope literal is matched on its FIRST LETTER; anything else rewinds the cursor so the same
/// token is re-read as the count, with the scope defaulting to ZONE. When that re-read fails
/// upstream discards the failure and leaves `count` at `MaxResult`, so this does too.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand` (:2186-2214)
fn list_spawn_args(
    rest: &[&str],
    key: &str,
    usage: &'static str,
) -> Result<(u32, ListScope, u32), ParseError> {
    /// `static const uint32 MaxResult = 200;`
    const MAX_RESULT: u32 = 200;
    let id = rest
        .get(1)
        .and_then(|word| parse_link_ref(word, key))
        .filter(|id| *id != 0)
        .ok_or(ParseError::Usage(usage))?;
    // `za == nullptr` — no literal at all — is upstream's `noRestriction` arm, and it never even
    // reaches the count extractor.
    let Some(literal) = rest.get(2) else {
        return Ok((id, ListScope::World, MAX_RESULT));
    };
    let (scope, count_index) = match literal.as_bytes().first().map(u8::to_ascii_lowercase) {
        Some(b'w') => (ListScope::World, 3),
        Some(b'a') => (ListScope::Area, 3),
        Some(b'z') => (ListScope::Zone, 3),
        Some(b'm') => (ListScope::Map, 3),
        // `args = prevArgs` — the cursor rewinds onto this same token.
        _ => (ListScope::Zone, 2),
    };
    let count = rest
        .get(count_index)
        .and_then(|word| word.parse().ok())
        .unwrap_or(MAX_RESULT);
    Ok((id, scope, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn additem_parses_a_bare_entry_with_default_count() {
        // Act
        let command = parse("additem 2589");

        // Assert
        assert_eq!(
            command,
            Ok(GmCommand::AddItem {
                entry: 2589,
                count: 1
            })
        );
    }

    #[test]
    fn additem_parses_a_negative_count_as_the_remove_form() {
        // A negative trailing count is the reference's `count < 0` remove branch.
        let command = parse("additem 2589 -5");

        assert_eq!(
            command,
            Ok(GmCommand::AddItem {
                entry: 2589,
                count: -5
            })
        );
    }

    #[test]
    fn additem_parses_the_entry_out_of_a_chat_link() {
        // Act
        let command = parse("additem |cffffffff|Hitem:2589:0:0:0|h[Linen Cloth]|h|r 20");

        // Assert
        assert_eq!(
            command,
            Ok(GmCommand::AddItem {
                entry: 2589,
                count: 20
            })
        );
    }

    #[test]
    fn levelup_defaults_to_one_and_accepts_a_negative_delta() {
        assert_eq!(parse("levelup"), Ok(GmCommand::LevelUp { levels: 1 }));
        assert_eq!(parse("levelup 5"), Ok(GmCommand::LevelUp { levels: 5 }));
        // A negative delta is the reference's de-level form (signed `addlevel`).
        assert_eq!(parse("levelup -3"), Ok(GmCommand::LevelUp { levels: -3 }));
    }

    #[test]
    fn bot_parses_each_subcommand() {
        // Act / Assert
        assert_eq!(
            parse("bot self"),
            Ok(GmCommand::Bot(BotAction::SelfToggle { persist: false }))
        );
        assert_eq!(
            parse("bot self login"),
            Ok(GmCommand::Bot(BotAction::SelfToggle { persist: true }))
        );
        assert_eq!(parse("bot list"), Ok(GmCommand::Bot(BotAction::List)));
        assert_eq!(
            parse("bot add Grindbot"),
            Ok(GmCommand::Bot(BotAction::Add("Grindbot".to_owned())))
        );
        assert_eq!(
            parse("bot remove Grindbot"),
            Ok(GmCommand::Bot(BotAction::Remove("Grindbot".to_owned())))
        );
        assert_eq!(
            parse("bot init Grindbot"),
            Ok(GmCommand::Bot(BotAction::Init("Grindbot".to_owned())))
        );
        // `random` aliases the full re-roll, like `init`.
        assert_eq!(
            parse("bot random Grindbot"),
            Ok(GmCommand::Bot(BotAction::Init("Grindbot".to_owned())))
        );
        // `login`/`logout`/`rm` are upstream aliases for add/remove.
        assert_eq!(
            parse("bot login Grindbot"),
            Ok(GmCommand::Bot(BotAction::Add("Grindbot".to_owned())))
        );
        assert_eq!(
            parse("bot rm Grindbot"),
            Ok(GmCommand::Bot(BotAction::Remove("Grindbot".to_owned())))
        );
    }

    #[test]
    fn gm_parses_mode_and_unkillable_toggles() {
        // Act / Assert — bare and explicit GM mode.
        assert_eq!(parse("gm"), Ok(GmCommand::GmMode { on: None }));
        assert_eq!(parse("gm on"), Ok(GmCommand::GmMode { on: Some(true) }));
        assert_eq!(parse("gm off"), Ok(GmCommand::GmMode { on: Some(false) }));

        // `.gm unkillable` is a distinct sub-command, not a GM-mode token.
        assert_eq!(
            parse("gm unkillable"),
            Ok(GmCommand::GmUnkillable { on: None })
        );
        assert_eq!(
            parse("gm unkillable on"),
            Ok(GmCommand::GmUnkillable { on: Some(true) })
        );
        assert_eq!(
            parse("gm unkillable off"),
            Ok(GmCommand::GmUnkillable { on: Some(false) })
        );
    }

    #[test]
    fn gm_rejects_unknown_subcommands() {
        // Act / Assert — an unrecognised token is a usage error, not a silent GM-mode toggle.
        assert!(matches!(parse("gm wat"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("gm unkillable wat"),
            Err(ParseError::Usage(_))
        ));
    }

    #[test]
    fn gm_chat_parses_as_a_bare_on_off_toggle() {
        // Act / Assert — `.gm chat` reports, `on`/`off` flip the badge bit; anything else is a
        // usage error. upstream: `HandleGMChatCommand` (bare → notification, else `ExtractOnOff`).
        assert_eq!(parse("gm chat"), Ok(GmCommand::GmChat { on: None }));
        assert_eq!(
            parse("gm chat on"),
            Ok(GmCommand::GmChat { on: Some(true) })
        );
        assert_eq!(
            parse("gm chat off"),
            Ok(GmCommand::GmChat { on: Some(false) })
        );
        assert!(matches!(parse("gm chat wat"), Err(ParseError::Usage(_))));
        // gmCommandTable's `{ "chat", SEC_ADMINISTRATOR, … }` row.
        assert_eq!(
            parse("gm chat on").expect("parses").required_level(),
            security::ADMINISTRATOR
        );
    }

    #[test]
    fn gm_parses_fly_mountup_and_setview() {
        // Act / Assert — fly is a bare/on/off toggle like the other GM flags.
        assert_eq!(parse("gm fly"), Ok(GmCommand::GmFly { on: None }));
        assert_eq!(parse("gm fly on"), Ok(GmCommand::GmFly { on: Some(true) }));

        // mountup takes an explicit display id or the `target` keyword; bare, `fast` and `slow`
        // ask for a random mount.
        assert_eq!(
            parse("gm mountup 6080"),
            Ok(GmCommand::GmMountUp {
                source: GmMountSource::Display(6080),
            })
        );
        assert_eq!(
            parse("gm mountup target"),
            Ok(GmCommand::GmMountUp {
                source: GmMountSource::Target,
            })
        );
        assert_eq!(
            parse("gm mountup"),
            Ok(GmCommand::GmMountUp {
                source: GmMountSource::Random(MountSpeed::ByLevel),
            })
        );
        assert_eq!(
            parse("gm mountup fast"),
            Ok(GmCommand::GmMountUp {
                source: GmMountSource::Random(MountSpeed::Fast),
            })
        );
        assert_eq!(
            parse("gm mountup s"),
            Ok(GmCommand::GmMountUp {
                source: GmMountSource::Random(MountSpeed::Slow),
            })
        );
        // `.modify mount` reads the same literals; anything else leaves it to the level.
        assert_eq!(
            parse("modify mount"),
            Ok(GmCommand::Modify(Modify::Mount {
                speed: MountSpeed::ByLevel
            }))
        );
        assert_eq!(
            parse("modify mount slow"),
            Ok(GmCommand::Modify(Modify::Mount {
                speed: MountSpeed::Slow
            }))
        );
        assert_eq!(
            parse("modify mount 6080"),
            Ok(GmCommand::Modify(Modify::Mount {
                speed: MountSpeed::ByLevel
            }))
        );

        // setview takes no argument.
        assert_eq!(parse("gm setview"), Ok(GmCommand::GmSetView));

        // visible is a bare/on/off toggle.
        assert_eq!(parse("gm visible"), Ok(GmCommand::GmVisible { on: None }));
        assert_eq!(
            parse("gm visible off"),
            Ok(GmCommand::GmVisible { on: Some(false) })
        );
    }

    /// Every `modifyCommandTable` row that routes through `ModifyStatCommandHelper` parses to its
    /// `ModSpells` spell — including the four (`spellpower`, `spellcrit`, `meleehaste`,
    /// `rangehaste`) the port used to refuse outright. The spell ids are transcribed from
    /// `enum ModSpells` (Level3.cpp:7072-7100) and all 23 exist in the live
    /// `vanilla.spell_template` (measured 2026-08-03).
    #[test]
    fn every_modify_stat_leaf_parses_to_its_mod_spell() {
        // Arrange — the table in `modifyCommandTable` order.
        let table: [(&str, ModStat, u32); 23] = [
            ("strength", ModStat::Strength, 13372),
            ("agility", ModStat::Agility, 13365),
            ("stamina", ModStat::Stamina, 13370),
            ("intellect", ModStat::Intellect, 13366),
            ("spirit", ModStat::Spirit, 13368),
            ("armor", ModStat::Armor, 15170),
            ("holyresist", ModStat::HolyResist, 15171),
            ("fireresist", ModStat::FireResist, 15172),
            ("natureresist", ModStat::NatureResist, 15173),
            ("frostresist", ModStat::FrostResist, 15174),
            ("shadowresist", ModStat::ShadowResist, 15175),
            ("arcaneresist", ModStat::ArcaneResist, 15176),
            ("ap", ModStat::MeleeAttackPower, 15177),
            ("rangeap", ModStat::RangedAttackPower, 15178),
            ("spellpower", ModStat::SpellPower, 22747),
            ("crit", ModStat::MeleeCrit, 15179),
            ("spellcrit", ModStat::SpellCrit, 15180),
            ("meleehaste", ModStat::MeleeHaste, 15181),
            ("rangehaste", ModStat::RangedHaste, 15182),
            ("spellhaste", ModStat::SpellHaste, 15183),
            ("block", ModStat::BlockChance, 15186),
            ("dodge", ModStat::DodgeChance, 15185),
            ("parry", ModStat::ParryChance, 15184),
        ];

        // Act / Assert
        for (name, stat, spell) in table {
            assert_eq!(
                parse(&format!("modify {name} 42")),
                Ok(GmCommand::Modify(Modify::Stat { stat, amount: 42 })),
                "`.modify {name}` must resolve to {stat:?}"
            );
            assert_eq!(stat.spell(), spell, "`.modify {name}` casts spell {spell}");
            assert_eq!(
                GmCommand::Modify(Modify::Stat { stat, amount: 42 }).required_level(),
                security::ADMINISTRATOR,
                "`{name}` is SEC_ADMINISTRATOR in modifyCommandTable"
            );
        }
    }

    /// [`COMMAND_TABLE`] is what `.commands` and `.help` walk AND what [`parse`] gates every head
    /// on, so a row that no longer parses would silently drop a command out of the listing while
    /// leaving it typeable — or, worse, the other way round. (The reverse direction cannot happen:
    /// a head missing from the table returns [`ParseError::Unknown`] before the match is reached.)
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `getCommandTable` — one table, walked both by
    /// `FindCommand` and by `ShowHelpForSubCommands`.
    #[test]
    fn every_command_table_row_is_a_command_the_parser_knows() {
        // Act / Assert — a bare name either parses or reports a usage line; `Unknown` would mean
        // the row names nothing.
        for row in COMMAND_TABLE {
            assert!(
                !matches!(parse(row.name), Err(ParseError::Unknown)),
                "`.{}` is in the command table but the parser does not know it",
                row.name
            );
        }
        // The `SEC_PLAYER` rows, transcribed from `commandTable` — the set the dot-command gate
        // used to hide from every non-GM account.
        let player_rows: Vec<&str> = COMMAND_TABLE
            .iter()
            .filter(|row| row.security == security::PLAYER)
            .map(|row| row.name)
            .collect();
        assert_eq!(
            player_rows,
            vec![
                "commands", "combat", "dismount", "gm", "help", "movement", "save", "server",
                "start", "wr"
            ],
            "the SEC_PLAYER rows of `commandTable` this port implements"
        );
    }

    /// The amount is signed and `0` is legal — it is upstream's "remove the aura" arm, not a
    /// parse error. upstream: `if (!amount) { RemoveAurasDueToSpell(spellId); return true; }`
    #[test]
    fn modify_stat_takes_a_signed_amount_and_zero_is_the_undo() {
        // Act / Assert
        assert_eq!(
            parse("modify crit 0"),
            Ok(GmCommand::Modify(Modify::Stat {
                stat: ModStat::MeleeCrit,
                amount: 0,
            }))
        );
        assert_eq!(
            parse("modify ap -500"),
            Ok(GmCommand::Modify(Modify::Stat {
                stat: ModStat::MeleeAttackPower,
                amount: -500,
            }))
        );
        assert!(matches!(parse("modify crit"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("modify nosuchstat 1"),
            Err(ParseError::Unknown)
        ));
    }

    #[test]
    fn economy_commands_parse() {
        // Act / Assert
        assert_eq!(
            parse("itemmove 1 5"),
            Ok(GmCommand::ItemMove { src: 1, dst: 5 })
        );
        // `.bags` lives under testingCommandTable upstream; the bare form is not a command.
        assert_eq!(parse("testing bags"), Ok(GmCommand::Bags));
        assert_eq!(parse("bags"), Err(ParseError::Unknown));
        assert_eq!(parse("bank"), Ok(GmCommand::Bank));
        assert!(matches!(parse("itemmove 1"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn npc_parses_the_new_subcommands() {
        // Act / Assert
        assert_eq!(parse("npc follow"), Ok(GmCommand::Npc(NpcCommand::Follow)));
        assert_eq!(parse("npc tame"), Ok(GmCommand::Npc(NpcCommand::Tame)));
        assert_eq!(
            parse("npc tempspawn 299 60"),
            Ok(GmCommand::Npc(NpcCommand::TempSpawn {
                entry: 299,
                secs: 60,
            }))
        );
        assert_eq!(
            parse("npc playemote 10"),
            Ok(GmCommand::Npc(NpcCommand::PlayEmote { emote: 10 }))
        );
        assert_eq!(
            parse("npc addweapon"),
            Ok(GmCommand::Npc(NpcCommand::AddWeapon))
        );
    }

    /// The batch-5 `.npc` leaves: the two selection-only toggles and the two vendor-store editors.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `npcCommandTable` (:533-539)
    #[test]
    fn npc_parses_the_vendor_and_entry_subcommands() {
        // Act / Assert
        assert_eq!(
            parse("npc changeentry 299"),
            Ok(GmCommand::Npc(NpcCommand::ChangeEntry { entry: 299 }))
        );
        // upstream refuses entry 0 (`if (!newEntryNum) return false;`) as a usage error.
        assert!(matches!(
            parse("npc changeentry 0"),
            Err(ParseError::Usage(_))
        ));
        assert_eq!(
            parse("npc allowmove"),
            Ok(GmCommand::Npc(NpcCommand::AllowMove))
        );
    }

    /// The batch-6 `.npc` leaves: the group readout and the three-leaf formation sub-table. The
    /// switch argument is the shape id, refused above `SPAWN_GROUP_FORMATION_TYPE_COUNT - 1` by the
    /// handler (not the parser — upstream extracts it, then range-checks with a message).
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `npcFormationCommandTable`/`npcGroupCommandTable`
    /// (:508-527)
    #[test]
    fn npc_parses_the_formation_and_group_subcommands() {
        // Act / Assert
        assert_eq!(
            parse("npc group info"),
            Ok(GmCommand::Npc(NpcCommand::GroupInfo))
        );
        assert_eq!(
            parse("npc formation info"),
            Ok(GmCommand::Npc(NpcCommand::FormationInfo))
        );
        assert_eq!(
            parse("npc formation reset"),
            Ok(GmCommand::Npc(NpcCommand::FormationReset))
        );
        assert_eq!(
            parse("npc formation switch 3"),
            Ok(GmCommand::Npc(NpcCommand::FormationSwitch { shape: 3 }))
        );
        // upstream: `ExtractUInt32` failure prints the usage line and returns false.
        assert!(matches!(
            parse("npc formation switch"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("npc formation"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("npc group"), Err(ParseError::Usage(_))));
    }

    /// The batch-7 `.tele` leaves. `.tele name` takes the player as an OPTIONAL leading argument
    /// and only when it is not the last one (`ExtractOptNotLastArg`), so a single argument is the
    /// location and the target falls back to the selection.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `teleCommandTable` (:808-813) and
    /// Chat.cpp `ExtractOptNotLastArg` (:2745)
    #[test]
    fn tele_parses_add_del_and_name() {
        // Act / Assert
        assert_eq!(
            parse("tele add Ratchet"),
            Ok(GmCommand::TeleAdd {
                name: "Ratchet".to_owned(),
            })
        );
        assert_eq!(
            parse("tele del Ratchet"),
            Ok(GmCommand::TeleDel {
                name: "Ratchet".to_owned(),
            })
        );
        // One argument: the location, no player — the selection is the target.
        assert_eq!(
            parse("tele name Ratchet"),
            Ok(GmCommand::TeleName {
                player: None,
                name: "Ratchet".to_owned(),
            })
        );
        // Two: the leading one is the player, because it is not the last.
        assert_eq!(
            parse("tele name Bob Ratchet"),
            Ok(GmCommand::TeleName {
                player: Some("Bob".to_owned()),
                name: "Ratchet".to_owned(),
            })
        );
        assert!(matches!(parse("tele add"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("tele del"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("tele name"), Err(ParseError::Usage(_))));
        // `add`/`del`/`name` must not be swallowed by the bare `.tele <location>` arm.
        assert_eq!(
            parse("tele Ratchet"),
            Ok(GmCommand::Tele {
                name: "Ratchet".to_owned(),
            })
        );
    }

    /// The batch-9 `.channel` sub-table. `.channel list` takes an optional cap and an optional
    /// `static` literal, in that order, and BOTH extractors' failures are discarded upstream — so a
    /// junk first argument leaves the cap at 10 and is then simply not the `static` literal.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `channelCommandTable` (:171-176) and
    /// classic/src/game/Chat/Level1.cpp `HandleChannelListCommand` (:2179)
    #[test]
    fn channel_parses_its_two_leaves() {
        // Act / Assert
        assert_eq!(
            parse("channel list"),
            Ok(GmCommand::ChannelList {
                max: 10,
                statics: false,
            })
        );
        assert_eq!(
            parse("channel list 25"),
            Ok(GmCommand::ChannelList {
                max: 25,
                statics: false,
            })
        );
        assert_eq!(
            parse("channel list static"),
            Ok(GmCommand::ChannelList {
                max: 10,
                statics: true,
            })
        );
        assert_eq!(
            parse("channel list 25 static"),
            Ok(GmCommand::ChannelList {
                max: 25,
                statics: true,
            })
        );
        assert_eq!(
            parse("channel static Trade on"),
            Ok(GmCommand::ChannelStatic {
                name: "Trade".to_owned(),
                state: true,
            })
        );
        assert_eq!(
            parse("channel static Trade off"),
            Ok(GmCommand::ChannelStatic {
                name: "Trade".to_owned(),
                state: false,
            })
        );
        // `ExtractOnOff` accepts nothing else, and the name is mandatory.
        assert!(matches!(
            parse("channel static Trade yes"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("channel static"), Err(ParseError::Usage(_))));
        // `channelCommandTable` has no bare `""` row.
        assert!(matches!(parse("channel"), Err(ParseError::Usage(_))));
        // Both rows are SEC_MODERATOR.
        for command in [
            GmCommand::ChannelList {
                max: 10,
                statics: false,
            },
            GmCommand::ChannelStatic {
                name: String::new(),
                state: true,
            },
        ] {
            assert_eq!(command.required_level(), security::MODERATOR);
        }
    }

    /// The batch-10 `.instance` sub-table, and in particular `unbind`'s deliberately odd argument.
    ///
    /// `strncmp(args, "all", strlen(args)) != 0` compares only as many characters as the ARGUMENT
    /// is long, so every non-empty prefix of `all` — `a`, `al`, `all` — means "all maps". Anything
    /// longer can never match, because the comparison runs past `"all"`'s terminating NUL. What is
    /// left must start with a digit (`isNumeric(args[0])`) or the handler returns false, and the map
    /// id is `atoi`, which consumes the leading digit run and stops.
    ///
    /// The `a b` case is the one a first-word-only parse gets wrong: `args` is the whole
    /// untokenised remainder, so `strlen` is 3 and `"a b"` is NOT a prefix of `"all"`.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `instanceCommandTable` (:360-366) and
    /// classic/src/game/Chat/Level3.cpp `HandleInstanceUnbindCommand` (:6068)
    /// The `.link` family parses its five leaves and their argument shapes, and its tier is
    /// `SEC_ADMINISTRATOR` on every one.
    ///
    /// `toggle` is the odd one: its third argument is upstream's `uint32 toggle; // 0 add flags,
    /// 1 remove flags`, so a NON-ZERO value removes. Getting that backwards would silently invert
    /// every use of the command, which is why it is asserted both ways round.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `linkCommandTable` (:384-391) +
    /// classic/src/game/Chat/Level3.cpp `HandleLinkToggleCommand` (:6906)
    #[test]
    fn link_parses_its_five_leaves_and_toggles_odd_argument() {
        assert_eq!(
            parse("link add 42 3"),
            Ok(GmCommand::Link(LinkCommand::Add {
                master: 42,
                flags: 3
            }))
        );
        assert_eq!(
            parse("link remove 42"),
            Ok(GmCommand::Link(LinkCommand::Remove { master: 42 }))
        );
        assert_eq!(
            parse("link edit 42 0"),
            Ok(GmCommand::Link(LinkCommand::Edit {
                master: 42,
                flags: 0
            }))
        );
        assert_eq!(
            parse("link check 42"),
            Ok(GmCommand::Link(LinkCommand::Check { master: 42 }))
        );
        // `remove = 0` ADDS the flag; anything else removes it.
        assert_eq!(
            parse("link toggle 42 8 0"),
            Ok(GmCommand::Link(LinkCommand::Toggle {
                master: 42,
                flags: 8,
                remove: 0
            }))
        );
        assert_eq!(
            parse("link toggle 42 8 1"),
            Ok(GmCommand::Link(LinkCommand::Toggle {
                master: 42,
                flags: 8,
                remove: 1
            }))
        );

        // No bare `""` row upstream, and each leaf demands its arguments.
        for line in ["link", "link add 42", "link toggle 42 8", "link bogus 1"] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` must be a usage miss"
            );
        }

        // Every leaf is SEC_ADMINISTRATOR (Chat.cpp:386-390).
        for line in [
            "link add 1 1",
            "link remove 1",
            "link edit 1 1",
            "link toggle 1 1 1",
            "link check 1",
        ] {
            assert_eq!(
                parse(line).expect("parses").required_level(),
                security::ADMINISTRATOR,
                "`{line}` is administrator-only"
            );
        }
    }

    #[test]
    fn instance_parses_its_four_leaves_and_unbinds_odd_argument() {
        // Act / Assert — the three argument-free leaves.
        assert_eq!(
            parse("instance listbinds"),
            Ok(GmCommand::Instance(InstanceCommand::ListBinds))
        );
        assert_eq!(
            parse("instance stats"),
            Ok(GmCommand::Instance(InstanceCommand::Stats))
        );
        assert_eq!(
            parse("instance savedata"),
            Ok(GmCommand::Instance(InstanceCommand::SaveData))
        );

        // Every non-empty prefix of "all" is the all-maps form.
        for line in [
            "instance unbind a",
            "instance unbind al",
            "instance unbind all",
        ] {
            assert_eq!(
                parse(line),
                Ok(GmCommand::Instance(InstanceCommand::Unbind { map: None })),
                "`{line}` must be the all-maps form"
            );
        }
        // A map id, and `atoi`'s leading-digit-run behaviour.
        assert_eq!(
            parse("instance unbind 33"),
            Ok(GmCommand::Instance(InstanceCommand::Unbind {
                map: Some(33)
            }))
        );
        assert_eq!(
            parse("instance unbind 33junk"),
            Ok(GmCommand::Instance(InstanceCommand::Unbind {
                map: Some(33)
            }))
        );
        // Map 0 is a real `atoi` result, not a "no argument" sentinel.
        assert_eq!(
            parse("instance unbind 0"),
            Ok(GmCommand::Instance(InstanceCommand::Unbind {
                map: Some(0)
            }))
        );
        // Longer than "all" can never match the prefix test, and does not start with a digit.
        assert!(matches!(
            parse("instance unbind ally"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("instance unbind allx"),
            Err(ParseError::Usage(_))
        ));
        // The joined-remainder case: `strlen("a b") == 3`, so this is NOT "all".
        assert!(matches!(
            parse("instance unbind a b"),
            Err(ParseError::Usage(_))
        ));
        // `if (!*args) return false;`
        assert!(matches!(
            parse("instance unbind"),
            Err(ParseError::Usage(_))
        ));
        // `instanceCommandTable` has no bare `""` row.
        assert!(matches!(parse("instance"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("instance nosuchleaf"),
            Err(ParseError::Usage(_))
        ));

        // All four rows are SEC_ADMINISTRATOR (Chat.cpp:362-365).
        for leaf in [
            InstanceCommand::ListBinds,
            InstanceCommand::Unbind { map: None },
            InstanceCommand::Stats,
            InstanceCommand::SaveData,
        ] {
            assert_eq!(
                GmCommand::Instance(leaf).required_level(),
                security::ADMINISTRATOR
            );
        }
    }

    /// The three `.worldstate wareffort` leaves, whose refusal shapes are the family's oddest.
    ///
    /// `phase` is the standout: a missing or malformed argument is not an error at all —
    /// `if (!ExtractUInt32(&args, param))` prints the AQ readout and returns true, which is the
    /// same thing `show` does. `counter` prints one of two custom messages and also returns true,
    /// so neither is a usage line or a sub-command list.
    ///
    /// `ExtractUInt32` runs `strtoul` and then rejects anything above `uint32` max, so a negative
    /// wraps to ~2^64 on a 64-bit host and fails — `phase -1` is a bad argument, not a huge one.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `warEffortTable` (:843-849)
    #[test]
    fn worldstate_wareffort_answers_a_bad_argument_with_a_readout_or_its_own_message() {
        use WorldStateCommand as W;

        // Act / Assert — `show` ignores its arguments entirely.
        assert_eq!(
            parse("worldstate wareffort show"),
            Ok(GmCommand::WorldState(W::WarEffortShow))
        );

        // `phase`: a good argument transitions, everything else prints the readout.
        assert_eq!(
            parse("worldstate wareffort phase 4"),
            Ok(GmCommand::WorldState(W::WarEffortPhase { phase: Some(4) }))
        );
        // Deliberately unvalidated upstream — `HandleWarEffortPhaseTransition(param)` takes it raw.
        assert_eq!(
            parse("worldstate wareffort phase 99"),
            Ok(GmCommand::WorldState(W::WarEffortPhase { phase: Some(99) }))
        );
        for line in [
            "worldstate wareffort phase",
            "worldstate wareffort phase abc",
            "worldstate wareffort phase -1",
        ] {
            assert_eq!(
                parse(line),
                Ok(GmCommand::WorldState(W::WarEffortPhase { phase: None })),
                "`{line}` prints the AQ readout; it is not a usage refusal"
            );
        }

        // `counter`: index < RESOURCE_MAX, then a value, each with its own message.
        assert_eq!(
            parse("worldstate wareffort counter 29 500"),
            Ok(GmCommand::WorldState(W::WarEffortCounter {
                index: 29,
                value: 500
            }))
        );
        for line in [
            "worldstate wareffort counter",
            "worldstate wareffort counter 30 1",
            "worldstate wareffort counter abc 1",
            "worldstate wareffort counter -1 1",
        ] {
            assert_eq!(
                parse(line),
                Err(ParseError::Usage("Enter valid index for counter.")),
                "`{line}` must answer the index message"
            );
        }
        assert_eq!(
            parse("worldstate wareffort counter 0"),
            Err(ParseError::Usage("Enter valid value for counter."))
        );

        // `warEffortTable` has no bare `""` row.
        for line in ["worldstate wareffort", "worldstate wareffort nosuchleaf"] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` is a sub-command miss"
            );
        }
        for leaf in [
            W::WarEffortShow,
            W::WarEffortPhase { phase: None },
            W::WarEffortCounter { index: 0, value: 0 },
        ] {
            assert_eq!(
                GmCommand::WorldState(leaf).required_level(),
                security::ADMINISTRATOR
            );
        }
    }

    /// The `.worldstate scourgeinvasion` leaves plus the two per-map variable leaves.
    ///
    /// `state` is bounded by `SI_STATE_MAX`; `battleswon` and `startzone` are `ExtractInt32` and
    /// take negatives as written, and `startzone` is NOT range-checked despite what its message
    /// says; `set` is the one leaf of the whole family that returns false, i.e. answers the
    /// generic syntax refusal rather than a custom message.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `scourgeInvasionTable` (:851-858) /
    /// `worldStateTable` (:860-867)
    #[test]
    fn worldstate_scourgeinvasion_and_the_variable_leaves_parse_signed_arguments() {
        use WorldStateCommand as W;

        // Act / Assert — the argument-free leaves.
        assert_eq!(
            parse("worldstate scourgeinvasion show"),
            Ok(GmCommand::WorldState(W::ScourgeInvasionShow))
        );
        assert_eq!(
            parse("worldstate variables"),
            Ok(GmCommand::WorldState(W::Variables))
        );

        // `state`: value < SI_STATE_MAX (3).
        for (line, value) in [
            ("worldstate scourgeinvasion state 0", 0),
            ("worldstate scourgeinvasion state 1", 1),
            ("worldstate scourgeinvasion state 2", 2),
        ] {
            assert_eq!(
                parse(line),
                Ok(GmCommand::WorldState(W::ScourgeInvasionState { value }))
            );
        }
        for line in [
            "worldstate scourgeinvasion state",
            "worldstate scourgeinvasion state 3",
        ] {
            assert_eq!(
                parse(line),
                Err(ParseError::Usage("Enter valid value for state.")),
                "`{line}` must answer the state message"
            );
        }

        // `battleswon` / `startzone`: signed, and `startzone` is NOT range checked — the message
        // says "(0-7)" but `StartZoneEvent`'s switch has `default:` on the Azshara case.
        assert_eq!(
            parse("worldstate scourgeinvasion battleswon -5"),
            Ok(GmCommand::WorldState(W::ScourgeInvasionBattlesWon {
                count: -5
            }))
        );
        assert_eq!(
            parse("worldstate scourgeinvasion battleswon"),
            Err(ParseError::Usage("Enter valid count for battles won."))
        );
        assert_eq!(
            parse("worldstate scourgeinvasion startzone 99"),
            Ok(GmCommand::WorldState(W::ScourgeInvasionStartZone {
                zone: 99
            }))
        );
        assert_eq!(
            parse("worldstate scourgeinvasion startzone -3"),
            Ok(GmCommand::WorldState(W::ScourgeInvasionStartZone {
                zone: -3
            }))
        );
        assert_eq!(
            parse("worldstate scourgeinvasion startzone"),
            Err(ParseError::Usage("Enter valid SIZoneId (0-7)."))
        );

        // `set`: two `ExtractInt32` arguments, and the one leaf that returns false.
        assert_eq!(
            parse("worldstate set -330001 -7"),
            Ok(GmCommand::WorldState(W::Set {
                id: -330_001,
                value: -7
            }))
        );
        for line in ["worldstate set", "worldstate set 5", "worldstate set 5 x"] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` is the syntax refusal"
            );
        }

        // Neither `worldStateTable` nor `scourgeInvasionTable` carries a bare `""` row.
        for line in [
            "worldstate",
            "worldstate nosuchleaf",
            "worldstate scourgeinvasion",
            "worldstate scourgeinvasion nosuchleaf",
        ] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` is a sub-command miss"
            );
        }

        // Every row of the two tables is SEC_ADMINISTRATOR.
        for leaf in [
            W::ScourgeInvasionShow,
            W::ScourgeInvasionState { value: 0 },
            W::ScourgeInvasionBattlesWon { count: 0 },
            W::ScourgeInvasionStartZone { zone: 0 },
            W::Variables,
            W::Set { id: 0, value: 0 },
        ] {
            assert_eq!(
                GmCommand::WorldState(leaf).required_level(),
                security::ADMINISTRATOR
            );
        }
    }

    /// `.auction item`'s argument grammar, including the two shapes that are easy to get backwards.
    ///
    /// The house and duration words are matched with `strncmp(arg, lit, strlen(arg)) == 0`, so a
    /// prefix names the literal — the same idiom `.instance unbind all` uses — while a word LONGER
    /// than the literal can never match, because the comparison runs past its terminating NUL.
    ///
    /// The one that bites: the buyout is `ExtractOptUInt32(&args, buyout, 0)`, and
    /// `ExtractOptUInt32` defaults ONLY when nothing is left to read. A duration word sitting where
    /// the buyout would be is therefore fed to `ExtractUInt32`, which fails on it, and the whole
    /// command is a usage refusal. `.auction item alliance 2589 100 short` does not make a two-hour
    /// auction; it makes an error.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand` (:4004) /
    /// classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractOptUInt32` (:2306)
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table-driven case per upstream parse branch"
    )]
    fn auction_item_prefix_matches_its_literals_and_needs_a_buyout_before_a_duration() {
        /// `4 * MIN_AUCTION_TIME`, the default when no duration word is given.
        const VERYLONG: u32 = 4 * 2 * 3600;

        // Act / Assert — the minimal form: one unit, no buyout, the default duration.
        assert_eq!(
            parse("auction item alliance 2589 100"),
            Ok(GmCommand::Auction(AuctionCommand::Item {
                house: AuctionHouseArg::Alliance,
                entry: 2589,
                count: 1,
                price: 100,
                buyout: 0,
                etime_secs: VERYLONG,
            }))
        );

        // Every prefix of every house literal names it, and only the three literals are accepted.
        for (word, house) in [
            ("a", AuctionHouseArg::Alliance),
            ("alliance", AuctionHouseArg::Alliance),
            ("h", AuctionHouseArg::Horde),
            ("hord", AuctionHouseArg::Horde),
            ("g", AuctionHouseArg::Goblin),
            ("goblin", AuctionHouseArg::Goblin),
        ] {
            assert_eq!(
                parse(&format!("auction item {word} 2589 100")),
                Ok(GmCommand::Auction(AuctionCommand::Item {
                    house,
                    entry: 2589,
                    count: 1,
                    price: 100,
                    buyout: 0,
                    etime_secs: VERYLONG,
                })),
                "`{word}` must name the {house:?} house"
            );
        }
        for word in ["alliances", "x", "orde", "neutral"] {
            assert!(
                matches!(
                    parse(&format!("auction item {word} 2589 100")),
                    Err(ParseError::Usage(_))
                ),
                "`{word}` is not a prefix of any house literal"
            );
        }

        // The three durations, each reachable only once a buyout has been given.
        for (word, secs) in [
            ("s", 2 * 3600),
            ("short", 2 * 3600),
            ("l", 4 * 3600),
            ("long", 4 * 3600),
            ("v", VERYLONG),
            ("verylong", VERYLONG),
        ] {
            assert_eq!(
                parse(&format!("auction item a 2589 100 200 {word}")),
                Ok(GmCommand::Auction(AuctionCommand::Item {
                    house: AuctionHouseArg::Alliance,
                    entry: 2589,
                    count: 1,
                    price: 100,
                    buyout: 200,
                    etime_secs: secs,
                })),
                "`{word}` must name a {secs}s auction"
            );
        }
        // A duration in the buyout's place is `ExtractUInt32` failing, not a defaulted buyout.
        for line in [
            "auction item alliance 2589 100 short",
            "auction item alliance 2589 100 verylong",
        ] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` must be a usage refusal: the duration cannot stand in for the buyout"
            );
        }
        // A word that is no duration at all fails the same way.
        assert!(matches!(
            parse("auction item a 2589 100 200 forever"),
            Err(ParseError::Usage(_))
        ));
        // Anything AFTER the duration is never read, so trailing junk is accepted.
        assert_eq!(
            parse("auction item a 2589 100 200 short junk"),
            Ok(GmCommand::Auction(AuctionCommand::Item {
                house: AuctionHouseArg::Alliance,
                entry: 2589,
                count: 1,
                price: 100,
                buyout: 200,
                etime_secs: 2 * 3600,
            }))
        );

        // Every row of `auctionCommandTable` is SEC_ADMINISTRATOR, and the head row must be in the
        // table or `parse` refuses the name outright.
        assert_eq!(
            GmCommand::Auction(AuctionCommand::Item {
                house: AuctionHouseArg::Goblin,
                entry: 1,
                count: 1,
                price: 1,
                buyout: 0,
                etime_secs: VERYLONG,
            })
            .required_level(),
            security::ADMINISTRATOR
        );
        assert_eq!(
            command_row("auction").map(|row| (row.security, row.has_subcommands)),
            Some((security::ADMINISTRATOR, true))
        );
    }

    /// The four mode leaves, including the one whose upstream name is the empty string.
    ///
    /// `auctionCommandTable` carries `{ "", SEC_ADMINISTRATOR, false, &HandleAuctionCommand, … }`
    /// (`Chat.cpp:112`) — a real leaf reached by a bare `.auction`, easy to read past as padding.
    /// The sub-table dispatch is prefix-matched like every other, so `a`/`h`/`g` reach the three
    /// named handlers.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `auctionCommandTable` (:106-114)
    #[test]
    fn auction_mode_leaves_include_the_empty_named_row_and_prefix_match() {
        assert_eq!(
            parse("auction"),
            Ok(GmCommand::Auction(AuctionCommand::Own)),
            "the bare form is upstream's \"\"-named row, not a usage error"
        );
        assert_eq!(
            parse("auction alliance"),
            Ok(GmCommand::Auction(AuctionCommand::Alliance))
        );
        assert_eq!(
            parse("auction horde"),
            Ok(GmCommand::Auction(AuctionCommand::Horde))
        );
        assert_eq!(
            parse("auction goblin"),
            Ok(GmCommand::Auction(AuctionCommand::Goblin))
        );
        // Prefix matching, as `strncmp(arg, lit, strlen(arg))` gives.
        assert_eq!(
            parse("auction a"),
            Ok(GmCommand::Auction(AuctionCommand::Alliance))
        );
        assert_eq!(
            parse("auction gob"),
            Ok(GmCommand::Auction(AuctionCommand::Goblin))
        );
        // A word longer than the literal runs past its NUL and cannot match.
        assert!(matches!(
            parse("auction alliances"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("auction zzz"), Err(ParseError::Usage(_))));
        // All four are SEC_ADMINISTRATOR like the rest of the table.
        for line in [
            "auction",
            "auction alliance",
            "auction horde",
            "auction goblin",
        ] {
            assert_eq!(
                parse(line).expect("parses").required_level(),
                security::ADMINISTRATOR,
                "{line}"
            );
        }
    }

    /// `.auction item`'s `item[:count]` word, read by a two-step `sscanf` (`"%u:%u"`, then `"%u"`).
    ///
    /// `sscanf` stops at the first character it cannot consume instead of failing, so a trailing
    /// tail is silently dropped: `2589abc` is item 2589, and `2589:abc` is item 2589 at count 1
    /// because the second conversion never happens and `item_count` keeps its initial 1. Only a
    /// word with no leading digit at all makes both calls fail, which is the `return false`.
    ///
    /// The count is NOT validated here — `0` parses fine and is refused by the handler's
    /// `item_count < 1` gate with `LANG_COMMAND_INVALID_ITEM_COUNT`, which is a different message
    /// from the usage line.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand`
    /// (:4026-4030)
    #[test]
    fn auction_item_reads_its_item_word_the_way_sscanf_does() {
        /// The `(entry, count)` `.auction item a <word> 100` parses to.
        fn item_ref(word: &str) -> Option<(u32, u32)> {
            match parse(&format!("auction item a {word} 100")) {
                Ok(GmCommand::Auction(AuctionCommand::Item { entry, count, .. })) => {
                    Some((entry, count))
                }
                _ => None,
            }
        }

        // Act / Assert
        assert_eq!(item_ref("2589"), Some((2589, 1)));
        assert_eq!(item_ref("2589:5"), Some((2589, 5)));
        // `"%u:%u"` matched two conversions and simply stopped; the third field is never read.
        assert_eq!(item_ref("2589:5:9"), Some((2589, 5)));
        // `"%u:%u"` returned 1, so the retry `"%u"` takes the leading run and count stays 1.
        assert_eq!(item_ref("2589abc"), Some((2589, 1)));
        assert_eq!(item_ref("2589:abc"), Some((2589, 1)));
        assert_eq!(item_ref("2589:"), Some((2589, 1)));
        // A count of 0 parses; the handler is what refuses it.
        assert_eq!(item_ref("2589:0"), Some((2589, 0)));
        // Item id 0 likewise parses; the handler answers LANG_COMMAND_ITEMIDINVALID.
        assert_eq!(item_ref("0"), Some((0, 1)));
        // No leading digit ⇒ both `sscanf` calls fail ⇒ usage.
        for word in ["abc", ":5", "-5"] {
            assert_eq!(item_ref(word), None, "`{word}` has no leading %u to read");
        }
        // A missing item word or a missing/non-numeric price is the same refusal.
        for line in [
            "auction item a",
            "auction item a 2589",
            "auction item a 2589 abc",
            "auction item",
            // NOT `"auction"`: a bare `.auction` is upstream's `""`-named row
            // (`HandleAuctionCommand`), not a usage error. It was listed here while only the `item`
            // leaf existed, which made this test pin the gap beside it.
        ] {
            assert!(
                matches!(parse(line), Err(ParseError::Usage(_))),
                "`{line}` must be a usage refusal"
            );
        }
    }

    /// The batch-8 `.trigger` sub-table. `active` and `near` are matched before the table's own
    /// `""` row, so the bare form is either an explicit id or "the nearest trigger on this map".
    /// `near`'s distance is `atof`, which yields `0.0` — not an error — for a non-numeric tail.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `triggerCommandTable` (:818-824)
    #[test]
    fn trigger_parses_the_bare_active_and_near_forms() {
        // Act / Assert
        assert_eq!(parse("trigger"), Ok(GmCommand::Trigger { id: None }));
        assert_eq!(parse("trigger 45"), Ok(GmCommand::Trigger { id: Some(45) }));
        assert_eq!(parse("trigger active"), Ok(GmCommand::TriggerActive));
        // `HandleTriggerNearCommand`: `float distance = (!*args) ? 10.0f : (float)atof(args);`
        assert_eq!(
            parse("trigger near"),
            Ok(GmCommand::TriggerNear { distance: 10.0 })
        );
        assert_eq!(
            parse("trigger near 25.5"),
            Ok(GmCommand::TriggerNear { distance: 25.5 })
        );
        assert_eq!(
            parse("trigger near junk"),
            Ok(GmCommand::TriggerNear { distance: 0.0 })
        );
        // `ExtractUint32KeyFromLink` refuses a non-numeric argument, and `!atId` refuses zero.
        assert!(matches!(parse("trigger junk"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("trigger 0"), Err(ParseError::Usage(_))));
        // The whole sub-table is SEC_GAMEMASTER.
        for command in [
            GmCommand::Trigger { id: None },
            GmCommand::TriggerActive,
            GmCommand::TriggerNear { distance: 10.0 },
        ] {
            assert_eq!(command.required_level(), security::GAMEMASTER);
        }
    }

    /// The batch-8 `.list` sub-table. `.list creature`/`object` share one argument shape: an
    /// OPTIONAL scope literal matched on its first letter, then an optional count — and when the
    /// literal is neither `w`/`a`/`z`/`m` upstream rewinds the cursor and re-reads that same token
    /// as the count, defaulting the scope to ZONE. A token that is neither a scope nor a number
    /// leaves the count at `MaxResult` because `ExtractOptUInt32`'s return value is discarded.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand` (:2186-2214) and
    /// classic/src/game/Chat/Chat.cpp `listCommandTable` (:394-403)
    #[test]
    fn list_parses_its_six_leaves_with_upstream_argument_shapes() {
        // Act / Assert — no literal at all: world scope, MaxResult rows.
        assert_eq!(
            parse("list creature 100"),
            Ok(GmCommand::List(ListCommand::Creature {
                id: 100,
                scope: ListScope::World,
                count: 200,
            }))
        );
        // The four scope literals, matched on the first letter only.
        for (literal, scope) in [
            ("world", ListScope::World),
            ("a", ListScope::Area),
            ("zone", ListScope::Zone),
            ("m", ListScope::Map),
        ] {
            assert_eq!(
                parse(&format!("list creature 100 {literal} 7")),
                Ok(GmCommand::List(ListCommand::Creature {
                    id: 100,
                    scope,
                    count: 7,
                }))
            );
        }
        // A bare number rewinds: zone scope, that number as the count.
        assert_eq!(
            parse("list object 1000 12"),
            Ok(GmCommand::List(ListCommand::Object {
                id: 1000,
                scope: ListScope::Zone,
                count: 12,
            }))
        );
        // Neither scope nor number: zone scope, count untouched at MaxResult.
        assert_eq!(
            parse("list object 1000 junk"),
            Ok(GmCommand::List(ListCommand::Object {
                id: 1000,
                scope: ListScope::Zone,
                count: 200,
            }))
        );
        // `.list item` has no scope at all and defaults to 10, not 200.
        assert_eq!(
            parse("list item 2589"),
            Ok(GmCommand::List(ListCommand::Item {
                id: 2589,
                count: 10,
            }))
        );
        assert_eq!(
            parse("list item 2589 3"),
            Ok(GmCommand::List(ListCommand::Item { id: 2589, count: 3 }))
        );
        assert_eq!(
            parse("list areatriggers"),
            Ok(GmCommand::List(ListCommand::AreaTriggers))
        );
        assert_eq!(
            parse("list auras"),
            Ok(GmCommand::List(ListCommand::Auras { aura_type: 0 }))
        );
        assert_eq!(
            parse("list auras 26"),
            Ok(GmCommand::List(ListCommand::Auras { aura_type: 26 }))
        );
        // A non-numeric filter lists every aura rather than reading upstream's uninitialised id —
        // `UPSTREAM_BUGS.md` (`.list auras` with a non-numeric filter reads an uninitialised id).
        assert_eq!(
            parse("list auras junk"),
            Ok(GmCommand::List(ListCommand::Auras { aura_type: 0 }))
        );
        assert_eq!(
            parse("list talents"),
            Ok(GmCommand::List(ListCommand::Talents))
        );
        // The id is mandatory for the three keyed leaves and zero is refused.
        assert!(matches!(parse("list creature"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("list object 0"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("list item"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("list nosuchleaf"),
            Err(ParseError::Usage(_))
        ));
        // Every row of `listCommandTable` is SEC_ADMINISTRATOR.
        for command in [
            ListCommand::Creature {
                id: 1,
                scope: ListScope::World,
                count: 1,
            },
            ListCommand::Object {
                id: 1,
                scope: ListScope::World,
                count: 1,
            },
            ListCommand::Item { id: 1, count: 1 },
            ListCommand::AreaTriggers,
            ListCommand::Auras { aura_type: 0 },
            ListCommand::Talents,
        ] {
            assert_eq!(
                GmCommand::List(command).required_level(),
                security::ADMINISTRATOR
            );
        }
    }

    #[test]
    fn learn_parses_bulk_and_single_forms() {
        // Act / Assert — the all_* keywords route to LearnAll, a bare id to Learn.
        assert_eq!(parse("learn all_gm"), Ok(GmCommand::LearnAll(LearnAll::Gm)));
        assert_eq!(
            parse("learn all_lang"),
            Ok(GmCommand::LearnAll(LearnAll::Languages))
        );
        assert_eq!(
            parse("learn all_mytalents"),
            Ok(GmCommand::LearnAll(LearnAll::MyTalents))
        );
        assert_eq!(
            parse("learn all_myspells"),
            Ok(GmCommand::LearnAll(LearnAll::MySpells))
        );
        assert_eq!(
            parse("learn all_myclass"),
            Ok(GmCommand::LearnAll(LearnAll::MyClass))
        );
        assert_eq!(
            parse("learn all_default"),
            Ok(GmCommand::LearnAll(LearnAll::Default))
        );
        assert_eq!(
            parse("learn all_crafts"),
            Ok(GmCommand::LearnAll(LearnAll::Crafts))
        );
        // all_recipes carries a multi-word profession name; a bare form is a usage error.
        assert_eq!(
            parse("learn all_recipes enchanting"),
            Ok(GmCommand::LearnAll(LearnAll::Recipes {
                skill: "enchanting".to_owned(),
            }))
        );
        assert!(matches!(
            parse("learn all_recipes"),
            Err(ParseError::Usage(_))
        ));
        assert_eq!(parse("learn 133"), Ok(GmCommand::Learn { spell: 133 }));
    }

    #[test]
    fn grave_commands_parse() {
        // Act / Assert
        assert_eq!(
            parse("linkgrave 10"),
            Ok(GmCommand::LinkGrave {
                loc_id: 10,
                faction: 0,
            })
        );
        assert_eq!(
            parse("linkgrave 10 horde"),
            Ok(GmCommand::LinkGrave {
                loc_id: 10,
                faction: 67,
            })
        );
        assert_eq!(parse("neargrave"), Ok(GmCommand::NearGrave));
        assert!(matches!(
            parse("linkgrave 10 dwarf"),
            Err(ParseError::Usage(_))
        ));
    }

    #[test]
    fn gobject_move_and_turn_parse() {
        // Act / Assert — move with and without coords, turn with and without orientation.
        assert_eq!(
            parse("gobject move 42"),
            Ok(GmCommand::Gobject(GobjectCommand::Move {
                guid: 42,
                pos: None,
            }))
        );
        assert_eq!(
            parse("gobject move 42 1.5 2.5 3.5"),
            Ok(GmCommand::Gobject(GobjectCommand::Move {
                guid: 42,
                pos: Some((1.5, 2.5, 3.5)),
            }))
        );
        assert_eq!(
            parse("gobject turn 42 1.5"),
            Ok(GmCommand::Gobject(GobjectCommand::Turn {
                guid: 42,
                orientation: Some(1.5),
            }))
        );
    }

    #[test]
    fn moderation_commands_parse() {
        // Act / Assert
        assert_eq!(
            parse("kick Grindbot"),
            Ok(GmCommand::Kick {
                name: "Grindbot".to_owned(),
            })
        );
        assert_eq!(
            parse("notify server restarting soon"),
            Ok(GmCommand::Notify {
                text: "server restarting soon".to_owned(),
            })
        );
        assert_eq!(parse("whispers off"), Ok(GmCommand::Whispers { on: false }));
        assert_eq!(
            parse("wr on"),
            Ok(GmCommand::WhisperRestriction { on: true })
        );
        assert_eq!(
            parse("mute Grindbot 30"),
            Ok(GmCommand::Mute {
                name: "Grindbot".to_owned(),
                minutes: 30,
            })
        );
        assert_eq!(
            parse("unmute Grindbot"),
            Ok(GmCommand::Unmute {
                name: "Grindbot".to_owned(),
            })
        );
        assert!(matches!(parse("notify"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("wr"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("mute Grindbot"), Err(ParseError::Usage(_))));
    }

    /// `.server info` and `.server motd` are `SEC_PLAYER` rows of `serverCommandTable`, unlike the
    /// administration leaves beside them — so every character may type them, and the head row is
    /// `SEC_PLAYER` too. The administration leaves must stay unparsed rather than fall through to
    /// a player-tier handler.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `serverCommandTable` (`{ "info", SEC_PLAYER }` at
    /// :797, `{ "motd", SEC_PLAYER }` at :799, `{ "shutdown", SEC_ADMINISTRATOR }` at :801) and
    /// `commandTable`'s `{ "server", SEC_PLAYER, true, nullptr, "", serverCommandTable }` (:946)
    #[test]
    fn the_two_player_facing_server_leaves_parse_at_the_player_tier() {
        // Act / Assert
        assert_eq!(
            parse("server info"),
            Ok(GmCommand::Server(ServerCommand::Info))
        );
        assert_eq!(
            parse("server motd"),
            Ok(GmCommand::Server(ServerCommand::Motd))
        );
        assert_eq!(
            GmCommand::Server(ServerCommand::Info).required_level(),
            security::PLAYER
        );
        assert_eq!(
            GmCommand::Server(ServerCommand::Motd).required_level(),
            security::PLAYER
        );
        // The head row carries the same tier as upstream's `commandTable` entry.
        assert_eq!(
            COMMAND_TABLE
                .iter()
                .find(|row| row.name == "server")
                .map(|row| (row.security, row.has_subcommands)),
            Some((security::PLAYER, true))
        );
        // The administration leaves are out of scope and must not parse.
        for admin in [
            "server shutdown 60",
            "server restart 60",
            "server plimit 10",
        ] {
            assert!(
                matches!(parse(admin), Err(ParseError::Usage(_))),
                "`.{admin}` is administration and stays unported"
            );
        }
    }

    #[test]
    fn wr_is_a_player_tier_command() {
        // Act / Assert — .wr is self-only, the lowest tier.
        assert_eq!(
            GmCommand::WhisperRestriction { on: true }.required_level(),
            security::PLAYER
        );
    }

    #[test]
    fn bg_parses_start_and_stop() {
        // Act / Assert
        assert_eq!(parse("bg start"), Ok(GmCommand::Bg(BgCommand::Start)));
        assert_eq!(parse("bg stop"), Ok(GmCommand::Bg(BgCommand::Stop)));
        assert!(matches!(parse("bg wat"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn waterwalk_parses_on_and_off() {
        // Act / Assert
        assert_eq!(parse("waterwalk on"), Ok(GmCommand::WaterWalk { on: true }));
        assert_eq!(
            parse("waterwalk off"),
            Ok(GmCommand::WaterWalk { on: false })
        );
        assert!(matches!(parse("waterwalk"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn honor_parses_its_subcommands() {
        // Act / Assert
        assert_eq!(
            parse("honor show"),
            Ok(GmCommand::Honor(HonorCommand::Show))
        );
        assert_eq!(
            parse("honor addkill"),
            Ok(GmCommand::Honor(HonorCommand::AddKill))
        );
        assert_eq!(
            parse("honor update"),
            Ok(GmCommand::Honor(HonorCommand::Update))
        );
        assert!(matches!(parse("honor wat"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn go_parses_the_dbc_and_computed_variants() {
        // Act / Assert
        assert_eq!(
            parse("go taxinode 42"),
            Ok(GmCommand::GoTaxinode { node: 42 })
        );
        assert_eq!(parse("go trigger 12"), Ok(GmCommand::GoTrigger { id: 12 }));
        assert_eq!(
            parse("go grid 32 32"),
            Ok(GmCommand::GoGrid { gx: 32.0, gy: 32.0 })
        );
        assert_eq!(
            parse("go warp z 5"),
            Ok(GmCommand::GoWarp {
                axis: WarpAxis::Z,
                value: 5.0,
            })
        );
        assert!(matches!(parse("go warp q 5"), Err(ParseError::Usage(_))));
        // `.cometome` is a movementCommandTable row upstream, not a top-level command.
        assert_eq!(parse("movement cometome"), Ok(GmCommand::ComeToMe));
        assert_eq!(parse("cometome"), Err(ParseError::Unknown));
        assert_eq!(parse("recall"), Ok(GmCommand::Recall));
    }

    /// The `.go` raw-coordinate flavours differ in shape, and the port used to collapse them:
    /// `xyz` REQUIRES z and takes an optional MAP id fourth, `xy` takes no z at all, and the bare
    /// `.go <x> <y> <z> [mapid]` row is `xyz`'s twin. So `.go xy 100 200 5` means "map 5", not
    /// "z = 5". upstream: classic/src/game/Chat/Level1.cpp `HandleGoXYZCommand`/`HandleGoXYCommand`
    /// /`HandleGoCommand`
    #[test]
    fn go_raw_coordinates_keep_the_reference_argument_shapes() {
        // Act / Assert — xyz needs three coordinates; the fourth word is a map id.
        assert_eq!(
            parse("go xyz 100 200 300"),
            Ok(GmCommand::GoXyz {
                x: 100.0,
                y: 200.0,
                z: 300.0,
                map: None,
            })
        );
        assert_eq!(
            parse("go xyz 100 200 300 1"),
            Ok(GmCommand::GoXyz {
                x: 100.0,
                y: 200.0,
                z: 300.0,
                map: Some(1),
            })
        );
        // A missing z is a usage error, not a ground-snap request.
        assert!(matches!(parse("go xyz 100 200"), Err(ParseError::Usage(_))));

        // xy takes no z; its third word is the map id.
        assert_eq!(
            parse("go xy 100 200"),
            Ok(GmCommand::GoXy {
                x: 100.0,
                y: 200.0,
                map: None,
            })
        );
        assert_eq!(
            parse("go xy 100 200 5"),
            Ok(GmCommand::GoXy {
                x: 100.0,
                y: 200.0,
                map: Some(5),
            })
        );

        // The bare row: raw coordinates with no sub-command word.
        assert_eq!(
            parse("go -8949 -132 84"),
            Ok(GmCommand::GoXyz {
                x: -8949.0,
                y: -132.0,
                z: 84.0,
                map: None,
            })
        );

        // zonexy and graveyard.
        assert_eq!(
            parse("go zonexy 50 50"),
            Ok(GmCommand::GoZoneXy {
                x: 50.0,
                y: 50.0,
                area: None,
            })
        );
        assert_eq!(
            parse("go zonexy 50 50 12"),
            Ok(GmCommand::GoZoneXy {
                x: 50.0,
                y: 50.0,
                area: Some(12),
            })
        );
        assert_eq!(
            parse("go graveyard 10"),
            Ok(GmCommand::GoGraveyard { id: 10 })
        );
    }

    /// The operator surface for the two families this slice reached: the four `eventCommandTable`
    /// leaves and `characterCommandTable`'s `rename`.
    ///
    /// `.event list` widens only on the literal `all` — upstream's argument test is
    /// `std::string(args) == "all"`, so any other word falls through as the active-only form and
    /// must NOT be treated as a usage error. `.character rename` takes an optional name; without
    /// one it acts on the selection, which is what makes it usable on a player standing in front of
    /// the GM.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `eventCommandTable` (:285-288) and
    /// `characterCommandTable` (:163), with `HandleEventListCommand`'s `arg == "all"`
    #[test]
    fn the_event_and_character_rename_leaves_parse_at_their_table_tiers() {
        // Act / Assert
        assert_eq!(parse("event list"), Ok(GmCommand::EventList { all: false }));
        assert_eq!(
            parse("event list all"),
            Ok(GmCommand::EventList { all: true })
        );
        assert_eq!(
            parse("event list everything"),
            Ok(GmCommand::EventList { all: false })
        );
        assert_eq!(
            parse("event start 17"),
            Ok(GmCommand::EventStart { id: 17 })
        );
        assert_eq!(parse("event stop 17"), Ok(GmCommand::EventStop { id: 17 }));
        assert_eq!(
            parse("character rename"),
            Ok(GmCommand::CharacterRename { name: None })
        );
        assert_eq!(
            parse("character rename Thrall"),
            Ok(GmCommand::CharacterRename {
                name: Some("Thrall".to_owned())
            })
        );
        // The tiers `Chat.cpp` gives these rows.
        for command in [
            parse("character rename Thrall"),
            parse("event list all"),
            parse("event start 17"),
            parse("event stop 17"),
        ] {
            assert_eq!(
                command.map(|command| command.required_level()),
                Ok(security::GAMEMASTER)
            );
        }
        assert_eq!(
            command_row("character").map(|row| (row.security, row.has_subcommands)),
            Some((security::GAMEMASTER, true))
        );
        // A bare `.character` names no leaf: upstream's `FindCommand` stops inside the child table
        // and answers LANG_NO_SUBCMD, which this flat parser spells as the usage line.
        assert!(matches!(
            parse("character"),
            Err(ParseError::Usage(CHARACTER_USAGE))
        ));
    }

    /// The `.character deleted` sub-table: what each leaf parses to, and — the part that matters —
    /// that `restore` and `delete` REFUSE without a search string. Upstream opens both handlers
    /// with `if (!*args) return false;` precisely so a bare `.character deleted delete` cannot
    /// erase every soft-deleted character on the realm at once.
    /// upstream: classic/src/game/Chat/Chat.cpp `characterDeletedCommandTable` (:149-156)
    #[test]
    fn the_character_deleted_leaves_parse_and_refuse_a_bare_destructive_form() {
        // `list` and `old` are the two whose argument is optional.
        assert_eq!(
            parse("character deleted list"),
            Ok(GmCommand::CharacterDeletedList { search: None })
        );
        assert_eq!(
            parse("character deleted list Thrall"),
            Ok(GmCommand::CharacterDeletedList {
                search: Some("Thrall".to_owned())
            })
        );
        assert_eq!(
            parse("character deleted old"),
            Ok(GmCommand::CharacterDeletedOld { days: None })
        );
        assert_eq!(
            parse("character deleted old 7"),
            Ok(GmCommand::CharacterDeletedOld { days: Some(7) })
        );
        // upstream: `if (keepDays < 0) return false;` — a negative day count is a usage error.
        assert!(matches!(
            parse("character deleted old -1"),
            Err(ParseError::Usage(CHARACTER_DELETED_USAGE))
        ));

        // `delete` and `restore` require the search string.
        assert_eq!(
            parse("character deleted delete 42"),
            Ok(GmCommand::CharacterDeletedDelete {
                search: "42".to_owned()
            })
        );
        assert!(matches!(
            parse("character deleted delete"),
            Err(ParseError::Usage(CHARACTER_DELETED_USAGE))
        ));
        assert!(matches!(
            parse("character deleted restore"),
            Err(ParseError::Usage(CHARACTER_DELETED_USAGE))
        ));
        assert!(matches!(
            parse("character deleted"),
            Err(ParseError::Usage(CHARACTER_DELETED_USAGE))
        ));

        // `restore` takes up to three positional arguments, the last two optional.
        assert_eq!(
            parse("character deleted restore Thrall"),
            Ok(GmCommand::CharacterDeletedRestore {
                search: "Thrall".to_owned(),
                new_name: None,
                new_account: None,
            })
        );
        assert_eq!(
            parse("character deleted restore Thrall Garrosh 7"),
            Ok(GmCommand::CharacterDeletedRestore {
                search: "Thrall".to_owned(),
                new_name: Some("Garrosh".to_owned()),
                new_account: Some(7),
            })
        );
    }

    /// Three of the four `.character deleted` leaves are `SEC_CONSOLE` upstream — above every
    /// in-game tier, so typing them in chat answers "There is no such command." for an
    /// administrator too, and only the admin endpoint reaches them. `restore` is the one
    /// `SEC_ADMINISTRATOR` leaf.
    /// upstream: classic/src/game/Chat/Chat.cpp `characterDeletedCommandTable` (:151-154)
    #[test]
    fn the_destructive_character_deleted_leaves_sit_above_every_in_game_tier() {
        for line in [
            "character deleted list",
            "character deleted delete 42",
            "character deleted old",
        ] {
            assert_eq!(
                parse(line).expect("parses").required_level(),
                security::CONSOLE,
                "`{line}` must be operator-only"
            );
        }
        assert_eq!(
            parse("character deleted restore Thrall")
                .expect("parses")
                .required_level(),
            security::ADMINISTRATOR
        );
        // The tier really is out of reach: SEC_ADMINISTRATOR is the strongest an account carries.
        const {
            assert!(security::CONSOLE > security::ADMINISTRATOR);
        }
    }

    /// Every leaf batch 1 added, at the tier its `Chat.cpp` row carries.
    /// upstream: classic/src/game/Chat/Chat.cpp `getCommandTable`
    #[test]
    fn the_batch_one_leaves_parse_at_their_table_tiers() {
        // Act / Assert
        assert_eq!(parse("save"), Ok(GmCommand::Save));
        assert_eq!(parse("saveall"), Ok(GmCommand::SaveAll));
        assert_eq!(parse("start"), Ok(GmCommand::Start));
        assert_eq!(parse("los"), Ok(GmCommand::Los));
        assert_eq!(parse("event 12"), Ok(GmCommand::EventInfo { id: 12 }));
        assert_eq!(
            parse("modify morph 1234"),
            Ok(GmCommand::Modify(Modify::Morph { display: 1234 }))
        );
        assert_eq!(parse("learn all"), Ok(GmCommand::LearnAll(LearnAll::All)));
        assert_eq!(
            parse("honor add 100"),
            Ok(GmCommand::Honor(HonorCommand::Add { amount: 100.0 }))
        );
        assert_eq!(
            parse("gobject respawn 42"),
            Ok(GmCommand::Gobject(GobjectCommand::Respawn {
                guid: 42,
                despawn_secs: None,
            }))
        );
        assert_eq!(
            parse("gobject respawn 42 300"),
            Ok(GmCommand::Gobject(GobjectCommand::Respawn {
                guid: 42,
                despawn_secs: Some(300),
            }))
        );
        // The renamed aliases now answer to their upstream invocation.
        assert_eq!(parse("wp show"), Ok(GmCommand::WpInfo));
        // The five upstream sub-verbs. `info`, `first` and `last` were absent; the bare `show`
        // readout above is this port's own extension and must survive beside them.
        assert_eq!(parse("wp show on"), Ok(GmCommand::WpShow(WpShow::On)));
        assert_eq!(parse("wp show off"), Ok(GmCommand::WpShow(WpShow::Off)));
        assert_eq!(parse("wp show info"), Ok(GmCommand::WpShow(WpShow::Info)));
        assert_eq!(parse("wp show first"), Ok(GmCommand::WpShow(WpShow::First)));
        assert_eq!(parse("wp show last"), Ok(GmCommand::WpShow(WpShow::Last)));
        assert!(parse("wp show sideways").is_err());
        // `.wp show` is GAMEMASTER on every sub-verb — upstream's `wpCommandTable` row.
        for sub in [
            WpShow::On,
            WpShow::Off,
            WpShow::Info,
            WpShow::First,
            WpShow::Last,
        ] {
            assert_eq!(
                GmCommand::WpShow(sub).required_level(),
                security::GAMEMASTER,
                "{sub:?}"
            );
        }
        assert_eq!(
            parse("cooldown clear"),
            Ok(GmCommand::ClearCooldowns { spell: None })
        );
        assert_eq!(
            parse("cooldown clear 133"),
            Ok(GmCommand::ClearCooldowns { spell: Some(133) })
        );

        // Tiers, straight from the table rows.
        for (line, tier) in [
            ("save", security::PLAYER),
            ("start", security::PLAYER),
            ("saveall", security::MODERATOR),
            ("los", security::ADMINISTRATOR),
            ("learn all", security::ADMINISTRATOR),
            ("modify morph 1", security::GAMEMASTER),
            ("honor add 1", security::GAMEMASTER),
            ("gobject respawn 1", security::GAMEMASTER),
            ("event 1", security::GAMEMASTER),
            ("go graveyard 1", security::MODERATOR),
            ("go zonexy 1 1", security::MODERATOR),
            ("go xy 1 1", security::MODERATOR),
        ] {
            assert_eq!(
                parse(line)
                    .expect("the fixture lines all parse")
                    .required_level(),
                tier,
                "`.{line}` must require tier {tier}"
            );
        }
    }

    /// The three `.wp` editing leaves — parse forms and, crucially, tiers.
    ///
    /// `wpCommandTable` is `show`/`add`/`modify` at `SEC_GAMEMASTER` (`Chat.cpp:836-838`) and
    /// `export` alone at `SEC_ADMINISTRATOR` (:839). Folding `export` into the GAMEMASTER arm
    /// compiles and passes every functional assert above while silently dropping the leaf a tier;
    /// the tier asserts at the bottom are the only thing that catches it, and
    /// `rules/gm-tier-from-table.yml` does not — it is scoped to `bin/**` and matches literal
    /// `security::` comparisons, not a mis-grouped pattern inside `required_level()` itself.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `wpCommandTable` (:836-839) over
    /// classic/src/game/Chat/Level2.cpp `HandleWpAddCommand` / `HandleWpModifyCommand` /
    /// `HandleWpExportCommand`
    #[test]
    fn the_wp_editing_leaves_parse_and_export_alone_is_administrator() {
        // The three editing leaves.
        assert_eq!(
            parse("wp add"),
            Ok(GmCommand::Wp(WpCommand::Add {
                db_guid: None,
                path_id: 0,
                origin: None
            }))
        );
        assert_eq!(
            parse("wp add 12 1 2"),
            Ok(GmCommand::Wp(WpCommand::Add {
                db_guid: Some(12),
                path_id: 1,
                origin: Some(2)
            }))
        );
        assert_eq!(
            parse("wp modify waittime 2500"),
            Ok(GmCommand::Wp(WpCommand::Modify(WpModify::WaitTime(2500))))
        );
        assert_eq!(
            parse("wp modify del"),
            Ok(GmCommand::Wp(WpCommand::Modify(WpModify::Del)))
        );
        assert_eq!(
            parse("wp modify move"),
            Ok(GmCommand::Wp(WpCommand::Modify(WpModify::Move)))
        );
        assert_eq!(
            parse("wp modify scriptid 41"),
            Ok(GmCommand::Wp(WpCommand::Modify(WpModify::ScriptId(41))))
        );
        // `100` is upstream's no-facing sentinel and parses like any other value here; the SENTINEL
        // decode happens at the edit, through the loader's own reader.
        assert_eq!(
            parse("wp modify orientation 100"),
            Ok(GmCommand::Wp(WpCommand::Modify(WpModify::Orientation(
                100.0
            ))))
        );
        // `waittime`/`scriptid`/`orientation` need their argument; `del`/`move` must not.
        assert!(parse("wp modify waittime").is_err());
        assert!(parse("wp modify orientation nope").is_err());
        assert!(parse("wp modify sideways").is_err());
        assert_eq!(
            parse("wp export path"),
            Ok(GmCommand::Wp(WpCommand::Export {
                file: "path".to_owned(),
                db_guid: None,
                path_id: 0,
                origin: None
            }))
        );
        // upstream's `ExtractLiteralArg` makes the file name mandatory.
        assert!(parse("wp export").is_err());

        // wpCommandTable's tiers, by row: `show`/`add`/`modify` are SEC_GAMEMASTER (Chat.cpp:836-838)
        // and `export` alone is SEC_ADMINISTRATOR (:839). Folding export into the GAMEMASTER arm
        // compiles and passes every functional test above while silently dropping it a tier — this
        // assert is the only thing that catches it.
        assert_eq!(
            parse("wp add").expect("parses").required_level(),
            security::GAMEMASTER
        );
        assert_eq!(
            parse("wp modify del").expect("parses").required_level(),
            security::GAMEMASTER
        );
        assert_eq!(
            parse("wp export path").expect("parses").required_level(),
            security::ADMINISTRATOR
        );
    }

    /// `.channel list`'s `static` flag is an `ExtractLiteralArg` too, so any non-empty prefix of the
    /// literal names it (`.channel list 10 st`), while a longer word or another case does not.
    ///
    /// upstream: classic/src/game/Chat/Level1.cpp `HandleChannelListCommand` (:2184) over
    /// classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractLiteralArg` (:2383-2397)
    #[test]
    fn the_channel_list_static_flag_accepts_any_prefix_of_the_literal() {
        for (line, max, statics) in [
            ("channel list 10 st", 10, true),
            ("channel list s", 10, true),
            ("channel list 25 stat", 25, true),
            ("channel list statics", 10, false),
            ("channel list Static", 10, false),
            ("channel list 5 x", 5, false),
        ] {
            assert_eq!(
                parse(line),
                Ok(GmCommand::ChannelList { max, statics }),
                "`{line}`"
            );
        }
    }

    /// `ExtractLiteralArg` clamps the compare length to the word (`if (largs < l) l = largs;`), so
    /// any non-empty prefix of `triggered` is the literal; a longer or different word is not, and the
    /// compare is a case-sensitive `strncmp`.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractLiteralArg`
    #[test]
    fn the_cast_triggered_flag_accepts_any_prefix_of_the_literal() {
        for word in ["t", "trig", "trigger"] {
            assert_eq!(
                parse(&format!("cast self 133 {word}")),
                Ok(GmCommand::CastSelf {
                    spell: 133,
                    triggered: true
                }),
                "`{word}` is a prefix of `triggered`"
            );
        }
        assert_eq!(
            parse("cast dist 133 15.5 tr"),
            Ok(GmCommand::CastDist {
                spell: 133,
                distance: 15.5,
                triggered: true
            })
        );
        for word in ["triggeredx", "x", "Trig"] {
            assert!(
                matches!(
                    parse(&format!("cast self 133 {word}")),
                    Err(ParseError::Usage(_))
                ),
                "`{word}` is not a prefix of `triggered`"
            );
        }
    }

    /// Batch 2: the whole `.cast` sub-table and the two remaining `.cooldown` rows, at the tiers
    /// their `Chat.cpp` rows carry. The bare `.cast <spell>` row must keep working — the sub-command
    /// names are matched as literals, so a leading spell id still falls through to it.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `castCommandTable` (:142-150) +
    /// `cooldownCommandTable` (:178-184)
    #[test]
    fn the_cast_and_cooldown_sub_tables_parse_at_their_table_tiers() {
        // Act / Assert — the bare `""` row is unchanged.
        assert_eq!(
            parse("cast 133"),
            Ok(GmCommand::Cast {
                spell: 133,
                triggered: false
            })
        );
        assert_eq!(
            parse("cast 133 triggered"),
            Ok(GmCommand::Cast {
                spell: 133,
                triggered: true
            })
        );
        assert_eq!(
            parse("cast back 133"),
            Ok(GmCommand::CastBack {
                spell: 133,
                triggered: false
            })
        );
        assert_eq!(
            parse("cast back 133 triggered"),
            Ok(GmCommand::CastBack {
                spell: 133,
                triggered: true
            })
        );
        assert_eq!(
            parse("cast dist 133 15.5"),
            Ok(GmCommand::CastDist {
                spell: 133,
                distance: 15.5,
                triggered: false
            })
        );
        assert_eq!(
            parse("cast dist 133 15.5 triggered"),
            Ok(GmCommand::CastDist {
                spell: 133,
                distance: 15.5,
                triggered: true
            })
        );
        assert_eq!(
            parse("cast self 133"),
            Ok(GmCommand::CastSelf {
                spell: 133,
                triggered: false
            })
        );
        assert_eq!(
            parse("cast target 133 triggered"),
            Ok(GmCommand::CastTarget {
                spell: 133,
                triggered: true
            })
        );
        // `if (!triggered && *args) return false;` — leftover text that is not the literal is a
        // syntax error, and the missing distance likewise.
        assert!(matches!(
            parse("cast self 133 junk"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("cast dist 133"), Err(ParseError::Usage(_))));
        assert_eq!(parse("cooldown list"), Ok(GmCommand::CooldownList));
        assert_eq!(
            parse("cooldown clearclientside"),
            Ok(GmCommand::CooldownClearClientSide)
        );
        assert_eq!(
            parse("cooldown clear"),
            Ok(GmCommand::ClearCooldowns { spell: None })
        );

        // Tiers: every row of both sub-tables is SEC_ADMINISTRATOR.
        for line in [
            "cast 133",
            "cast back 133",
            "cast dist 133 5",
            "cast self 133",
            "cast target 133",
            "cooldown list",
            "cooldown clear",
            "cooldown clearclientside",
        ] {
            assert_eq!(
                parse(line)
                    .expect("the fixture lines all parse")
                    .required_level(),
                security::ADMINISTRATOR,
                "`.{line}` must require tier {}",
                security::ADMINISTRATOR
            );
        }
    }

    #[test]
    fn lookup_parses_the_dbc_and_db_kinds() {
        // Act / Assert
        assert_eq!(
            parse("lookup itemset Dread"),
            Ok(GmCommand::Lookup {
                kind: LookupKind::ItemSet,
                query: "Dread".to_owned(),
            })
        );
        assert_eq!(
            parse("lookup event darkmoon"),
            Ok(GmCommand::Lookup {
                kind: LookupKind::Event,
                query: "darkmoon".to_owned(),
            })
        );
        assert_eq!(
            parse("lookup pool ony"),
            Ok(GmCommand::Lookup {
                kind: LookupKind::Pool,
                query: "ony".to_owned(),
            })
        );
        assert!(matches!(parse("lookup event"), Err(ParseError::Usage(_))));
    }

    /// The `.lookup account` / `.lookup player` leaves: a quoted-or-literal pattern, an optional
    /// limit defaulting to 100, an account name upper-cased and refused past 16 characters, and
    /// `all` taking nothing (1000). All of them are `SEC_GAMEMASTER`.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `HandleLookupAccount*Command` /
    /// `HandleLookupPlayer*Command` (:4254-4435); classic/src/game/Chat/Chat.cpp
    /// `lookupAccountCommandTable` / `lookupPlayerCommandTable` (:402-417)
    #[test]
    fn lookup_account_and_player_parse() {
        // Act / Assert
        assert_eq!(
            parse("lookup account all"),
            Ok(GmCommand::LookupAccount {
                by: AccountLookup::All,
                pattern: String::new(),
                limit: 1000,
            })
        );
        assert_eq!(
            parse("lookup account name bob 5"),
            Ok(GmCommand::LookupAccount {
                by: AccountLookup::Name,
                pattern: "BOB".to_owned(),
                limit: 5,
            })
        );
        assert_eq!(
            parse("lookup account ip 10.0"),
            Ok(GmCommand::LookupAccount {
                by: AccountLookup::Ip,
                pattern: "10.0".to_owned(),
                limit: 100,
            })
        );
        assert_eq!(
            parse("lookup player email \"a b@x\" 3"),
            Ok(GmCommand::LookupPlayer {
                by: PlayerLookup::Email,
                pattern: "a b@x".to_owned(),
                limit: 3,
            })
        );
        assert_eq!(
            parse("lookup player account ann"),
            Ok(GmCommand::LookupPlayer {
                by: PlayerLookup::Account,
                pattern: "ANN".to_owned(),
                limit: 100,
            })
        );
        assert!(matches!(
            parse("lookup account name SEVENTEENCHARSXXX"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("lookup account name bob x"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("lookup player name bob"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("lookup account email"),
            Err(ParseError::Usage(_))
        ));
        assert_eq!(
            parse("lookup player ip 1").map(|command| command.required_level()),
            Ok(security::GAMEMASTER)
        );
    }

    #[test]
    fn go_next_seeds_the_cursor_only_with_both_args() {
        // Act / Assert — bare form continues from the stored cursor…
        assert_eq!(parse("go next"), Ok(GmCommand::GoNext { cursor: None }));
        // …a lone guid is not enough to seed it…
        assert_eq!(parse("go next 5"), Ok(GmCommand::GoNext { cursor: None }));
        // …both guid and is-gameobject flag seed it (non-zero = gameobject).
        assert_eq!(
            parse("go next 5 1"),
            Ok(GmCommand::GoNext {
                cursor: Some((5, true)),
            })
        );
        assert_eq!(
            parse("go next 90 0"),
            Ok(GmCommand::GoNext {
                cursor: Some((90, false)),
            })
        );
    }

    #[test]
    fn group_teleports_parse() {
        // Act / Assert
        assert_eq!(
            parse("tele group Orgrimmar"),
            Ok(GmCommand::TeleGroup {
                name: "Orgrimmar".to_owned(),
            })
        );
        assert!(matches!(parse("tele group"), Err(ParseError::Usage(_))));
        assert_eq!(
            parse("tele Orgrimmar"),
            Ok(GmCommand::Tele {
                name: "Orgrimmar".to_owned(),
            })
        );
        assert_eq!(
            parse("groupgo Thrall"),
            Ok(GmCommand::GroupGo {
                name: "Thrall".to_owned(),
            })
        );
        assert!(matches!(parse("groupgo"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn reset_parses_its_subcommands() {
        // Act / Assert
        assert_eq!(
            parse("reset talents"),
            Ok(GmCommand::Reset(ResetCommand::Talents { name: None }))
        );
        assert_eq!(
            parse("reset stats"),
            Ok(GmCommand::Reset(ResetCommand::Stats { name: None }))
        );
        assert_eq!(
            parse("reset level"),
            Ok(GmCommand::Reset(ResetCommand::Level { name: None }))
        );
        assert_eq!(
            parse("reset honor"),
            Ok(GmCommand::Reset(ResetCommand::Honor { name: None }))
        );
        assert!(matches!(parse("reset wat"), Err(ParseError::Usage(_))));
    }

    /// Every `resetCommandTable` row, and only those. Four of the eight — `spells`, `taxinodes`,
    /// `mods` and `all` — were absent, so a GM typing them got the unknown-command refusal for a
    /// command the reference has carried since 0.12.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `resetCommandTable` (Chat.cpp:702-712)
    #[test]
    fn reset_parses_every_row_of_the_reference_table() {
        // Act / Assert
        assert_eq!(
            parse("reset spells"),
            Ok(GmCommand::Reset(ResetCommand::Spells { name: None }))
        );
        assert_eq!(
            parse("reset taxinodes"),
            Ok(GmCommand::Reset(ResetCommand::TaxiNodes { name: None }))
        );
        assert_eq!(
            parse("reset mods"),
            Ok(GmCommand::Reset(ResetCommand::Mods))
        );
        assert_eq!(
            parse("reset all spells"),
            Ok(GmCommand::Reset(ResetCommand::All {
                case: "spells".to_owned(),
            }))
        );
        assert_eq!(
            parse("reset all talents"),
            Ok(GmCommand::Reset(ResetCommand::All {
                case: "talents".to_owned(),
            }))
        );
        // `HandleResetAllCommand` opens with `if (!*args) return false;` — a bare `.reset all` is a
        // usage error, not an unknown case.
        assert!(matches!(parse("reset all"), Err(ParseError::Usage(_))));
        // An unrecognised case still PARSES: the reference reports it with
        // `LANG_RESETALL_UNKNOWN_CASE`, naming what was typed, which only the handler can format.
        // It reads the whole tail as one `std::string casename`, so a trailing word joins the case.
        assert_eq!(
            parse("reset all spel"),
            Ok(GmCommand::Reset(ResetCommand::All {
                case: "spel".to_owned(),
            }))
        );
        assert_eq!(
            parse("reset all spells now"),
            Ok(GmCommand::Reset(ResetCommand::All {
                case: "spells now".to_owned(),
            }))
        );
    }

    /// The optional `[player name]` every single-character `.reset` leaf takes through
    /// `ExtractPlayerTarget`, and the split between the three leaves that accept an OFFLINE
    /// character (they pass the `player_guid`/`player_name` out-params, so a miss becomes an
    /// `at_login` bit) and the three that do not (they pass only `&target`, so an offline name is
    /// `LANG_PLAYER_NOT_FOUND`).
    ///
    /// The bit VALUES are asserted, not just the split: `at_login` is a stored column, so an
    /// off-by-one constant would silently arm the wrong action on 21,813 characters.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleResetTalents/Spells/TaxiNodesCommand`
    /// against `HandleResetStats/Level/HonorCommand`
    #[test]
    fn reset_leaves_take_an_optional_player_name() {
        // Act / Assert
        assert_eq!(
            parse("reset talents Thrall"),
            Ok(GmCommand::Reset(ResetCommand::Talents {
                name: Some("Thrall".to_owned()),
            }))
        );
        assert_eq!(
            parse("reset honor Thrall"),
            Ok(GmCommand::Reset(ResetCommand::Honor {
                name: Some("Thrall".to_owned()),
            }))
        );
        assert_eq!(
            parse("reset spells Thrall"),
            Ok(GmCommand::Reset(ResetCommand::Spells {
                name: Some("Thrall".to_owned()),
            }))
        );
        assert_eq!(
            parse("reset taxinodes Thrall"),
            Ok(GmCommand::Reset(ResetCommand::TaxiNodes {
                name: Some("Thrall".to_owned()),
            }))
        );
        // The three deferrable leaves, with the exact `AtLoginFlags` bit each stamps.
        assert_eq!(ResetLeaf::Talents.at_login_flag(), Some(0x04));
        assert_eq!(ResetLeaf::Spells.at_login_flag(), Some(0x02));
        assert_eq!(ResetLeaf::TaxiNodes.at_login_flag(), Some(0x40));
        // …and the three that refuse an offline character outright.
        assert_eq!(ResetLeaf::Stats.at_login_flag(), None);
        assert_eq!(ResetLeaf::Level.at_login_flag(), None);
        assert_eq!(ResetLeaf::Honor.at_login_flag(), None);
    }

    #[test]
    fn modify_gender_parses_male_and_female() {
        // Act / Assert
        assert_eq!(
            parse("modify gender female"),
            Ok(GmCommand::Modify(Modify::Gender { female: true }))
        );
        assert_eq!(
            parse("modify gender male"),
            Ok(GmCommand::Modify(Modify::Gender { female: false }))
        );
        assert!(matches!(
            parse("modify gender other"),
            Err(ParseError::Usage(_))
        ));
    }

    /// The four leaves that have no 1.12 *client field* are still `modifyCommandTable` rows, and
    /// the reference never touches a field for any of the 23 — it casts a `ModSpells` aura. Every
    /// one of those spells exists in the live `vanilla.spell_template` with an ordinary aura type,
    /// so refusing these four ("That stat has no field on the 1.12 client and cannot be modified.")
    /// was wrong; they parse like the rest.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleModifySpellCritCommand` /
    /// `HandleModifySpellPowerCommand` / `HandleModifyMeleeHasteCommand` /
    /// `HandleModifyRangedHasteCommand`
    #[test]
    fn the_field_less_modify_stats_are_not_declined() {
        // Act / Assert — spell crit/power and melee/ranged haste route through the same helper.
        for (stat, expected) in [
            ("spellcrit", ModStat::SpellCrit),
            ("spellpower", ModStat::SpellPower),
            ("meleehaste", ModStat::MeleeHaste),
            ("rangehaste", ModStat::RangedHaste),
        ] {
            assert_eq!(
                parse(&format!("modify {stat} 50")),
                Ok(GmCommand::Modify(Modify::Stat {
                    stat: expected,
                    amount: 50,
                })),
                "`.modify {stat}` is a real command, not a refusal"
            );
        }
    }

    #[test]
    fn bot_parses_the_factory_subcommands() {
        use crate::bot_host::FactoryOp;
        // Act / Assert
        assert_eq!(
            parse("bot gear Grindbot"),
            Ok(GmCommand::Bot(BotAction::Factory {
                op: FactoryOp::EquipGear { quality: 0 },
                name: "Grindbot".to_owned(),
            }))
        );
        // A quality suffix selects the tier.
        assert_eq!(
            parse("bot gear=blue Grindbot"),
            Ok(GmCommand::Bot(BotAction::Factory {
                op: FactoryOp::EquipGear { quality: 3 },
                name: "Grindbot".to_owned(),
            }))
        );
        assert_eq!(
            parse("bot init=epic Grindbot"),
            Ok(GmCommand::Bot(BotAction::Factory {
                op: FactoryOp::Init {
                    quality: 4,
                    sync: false
                },
                name: "Grindbot".to_owned(),
            }))
        );
        assert_eq!(
            parse("bot pet Grindbot"),
            Ok(GmCommand::Bot(BotAction::Factory {
                op: FactoryOp::Pet,
                name: "Grindbot".to_owned(),
            }))
        );
    }

    #[test]
    fn bot_always_parses_with_a_name() {
        // Act / Assert
        assert_eq!(
            parse("bot always Grindbot"),
            Ok(GmCommand::Bot(BotAction::Always {
                name: "Grindbot".to_owned()
            }))
        );
        // It needs a target character.
        assert!(matches!(parse("bot always"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn bot_ahbot_parses_its_subcommand_tail() {
        // Act / Assert
        assert_eq!(
            parse("bot ahbot stats"),
            Ok(GmCommand::Bot(BotAction::Ahbot("stats".to_owned())))
        );
        assert_eq!(
            parse("bot ahbot 12345"),
            Ok(GmCommand::Bot(BotAction::Ahbot("12345".to_owned())))
        );
        // No subcommand → empty tail (the handler prints usage).
        assert_eq!(
            parse("bot ahbot"),
            Ok(GmCommand::Bot(BotAction::Ahbot(String::new())))
        );
    }

    #[test]
    fn bot_factory_subcommand_requires_a_name() {
        // Act / Assert
        assert!(matches!(parse("bot gear"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("bot pet"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn bot_rejects_a_missing_name_or_unknown_subcommand() {
        // Act / Assert
        assert!(matches!(parse("bot add"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("bot"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("bot frobnicate"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn bot_is_a_gamemaster_command() {
        // Assert
        assert_eq!(
            GmCommand::Bot(BotAction::List).required_level(),
            security::GAMEMASTER
        );
    }

    #[test]
    fn scourge_parses_on_and_off_and_rejects_anything_else() {
        // Act / Assert
        assert_eq!(parse("scourge on"), Ok(GmCommand::Scourge { on: true }));
        assert_eq!(parse("scourge off"), Ok(GmCommand::Scourge { on: false }));
        assert!(matches!(parse("scourge"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("scourge maybe"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn scourge_is_an_administrator_command() {
        // Assert: `.scourge` drives `worldstate scourgeinvasion state`, whose every row is
        // `SEC_ADMINISTRATOR` (`Chat.cpp` `scourgeInvasionTable`).
        assert_eq!(
            GmCommand::Scourge { on: true }.required_level(),
            security::ADMINISTRATOR
        );
    }

    #[test]
    fn modify_money_takes_a_signed_delta() {
        // Act
        let command = parse("modify money -500");

        // Assert
        assert_eq!(
            command,
            Ok(GmCommand::Modify(Modify::Money { delta: -500 }))
        );
    }

    #[test]
    fn modify_extends_to_the_power_speed_and_stat_family() {
        // Assert
        assert_eq!(
            parse("modify rage 50"),
            Ok(GmCommand::Modify(Modify::Rage { value: 50 }))
        );
        assert_eq!(
            parse("modify faction 35"),
            Ok(GmCommand::Modify(Modify::Faction { template: 35 }))
        );
        assert_eq!(
            parse("modify strength 100"),
            Ok(GmCommand::Modify(Modify::Stat {
                stat: ModStat::Strength,
                amount: 100
            }))
        );
        // The speed family keeps the 0.1-10 range gate.
        assert!(matches!(parse("modify swim 50"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn morph_mount_and_combat_parse() {
        // Assert
        assert_eq!(parse("morph 1234"), Ok(GmCommand::Morph { display: 1234 }));
        assert_eq!(parse("demorph"), Ok(GmCommand::Demorph));
        assert_eq!(parse("mount 6080"), Ok(GmCommand::Mount { display: 6080 }));
        assert_eq!(parse("dismount"), Ok(GmCommand::Dismount));
        assert_eq!(parse("combat stop"), Ok(GmCommand::CombatStop));
        assert!(matches!(parse("combat"), Err(ParseError::Usage(_))));
        assert_eq!(parse("kill"), Ok(GmCommand::Kill));
    }

    #[test]
    fn unknown_commands_and_bad_arguments_are_distinct_errors() {
        // Act
        let unknown = parse("frobnicate");
        let usage = parse("learn nine");

        // Assert
        assert_eq!(unknown, Err(ParseError::Unknown));
        assert!(matches!(usage, Err(ParseError::Usage(_))));
    }

    #[test]
    fn tiers_match_the_reference_table() {
        // Assert: moderator-tier .modify, gamemaster-tier .repairitems, admin-tier .additem.
        assert_eq!(
            parse("modify money 1").expect("parses").required_level(),
            security::MODERATOR
        );
        assert_eq!(
            parse("repairitems").expect("parses").required_level(),
            security::GAMEMASTER
        );
        assert_eq!(
            parse("additem 1 1").expect("parses").required_level(),
            security::ADMINISTRATOR
        );
    }

    /// Every leaf whose tier the family-grouped `required_level()` got wrong, transcribed row by
    /// row from `Chat.cpp`'s tables. The security check runs on the LEAF only — `FindCommand`
    /// skips `isAvailable` for entries that carry a `ChildCommands` table ("parent command
    /// expected have most low access that all subcommands always"), so a parent's `SEC_*` never
    /// gates anything. upstream: classic/src/game/Chat/Chat.cpp `getCommandTable`.
    #[test]
    fn every_leaf_carries_its_own_table_tier() {
        // Arrange: (command line, the SEC_* column of its row in Chat.cpp).
        let table: &[(&str, u8)] = &[
            // gmCommandTable — every row is SEC_ADMINISTRATOR, including the bare `""` arm.
            ("gm on", security::ADMINISTRATOR),
            ("gm off", security::ADMINISTRATOR),
            ("gm", security::ADMINISTRATOR),
            // Top-level rows the family grouping over-permitted.
            ("distance", security::ADMINISTRATOR),
            ("guid", security::GAMEMASTER),
            ("damage 100", security::ADMINISTRATOR),
            ("explorecheat on", security::ADMINISTRATOR),
            ("taxicheat on", security::MODERATOR),
            ("dismount", security::PLAYER),
            ("combat list", security::PLAYER),
            ("combat stop", security::GAMEMASTER),
            // modifyCommandTable — MODERATOR / GAMEMASTER / ADMINISTRATOR all appear.
            ("modify money 1", security::MODERATOR),
            ("modify hp 1", security::MODERATOR),
            ("modify mount fast", security::MODERATOR),
            ("modify rep 69 100", security::GAMEMASTER),
            ("modify standstate 1", security::GAMEMASTER),
            ("modify gender female", security::GAMEMASTER),
            ("modify strength 100", security::ADMINISTRATOR),
            ("modify crit 50", security::ADMINISTRATOR),
            ("modify armor 5000", security::ADMINISTRATOR),
            ("modify spellhaste 10", security::ADMINISTRATOR),
            // npcCommandTable.
            ("npc info", security::ADMINISTRATOR),
            ("npc threat", security::ADMINISTRATOR),
            ("npc playemote 10", security::ADMINISTRATOR),
            ("npc addweapon", security::ADMINISTRATOR),
            ("npc say hi", security::MODERATOR),
            ("npc yell hi", security::MODERATOR),
            ("npc textemote hi", security::MODERATOR),
            ("npc whisper Bob hi", security::MODERATOR),
            ("npc add 299", security::GAMEMASTER),
            ("npc group info", security::GAMEMASTER),
            ("npc formation info", security::GAMEMASTER),
            ("npc formation reset", security::GAMEMASTER),
            ("npc formation switch 2", security::GAMEMASTER),
            // teleCommandTable — the two content editors sit a tier above the three readers.
            ("tele add Ratchet", security::ADMINISTRATOR),
            ("tele del Ratchet", security::ADMINISTRATOR),
            ("tele name Bob Ratchet", security::MODERATOR),
            ("tele Ratchet", security::MODERATOR),
            ("tele group Ratchet", security::MODERATOR),
            // learnCommandTable.
            ("learn all_lang", security::MODERATOR),
            ("learn all_default", security::MODERATOR),
            ("learn all_gm", security::GAMEMASTER),
            ("learn all_crafts", security::GAMEMASTER),
            ("learn all_recipes enchanting", security::GAMEMASTER),
            ("learn all_myclass", security::ADMINISTRATOR),
            ("learn 133", security::ADMINISTRATOR),
            // lookupCommandTable.
            ("lookup event darkmoon", security::GAMEMASTER),
            ("lookup pool ony", security::GAMEMASTER),
            ("lookup area elwynn", security::MODERATOR),
            ("lookup item cloth", security::ADMINISTRATOR),
            // guildCommandTable — every row is SEC_GAMEMASTER.
            ("guild delete \"Foo\"", security::GAMEMASTER),
            ("guild create \"Foo\"", security::GAMEMASTER),
        ];

        // Act / Assert
        for &(line, tier) in table {
            let command = parse(line).expect("the fixture lines all parse");
            assert_eq!(
                command.required_level(),
                tier,
                "`.{line}` must require tier {tier}"
            );
        }
    }

    #[test]
    fn guild_subcommands_parse() {
        // Arrange / Act / Assert: the quoted guild name and the optional `[$player]` in front of it.
        // With a player named, `ExtractOptNotLastArg` binds it because the quoted name still
        // follows; with none, the name is the last argument and the player stays unset.
        assert_eq!(
            parse("guild create Vanguin \"My Guild\""),
            Ok(GmCommand::Guild(GuildGmAction::Create {
                player: Some("Vanguin".to_owned()),
                guild: "My Guild".to_owned(),
            }))
        );
        assert_eq!(
            parse("guild create \"My Guild\""),
            Ok(GmCommand::Guild(GuildGmAction::Create {
                player: None,
                guild: "My Guild".to_owned(),
            }))
        );
        assert_eq!(
            parse("guild invite Vanguin \"My Guild\""),
            Ok(GmCommand::Guild(GuildGmAction::Invite {
                player: Some("Vanguin".to_owned()),
                guild: "My Guild".to_owned(),
            }))
        );
        // The reported symptom: with nothing selected this invites the GM themselves.
        assert_eq!(
            parse("guild invite \"My Guild\""),
            Ok(GmCommand::Guild(GuildGmAction::Invite {
                player: None,
                guild: "My Guild".to_owned(),
            }))
        );
        assert_eq!(
            parse("guild uninvite Vanguin"),
            Ok(GmCommand::Guild(GuildGmAction::Uninvite {
                player: Some("Vanguin".to_owned()),
            }))
        );
        assert_eq!(
            parse("guild uninvite"),
            Ok(GmCommand::Guild(GuildGmAction::Uninvite { player: None }))
        );
        assert_eq!(
            parse("guild rank Vanguin 2"),
            Ok(GmCommand::Guild(GuildGmAction::Rank {
                player: Some("Vanguin".to_owned()),
                rank: 2,
            }))
        );
        assert_eq!(
            parse("guild rank 2"),
            Ok(GmCommand::Guild(GuildGmAction::Rank {
                player: None,
                rank: 2,
            }))
        );
        assert_eq!(
            parse("guild delete \"My Guild\""),
            Ok(GmCommand::Guild(GuildGmAction::Delete {
                guild: "My Guild".to_owned(),
            }))
        );
        // `'` and `[]` open a quoted argument too. upstream: `ExtractQuotedArg`.
        assert_eq!(
            parse("guild delete 'My Guild'"),
            Ok(GmCommand::Guild(GuildGmAction::Delete {
                guild: "My Guild".to_owned(),
            }))
        );
    }

    #[test]
    fn guild_unquoted_guild_name_is_a_usage_error() {
        // Arrange / Act / Assert: upstream's `ExtractQuotedArg` refuses anything that does not open
        // with a quote, and its handlers `return false` — the guild name is never a bare word, so
        // the pre-quoting spellings of these three leaves have to answer with the usage line rather
        // than founding "My" or disbanding a guild nobody named.
        assert!(matches!(
            parse("guild create My Guild"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("guild create"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("guild invite Vanguin"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("guild delete"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("guild delete My Guild"),
            Err(ParseError::Usage(_))
        ));
        // A closing quote glued to more text is a refusal, not a truncation.
        assert!(matches!(
            parse("guild delete \"My Guild\"x"),
            Err(ParseError::Usage(_))
        ));
        // `.guild rank` still needs its number.
        assert!(matches!(
            parse("guild rank Vanguin"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("guild"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("guild motd hi"), Err(ParseError::Usage(_))));
        // guildCommandTable's rows are all SEC_GAMEMASTER.
        assert_eq!(
            parse("guild delete \"Foo\"")
                .expect("parses")
                .required_level(),
            security::GAMEMASTER
        );
    }

    /// `.debug bg` is the one ported leaf of `debugCommandTable`, and it is a bare toggle —
    /// `HandleDebugBattlegroundCommand` never looks at its `args`. Its tier is `SEC_ADMINISTRATOR`,
    /// not the `SEC_MODERATOR` of the `debug` row that lists it, because a row carrying a child
    /// table never gates anything (`FindCommand` skips `isAvailable` for it).
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `debugCommandTable` (:242) →
    /// `HandleDebugBattlegroundCommand`
    #[test]
    fn debug_leaves_parse_at_administrator() {
        assert_eq!(parse("debug bg"), Ok(GmCommand::Debug(DebugCommand::Bg)));
        assert!(matches!(parse("debug"), Err(ParseError::Usage(_))));
        // `.debug play petdismiss` is a SEC_MODERATOR leaf; its id is required.
        let dismiss = parse("debug play petdismiss 1234").expect("parses");
        assert_eq!(
            dismiss,
            GmCommand::Debug(DebugCommand::PlayPetDismiss { sound: 1234 })
        );
        assert_eq!(dismiss.required_level(), security::MODERATOR);
        assert!(matches!(
            parse("debug play petdismiss"),
            Err(ParseError::Usage(_))
        ));
        // An unported leaf is a usage error on the `debug` row, not `Unknown` — the row exists, so
        // the walk gets past the first level and fails on the sub-command instead.
        assert!(matches!(parse("debug anim 4"), Err(ParseError::Usage(_))));
        assert_eq!(
            parse("debug bg").expect("parses").required_level(),
            security::ADMINISTRATOR,
        );
    }

    /// `.tickets queue on|off` is the only ported leaf of `ticketsCommandTable`, and it is the
    /// switch that closes the in-game help queue — nothing else can. It carries the leaf's own
    /// `SEC_ADMINISTRATOR`, not the `SEC_GAMEMASTER` of the row that lists it.
    /// upstream: classic/src/game/Chat/Chat.cpp `ticketsCommandTable` (:888) →
    /// `HandleTicketsQueueCommand` → `ExtractOnOff`
    #[test]
    fn tickets_queue_parses_only_the_two_on_off_literals() {
        // Act / Assert
        assert_eq!(
            parse("tickets queue on"),
            Ok(GmCommand::TicketsQueue { on: true })
        );
        assert_eq!(
            parse("tickets queue off"),
            Ok(GmCommand::TicketsQueue { on: false })
        );
        // `ExtractOnOff` takes nothing else — not `1`, not `true`, not a bare `queue`.
        assert!(matches!(
            parse("tickets queue 1"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("tickets queue"), Err(ParseError::Usage(_))));
        assert!(matches!(parse("tickets"), Err(ParseError::Usage(_))));
        assert_eq!(
            parse("tickets queue off").expect("parses").required_level(),
            security::ADMINISTRATOR,
        );
    }

    /// The bare `.pool <id>` row sits under `list` and `spawns`, exactly as `poolCommandTable`'s
    /// `""` entry does — so a numeric argument is pool info, and the two named leaves still win.
    /// upstream: classic/src/game/Chat/Chat.cpp `poolCommandTable` (:586-589)
    #[test]
    fn pool_takes_a_bare_id_beside_its_named_leaves() {
        assert_eq!(parse("pool list"), Ok(GmCommand::Pool(PoolCommand::List)));
        assert_eq!(
            parse("pool spawns 12"),
            Ok(GmCommand::Pool(PoolCommand::Spawns { id: 12 }))
        );
        assert_eq!(
            parse("pool 4208"),
            Ok(GmCommand::Pool(PoolCommand::Info { id: 4208 }))
        );
        // A non-numeric, non-leaf argument is not a pool id.
        assert!(matches!(parse("pool wibble"), Err(ParseError::Usage(_))));
    }

    /// `.character` carries two leaves now; `reputation` takes the same optional name as `rename`.
    /// upstream: classic/src/game/Chat/Chat.cpp `characterCommandTable` (:163-164)
    #[test]
    fn character_reputation_takes_an_optional_name() {
        assert_eq!(
            parse("character reputation"),
            Ok(GmCommand::CharacterReputation { name: None })
        );
        assert_eq!(
            parse("character reputation Thrall"),
            Ok(GmCommand::CharacterReputation {
                name: Some("Thrall".to_owned())
            })
        );
        assert_eq!(
            parse("character reputation")
                .expect("parses")
                .required_level(),
            security::GAMEMASTER,
        );
    }

    /// `.gobject near` and `.gobject nearspawned` are two different commands upstream — one reads
    /// the spawn table, the other the grid — and the port used to fold them onto one variant, which
    /// silently hid every despawned spawn from the command whose job is to show them.
    /// upstream: classic/src/game/Chat/Chat.cpp `gameobjectCommandTable` (:328-329)
    #[test]
    fn gobject_near_and_nearspawned_are_distinct_commands() {
        assert_eq!(
            parse("gobject near"),
            Ok(GmCommand::Gobject(GobjectCommand::Near { distance: 10.0 }))
        );
        assert_eq!(
            parse("gobject nearspawned 25"),
            Ok(GmCommand::Gobject(GobjectCommand::NearSpawned {
                distance: 25.0
            }))
        );
    }

    /// `.server corpses` joins `info` and `motd`, and unlike them it is `SEC_GAMEMASTER`.
    /// upstream: classic/src/game/Chat/Chat.cpp `serverCommandTable` (:791)
    #[test]
    fn server_corpses_is_a_gamemaster_leaf() {
        assert_eq!(
            parse("server corpses"),
            Ok(GmCommand::Server(ServerCommand::Corpses))
        );
        assert_eq!(
            parse("server corpses").expect("parses").required_level(),
            security::GAMEMASTER,
        );
        // The two player-facing leaves keep their own tier.
        assert_eq!(
            parse("server motd").expect("parses").required_level(),
            security::PLAYER,
        );
    }

    /// The quoted-argument extractor upstream's mailing commands are built on: the guard is
    /// whatever opened the argument, `[` closes on `]`, and a closing guard glued to more text is a
    /// refusal rather than a silent truncation.
    /// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractQuotedArg` (:2435)
    #[test]
    fn extract_quoted_matches_its_opening_guard() {
        // Arrange / Act / Assert: each guard, and the tail it leaves behind.
        let mut args = "\"a subject\" rest";
        assert_eq!(extract_quoted(&mut args), Some("a subject"));
        assert_eq!(args, "rest");

        let mut args = "'single' rest";
        assert_eq!(extract_quoted(&mut args), Some("single"));
        assert_eq!(args, "rest");

        // `[` is closed by `]`, not by another `[`.
        let mut args = "[bracketed] rest";
        assert_eq!(extract_quoted(&mut args), Some("bracketed"));
        assert_eq!(args, "rest");

        // `if (!*tail || (tail[1] && !isWhiteSpace(tail[1]))) return nullptr;`
        let mut args = "\"a\"b";
        assert_eq!(extract_quoted(&mut args), None);
        // An unterminated quote, and an argument that does not open with a guard at all.
        let mut args = "\"never closed";
        assert_eq!(extract_quoted(&mut args), None);
        let mut args = "bare word";
        assert_eq!(extract_quoted(&mut args), None);
    }

    /// The `.send` family's four leaves, including the quoted subject/body the whitespace split
    /// cannot produce.
    /// upstream: classic/src/game/Chat/Chat.cpp `sendCommandTable` (:721)
    #[test]
    fn send_parses_its_quoted_mail_arguments() {
        assert_eq!(
            parse("send mail Thrall \"Hello\" \"Body text here\""),
            Ok(GmCommand::Send(SendCommand::Mail {
                player: "Thrall".to_owned(),
                subject: "Hello".to_owned(),
                body: "Body text here".to_owned(),
            }))
        );
        assert_eq!(
            parse("send money Thrall \"Refund\" \"Sorry\" 5000"),
            Ok(GmCommand::Send(SendCommand::Money {
                player: "Thrall".to_owned(),
                subject: "Refund".to_owned(),
                body: "Sorry".to_owned(),
                money: 5000,
            }))
        );
        // `entry:count`, and a bare entry meaning one.
        assert_eq!(
            parse("send items Thrall \"Gift\" \"Enjoy\" 2589:20"),
            Ok(GmCommand::Send(SendCommand::Items {
                player: "Thrall".to_owned(),
                subject: "Gift".to_owned(),
                body: "Enjoy".to_owned(),
                entry: 2589,
                count: 20,
            }))
        );
        assert_eq!(
            parse("send items Thrall \"Gift\" \"Enjoy\" 2589"),
            Ok(GmCommand::Send(SendCommand::Items {
                player: "Thrall".to_owned(),
                subject: "Gift".to_owned(),
                body: "Enjoy".to_owned(),
                entry: 2589,
                count: 1,
            }))
        );
        // The message leaf takes the whole tail, spaces and all.
        assert_eq!(
            parse("send message Thrall the server restarts in 5 minutes"),
            Ok(GmCommand::Send(SendCommand::Message {
                player: "Thrall".to_owned(),
                text: "the server restarts in 5 minutes".to_owned(),
            }))
        );
    }

    /// The refusals: unquoted subject/body, `money <= 0`, a second attachment (classic's
    /// `MAX_MAIL_ITEMS` is 1), and an empty message.
    /// upstream: the `ExtractQuotedArg` failures and the `if (money <= 0) return false;` of
    /// `HandleSendMoneyHelper`
    #[test]
    fn send_refuses_what_upstream_refuses() {
        assert!(matches!(
            parse("send mail Thrall Hello Body"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("send money Thrall \"s\" \"b\" 0"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("send items Thrall \"s\" \"b\" 2589 1234"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("send message Thrall"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("send wibble"), Err(ParseError::Usage(_))));
    }

    /// `.send mail` is the family's one `SEC_MODERATOR` leaf; the other three are
    /// `SEC_ADMINISTRATOR`.
    /// The arm order in `required_level` is what makes both true, so this pins it.
    /// upstream: classic/src/game/Chat/Chat.cpp `sendCommandTable` (:724-727)
    #[test]
    fn send_mail_sits_a_tier_below_the_rest_of_its_family() {
        assert_eq!(
            parse("send mail Thrall \"s\" \"b\"")
                .expect("parses")
                .required_level(),
            security::MODERATOR,
        );
        for line in [
            "send money Thrall \"s\" \"b\" 1",
            "send items Thrall \"s\" \"b\" 2589",
            "send message Thrall hi",
        ] {
            assert_eq!(
                parse(line).expect("parses").required_level(),
                security::ADMINISTRATOR,
                "{line}",
            );
        }
    }

    /// The `.send mass` sub-table: the same three letters as their single-target siblings, opening
    /// on a race mask instead of a character name.
    /// upstream: classic/src/game/Chat/Chat.cpp `sendMassCommandTable` (:713)
    #[test]
    fn send_mass_parses_its_race_mask_and_quoted_arguments() {
        assert_eq!(
            parse("send mass mail all \"Notice\" \"The realm restarts tonight.\""),
            Ok(GmCommand::Send(SendCommand::MassMail {
                race_mask: crate::mass_mail::RACEMASK_ALL_PLAYABLE,
                mask_name: "all".to_owned(),
                subject: "Notice".to_owned(),
                body: "The realm restarts tonight.".to_owned(),
            }))
        );
        assert_eq!(
            parse("send mass money horde \"Sorry\" \"Downtime\" 5000"),
            Ok(GmCommand::Send(SendCommand::MassMoney {
                race_mask: crate::mass_mail::RACEMASK_HORDE,
                mask_name: "horde".to_owned(),
                subject: "Sorry".to_owned(),
                body: "Downtime".to_owned(),
                money: 5000,
            }))
        );
        assert_eq!(
            parse("send mass items alliance \"Gift\" \"Enjoy\" 2589:20"),
            Ok(GmCommand::Send(SendCommand::MassItems {
                race_mask: crate::mass_mail::RACEMASK_ALLIANCE,
                mask_name: "alliance".to_owned(),
                subject: "Gift".to_owned(),
                body: "Enjoy".to_owned(),
                entry: 2589,
                count: 20,
            }))
        );
        // A bare entry means one, exactly as `.send items` does.
        assert_eq!(
            parse("send mass items troll \"Gift\" \"Enjoy\" 2589"),
            Ok(GmCommand::Send(SendCommand::MassItems {
                race_mask: 1 << 7,
                mask_name: "troll".to_owned(),
                subject: "Gift".to_owned(),
                body: "Enjoy".to_owned(),
                entry: 2589,
                count: 1,
            }))
        );
    }

    /// `ExtractRaceMask` tries a raw number FIRST, so a numeric mask wins over any literal and is
    /// reported as "custom mask"; a word that is not in the table fails the command outright.
    /// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractRaceMask` (:3402)
    #[test]
    fn send_mass_takes_a_numeric_race_mask_as_a_custom_mask() {
        assert_eq!(
            parse("send mass mail 255 \"s\" \"b\""),
            Ok(GmCommand::Send(SendCommand::MassMail {
                race_mask: 255,
                mask_name: "custom mask".to_owned(),
                subject: "s".to_owned(),
                body: "b".to_owned(),
            }))
        );
        // Every named mask resolves, and the eight race literals are the low eight bits.
        for (literal, expected) in RACE_MASK_NAMES {
            let line = format!("send mass mail {literal} \"s\" \"b\"");
            assert_eq!(
                parse(&line),
                Ok(GmCommand::Send(SendCommand::MassMail {
                    race_mask: expected,
                    mask_name: literal.to_owned(),
                    subject: "s".to_owned(),
                    body: "b".to_owned(),
                })),
                "{line}",
            );
        }
        // Not a number and not a literal: `raceMask` stays 0 and the command fails.
        assert!(matches!(
            parse("send mass mail gnomeling \"s\" \"b\""),
            Err(ParseError::Usage(_))
        ));
        // The refusals the single-target leaves have, on the mass forms too.
        for line in [
            "send mass mail all Hello Body",
            "send mass money all \"s\" \"b\" 0",
            "send mass items all \"s\" \"b\" 2589 1234",
            "send mass wibble all \"s\" \"b\"",
            "send mass",
        ] {
            assert!(matches!(parse(line), Err(ParseError::Usage(_))), "{line}");
        }
    }

    /// All three `.send mass` leaves are `SEC_ADMINISTRATOR`, including `mail` — whose single-target
    /// sibling is the family's one `SEC_MODERATOR` row. Mailing the whole realm is not a moderator's
    /// job.
    /// upstream: classic/src/game/Chat/Chat.cpp `sendMassCommandTable` (:715-717)
    #[test]
    fn every_send_mass_leaf_is_administrator_even_mail() {
        for line in [
            "send mass mail all \"s\" \"b\"",
            "send mass money all \"s\" \"b\" 1",
            "send mass items all \"s\" \"b\" 2589",
        ] {
            assert_eq!(
                parse(line).expect("parses").required_level(),
                security::ADMINISTRATOR,
                "{line}",
            );
        }
    }

    /// `.loot stats` resolves its store token by *prefix*, in upstream's ladder order — so `pi`
    /// beats any other `p` and `dis` beats any other `d`.
    /// upstream: classic/src/game/Chat/Level2.cpp `LootStatsHelper` (:5205-5228)
    #[test]
    fn loot_stats_resolves_its_store_by_prefix() {
        assert_eq!(
            LootStoreKind::from_token("c"),
            Some(LootStoreKind::Creature)
        );
        assert_eq!(
            LootStoreKind::from_token("creature"),
            Some(LootStoreKind::Creature)
        );
        assert_eq!(
            LootStoreKind::from_token("pi"),
            Some(LootStoreKind::Pickpocketing),
            "`pi` must not fall through to any other p-word",
        );
        assert_eq!(
            LootStoreKind::from_token("dis"),
            Some(LootStoreKind::Disenchanting),
        );
        assert_eq!(
            LootStoreKind::from_token("skinning"),
            Some(LootStoreKind::Skinning)
        );
        assert_eq!(LootStoreKind::from_token("wibble"), None);
    }

    /// `.loot stats`'s three argument shapes: bare (a selected creature supplies both), a roll
    /// count alone, and an explicit store/id pair with an optional count. The default is upstream's
    /// `amountOfCheck = 100000`, and `if (amountOfCheck < 1) amountOfCheck = 1`.
    /// upstream: classic/src/game/Chat/Level2.cpp `LootStatsHelper` (:5163)
    #[test]
    fn loot_stats_defers_to_the_selection_when_given_no_store() {
        assert_eq!(
            parse("loot stats"),
            Ok(GmCommand::LootStats {
                store: None,
                id: None,
                rolls: 100_000,
            })
        );
        assert_eq!(
            parse("loot stats 50"),
            Ok(GmCommand::LootStats {
                store: None,
                id: None,
                rolls: 50,
            })
        );
        // A zero roll count is clamped to one, never to zero.
        assert_eq!(
            parse("loot stats 0"),
            Ok(GmCommand::LootStats {
                store: None,
                id: None,
                rolls: 1,
            })
        );
        assert_eq!(
            parse("loot stats c 448"),
            Ok(GmCommand::LootStats {
                store: Some(LootStoreKind::Creature),
                id: Some(448),
                rolls: 100_000,
            })
        );
        assert_eq!(
            parse("loot stats gameobject 3239 200"),
            Ok(GmCommand::LootStats {
                store: Some(LootStoreKind::GameObject),
                id: Some(3239),
                rolls: 200,
            })
        );
        // A store with no id, and an unknown store token.
        assert!(matches!(parse("loot stats c"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("loot stats wibble 1"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(parse("loot"), Err(ParseError::Usage(_))));
    }
}
