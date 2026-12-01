//! Getting a group (design D26): the role / level matcher behind both doors — the meeting-stone
//! queue a bot joins for a dungeon a human waits for, and the `lfg` / `join` / `need <role>` words a
//! human says or whispers to bots — plus the meet-up state a bot keeps while its group gathers at a
//! dungeon's meeting stone.
//!
//! Pure decisions over plain facts; the behaviour modules (`behaviours::maintenance::lfg_join`,
//! `lfg_leave`, `follow_mode::meet_at_meeting_stone`) and the chat commands read the facts off the
//! world and act on the answer.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
//! (`LfgJoinAction`, `LfgLeaveAction`), …/InviteToGroupAction.cpp (`LfgAction`,
//! `JoinGroupAction`, `InviteToGroupAction`), …/AiFactory.cpp `AiFactory::GetPlayerRoles` and
//! …/RandomPlayerbotMgr.cpp `RandomPlayerbotMgr::CheckLfgQueue`.

use playerbot_world::{BotRole, LfgBoard, LfgQueued, MeetingStone, UnitHandle};
use shared::lfg_roles::{
    CLASS_DRUID, CLASS_PALADIN, CLASS_PRIEST, CLASS_SHAMAN, CLASS_WARRIOR, PRIORITY_NORMAL,
    ROLE_DAMAGE, ROLE_HEALER, ROLE_TANK, role_priority, talent_roles,
};

/// The random-bot manager's last read of the meeting-stone queue, published for the in-map bots.
///
/// upstream: the bots read `sRandomPlayerbotMgr.LfgDungeons` and `sWorld.GetLFGQueue()` directly.
/// The manager runs on its own thread here and the bots in their map tasks, so `CheckLfgQueue`
/// republishes its read into this cell and a bot loads the latest one lock-free — the same shape
/// as the auction-house price mirror (`playerbot_host::market`).
pub mod board {
    use std::sync::{Arc, LazyLock};

    use arc_swap::ArcSwap;
    use playerbot_world::LfgBoard;

    static BOARD: LazyLock<ArcSwap<LfgBoard>> =
        LazyLock::new(|| ArcSwap::from_pointee(LfgBoard::default()));

    /// Publish a fresh read of the queue (an atomic store).
    pub fn publish(board: LfgBoard) {
        BOARD.store(Arc::new(board));
    }

    /// The latest published read (empty until the manager's first `CheckLfgQueue`).
    #[must_use]
    pub fn current() -> Arc<LfgBoard> {
        BOARD.load_full()
    }
}

/// `DEFAULT_MAX_LEVEL` — a level-60 requester only takes level-60 bots. upstream:
/// `LfgAction::Execute`'s `requester->GetLevel() == DEFAULT_MAX_LEVEL` gate.
pub const DEFAULT_MAX_LEVEL: u32 = 60;

/// How far apart (levels) a requester and a bot may be for `lfg`. upstream: `LfgAction::Execute`'s
/// `requester->GetLevel() > bot->GetLevel() + 4 || bot->GetLevel() > requester->GetLevel() + 4`.
pub const LFG_LEVEL_SPREAD: u32 = 4;

/// Within this many yards of a meeting stone a requester stands at it (its dungeon is the call's).
pub const AT_STONE_YARDS: f32 = 20.0;

/// The levels a get-a-group call takes: [`LFG_LEVEL_SPREAD`] either side of the requester (only
/// level 60 for a level-60 one), narrowed to the band of the dungeon the call is for — the stone's
/// `minLevel`..`maxLevel`, the core's own rule for who may queue for it.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
/// `LfgAction::Execute` (the ±4 and the level-60 gates) and the dungeon band every bot-side LFG path
/// filters on (`LfgJoinAction`'s `dungeon->minlevel > bot->GetLevel()` /
/// `dungeon->maxlevel < bot->GetLevel()` skips); classic/src/game/LFG `LFGQueue::GetDungeonsForPlayer`
/// (the stone's band). upstream's `LfgAction` names no dungeon, so it never meets the band; a call
/// that names one (design D26) takes only members the dungeon's stone would queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelWindow {
    /// The requester's level.
    pub requester_level: u32,
    /// The dungeon's stone band (`0` = no bound on that side), when the call is for one.
    pub band: Option<(u32, u32)>,
    /// Only the band's top level (see [`Self::for_stone_top`]).
    pub band_top: bool,
}

impl LevelWindow {
    /// A call for no dungeon in particular.
    #[must_use]
    pub const fn of(requester_level: u32) -> Self {
        Self {
            requester_level,
            band: None,
            band_top: false,
        }
    }

    /// A call for the dungeon of `stone` (none: [`Self::of`]).
    #[must_use]
    pub fn for_stone(requester_level: u32, stone: Option<&MeetingStone>) -> Self {
        Self {
            requester_level,
            band: stone.map(|s| (s.min_level, s.max_level)),
            band_top: false,
        }
    }

    /// [`Self::for_stone`], taking only the top of the dungeon's band when `band_top`
    /// (`[playerbots.get_a_group] dungeon_band_top`, a stone with a level cap): the requester's own
    /// level no longer bounds it.
    #[must_use]
    pub fn for_stone_top(
        requester_level: u32,
        stone: Option<&MeetingStone>,
        band_top: bool,
    ) -> Self {
        Self {
            band_top: band_top && stone.is_some_and(|s| s.max_level > 0),
            ..Self::for_stone(requester_level, stone)
        }
    }

    /// The levels a bot logged in for the call may have, `None` when none can.
    #[must_use]
    pub fn login_window(&self) -> Option<(u32, u32)> {
        if self.band_top
            && let Some((_, max)) = self.band
        {
            return Some((max, max));
        }
        let (mut min, mut max) = if self.requester_level == DEFAULT_MAX_LEVEL {
            (DEFAULT_MAX_LEVEL, DEFAULT_MAX_LEVEL)
        } else {
            (
                self.requester_level.saturating_sub(LFG_LEVEL_SPREAD).max(1),
                self.requester_level + LFG_LEVEL_SPREAD,
            )
        };
        if let Some((band_min, band_max)) = self.band {
            if band_min > 0 {
                min = min.max(band_min);
            }
            if band_max > 0 {
                max = max.min(band_max);
            }
        }
        (min <= max).then_some((min, max))
    }

    /// Whether a bot of `level` is close enough to the requester.
    #[must_use]
    pub const fn near_requester(&self, level: u32) -> bool {
        if self.band_top {
            return true;
        }
        if self.requester_level == DEFAULT_MAX_LEVEL {
            return level == DEFAULT_MAX_LEVEL;
        }
        self.requester_level <= level + LFG_LEVEL_SPREAD
            && level <= self.requester_level + LFG_LEVEL_SPREAD
    }

    /// Whether a bot of `level` fits the dungeon's band (any level when the call names none).
    #[must_use]
    pub const fn in_band(&self, level: u32) -> bool {
        match self.band {
            Some((_, max)) if self.band_top => level == max,
            Some((min, max)) => (min == 0 || min <= level) && (max == 0 || level <= max),
            None => true,
        }
    }

    /// Whether a bot of `level` may answer the call.
    #[must_use]
    pub const fn admits(&self, level: u32) -> bool {
        self.near_requester(level) && self.in_band(level)
    }
}

/// The meeting stone a get-a-group call is for: the dungeon it names (`need healer for Deadmines`),
/// else the stone the requester stands at, or whose dungeon's area it stands in (the entrance on
/// the continent, e.g. Westfall's "The Deadmines") — an unnamed one only when its band holds the
/// requester. `requester` is its `(map, x, y, area_id)`.
#[must_use]
pub fn call_stone<'a>(
    stones: &'a [MeetingStone],
    named: Option<&str>,
    requester_level: u32,
    requester: (u32, f32, f32, u32),
) -> Option<&'a MeetingStone> {
    if let Some(typed) = named {
        return stone_named(stones, typed, requester_level);
    }
    let (map, x, y, area) = requester;
    // An unnamed dungeon is the requester's only while it could queue for it itself: a level-10
    // player walking past the Deadmines is not asking for a Deadmines group.
    let queueable = |stone: &&MeetingStone| stone.spawned && stone.serves_level(requester_level);
    stones.iter().filter(queueable).find(|stone| {
        (area != 0 && stone.area_id == area)
            || (stone.map_id == map && (stone.x - x).hypot(stone.y - y) <= AT_STONE_YARDS)
    })
}

/// How long a solo bot waits in the meeting-stone queue before it gives up. upstream:
/// `LfgLeaveAction::isUseful`'s `timeInLFG < 5 * MINUTE * IN_MILLISECONDS`.
pub const LFG_LEAVE_AFTER_MS: u32 = 5 * 60 * 1000;

/// What a bot remembers about getting a group: the dungeon it queued for, and the meet-up it is
/// part of. Survives a map change (the meet-up may cross a sea).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupFinderState {
    /// The meeting-stone area the bot queued for, and when — covers the window before the next
    /// published board shows it queued, and names the dungeon once the queue groups it.
    pub queued: Option<(u32, u64)>,
    /// The dungeon the bot's group is gathering for, once it is grouped with a human.
    pub meet_up: Option<MeetUp>,
    /// The summoning portal the bot last clicked to help a groupmate's summon (a second click
    /// would restart its channel).
    pub helped_portal: Option<UnitHandle>,
}

/// A group gathering at a dungeon's meeting stone.
#[derive(Debug, Clone, PartialEq)]
pub struct MeetUp {
    /// The dungeon (`meetingstone.areaID`).
    pub area_id: u32,
    /// When the bot joined the gathering (server ms) — the summon clock.
    pub since_ms: u64,
    /// The bot cannot get to the stone on its own (no route): it waits to be summoned.
    pub unreachable: bool,
    /// The bot already said it cannot get there.
    pub told_unreachable: bool,
    /// The summon the bot is making, if any.
    pub summon: Option<SummonAttempt>,
    /// Members the bot has summoned (or given up on) this meet-up.
    pub summoned: Vec<UnitHandle>,
    /// The bot has been in a group with a human on this meet-up: the gathering has formed, so a
    /// group without one (the human left, the bot was kicked) ends it at once.
    pub formed: bool,
}

impl MeetUp {
    /// A fresh gathering for `area_id` starting at `now_ms`.
    #[must_use]
    pub fn new(area_id: u32, now_ms: u64) -> Self {
        Self {
            area_id,
            since_ms: now_ms,
            unreachable: false,
            told_unreachable: false,
            summon: None,
            summoned: Vec::new(),
            formed: false,
        }
    }
}

/// One summon in progress at the meeting stone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummonAttempt {
    /// Who is being summoned.
    pub summonee: UnitHandle,
    /// When the stone was last used for them (server ms).
    pub used_at_ms: u64,
    /// Whether the cast has been seen running.
    pub casting_seen: bool,
    /// Refused attempts so far.
    pub refusals: u32,
}

/// The most a summon is retried after the stone refuses it before the bot gives up on that member.
pub const SUMMON_MAX_REFUSALS: u32 = 3;

/// The portal a meeting stone's summon opens (`GAMEOBJECT_TYPE_SUMMONING_RITUAL`, two
/// participants: the user and one groupmate). upstream: spell 23598's `SPELL_EFFECT_SUMMON_OBJECT`
/// (`EffectMiscValue` 179944, "Meeting Stone Summoning Portal").
pub const MEETING_STONE_PORTAL: u32 = 179_944;

/// The portal a warlock's Ritual of Summoning opens (three participants). upstream: spell 698's
/// `SPELL_EFFECT_SUMMON_OBJECT` (`EffectMiscValue` 36727, "Summoning Portal").
pub const RITUAL_PORTAL: u32 = 36_727;

/// Ritual of Summoning. upstream: spell 698 (reagent: one Soul Shard).
pub const RITUAL_OF_SUMMONING: u32 = 698;

/// Soul Shard — Ritual of Summoning's reagent.
pub const SOUL_SHARD: u32 = 6265;

/// The roles a player of `class` with dominant talent tab `tab` plays, as a [`BotRole`] mask.
/// upstream: classic/src/modules/PlayerBots/playerbot/AiFactory.cpp
/// `AiFactory::GetPlayerRoles(cls, tab)` (a feral druid reads as damage, a protection paladin as
/// tank).
#[must_use]
pub fn player_roles(class: u8, tab: u32) -> BotRole {
    match class {
        CLASS_PRIEST => {
            if tab == 2 {
                BotRole::DPS
            } else {
                BotRole::HEAL
            }
        }
        CLASS_SHAMAN => {
            if tab == 2 {
                BotRole::HEAL
            } else {
                BotRole::DPS
            }
        }
        CLASS_WARRIOR => {
            if tab == 2 {
                BotRole::TANK
            } else {
                BotRole::DPS
            }
        }
        CLASS_PALADIN => match tab {
            0 => BotRole::HEAL,
            1 => BotRole::TANK,
            2 => BotRole::DPS,
            _ => BotRole::NONE,
        },
        CLASS_DRUID => match tab {
            2 => BotRole::HEAL,
            0 | 1 => BotRole::DPS,
            _ => BotRole::NONE,
        },
        _ => BotRole::DPS,
    }
}

/// The one LFG role a player counts as: tank before healer before damage.
/// upstream: `IsTank(player, false) ? BOT_ROLE_TANK : IsHeal(player, false) ? BOT_ROLE_HEALER :
/// BOT_ROLE_DPS`.
#[must_use]
pub fn lfg_role_of(role: BotRole) -> u8 {
    if role.is_tank() {
        ROLE_TANK
    } else if role.is_heal() {
        ROLE_HEALER
    } else {
        ROLE_DAMAGE
    }
}

/// The word for an LFG role, as the bots say it. upstream: the `%role` placeholder of
/// `LfgAction::Execute` ("tank" / "healer" / "dps").
#[must_use]
pub fn role_word(role: u8) -> &'static str {
    match role {
        ROLE_TANK => "tank",
        ROLE_HEALER => "healer",
        _ => "dps",
    }
}

/// Why a bot does not join the meeting-stone queue, for the decision trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinRefusal {
    /// `AiPlayerbot.RandomBotJoinLfg` is off.
    Disabled,
    /// The bot serves a human master.
    HumanMaster,
    /// The bot is in a group.
    Grouped,
    /// The bot is in, or queued for, a battleground.
    Battleground,
    /// The bot is dead.
    Dead,
    /// Not a random bot (a player's own character under AI).
    NotFree,
    /// The bot is inside an instance.
    InInstance,
    /// No human of the bot's side waits in the queue.
    NothingWanted,
    /// The bot is already queued.
    AlreadyQueued,
    /// The bot's spec does not fill a role well enough (below `LFG_PRIORITY_NORMAL`).
    WeakRole,
    /// No stone the bot's level fits matches a wanted dungeon it is close enough to.
    NoDungeon,
}

impl std::fmt::Display for JoinRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Disabled => "LFG joining is off",
            Self::HumanMaster => "serving a human master",
            Self::Grouped => "already grouped",
            Self::Battleground => "in a battleground or its queue",
            Self::Dead => "dead",
            Self::NotFree => "not a random bot",
            Self::InInstance => "inside an instance",
            Self::NothingWanted => "no human of my side is queued",
            Self::AlreadyQueued => "already queued",
            Self::WeakRole => "my spec fills no role well enough",
            Self::NoDungeon => "no wanted dungeon fits my level here",
        })
    }
}

/// What [`lfg_join_refusal`] weighs about the bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per `LfgJoinAction::isUseful` gate, mirroring upstream one to one"
)]
pub struct JoinFacts {
    /// `AiPlayerbot.RandomBotJoinLfg`.
    pub enabled: bool,
    /// The bot's master is a human. upstream: `HasRealPlayerMaster`.
    pub human_master: bool,
    /// The bot is grouped.
    pub grouped: bool,
    /// The bot is in a battleground or its queue.
    pub battleground: bool,
    /// The bot is dead.
    pub dead: bool,
    /// The bot is a random bot (not a self-botting human). upstream: `IsFreeBot`.
    pub free: bool,
    /// The bot is on an instanceable map.
    pub in_instance: bool,
    /// The bot's team (`0` Alliance, `1` Horde).
    pub team: u8,
    /// The bot's class.
    pub class: u8,
    /// The bot's dominant talent tab.
    pub tab: u32,
    /// The bot is queued (on the board, or by its own recent join).
    pub queued: bool,
}

/// Whether the bot should join the meeting-stone queue now, `None` = yes. upstream:
/// `LfgJoinAction::isUseful` (`MANGOSBOT_ZERO`). Being mid-teleport is not weighed: a bot is not
/// ticked while it is being teleported.
///
/// upstream reads the spec's roles as one mask and asks `GetPriority` of it, which answers
/// `LFG_PRIORITY_NONE` for any mask that is not a single role — so a feral druid (tank|damage)
/// never queued. Here a mask's priority is its best role's, `UPSTREAM_BUGS.md` U192 (the LFG
/// role-priority gate shuts out every multi-role spec).
#[must_use]
pub fn lfg_join_refusal(facts: &JoinFacts, board: &LfgBoard) -> Option<JoinRefusal> {
    let refusal = if !facts.enabled {
        JoinRefusal::Disabled
    } else if facts.human_master {
        JoinRefusal::HumanMaster
    } else if facts.grouped {
        JoinRefusal::Grouped
    } else if facts.battleground {
        JoinRefusal::Battleground
    } else if facts.dead {
        JoinRefusal::Dead
    } else if !facts.free {
        JoinRefusal::NotFree
    } else if facts.in_instance {
        JoinRefusal::InInstance
    } else if board.wanted_for(facts.team).is_empty() {
        JoinRefusal::NothingWanted
    } else if facts.queued {
        JoinRefusal::AlreadyQueued
    } else if best_role_priority(facts.class, talent_roles(facts.class, facts.tab))
        < PRIORITY_NORMAL
    {
        JoinRefusal::WeakRole
    } else {
        return None;
    };
    Some(refusal)
}

/// The best `LfgRolePriority` of `class` across the roles in `roles`.
fn best_role_priority(class: u8, roles: u8) -> u8 {
    [ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE]
        .into_iter()
        .filter(|&role| roles & role != 0)
        .map(|role| role_priority(class, role))
        .max()
        .unwrap_or(0)
}

/// The meeting stones a bot of `level` standing on `bot_map` (or in a capital) may queue through
/// for the dungeons humans of its side wait for: a stone serving its level, of a wanted dungeon
/// whose human's graveyard is on the bot's map, unless the bot is in a capital. upstream:
/// `LfgJoinAction::JoinLFG` (`GetDungeonsForPlayer` ∩ `LfgDungeons[team]`, the `ClosestGrave`
/// map check); the caller picks one at random.
#[must_use]
pub fn joinable_stones<'a>(
    stones: &'a [MeetingStone],
    wanted: &[playerbot_world::LfgWanted],
    level: u32,
    bot_map: u32,
    in_capital: bool,
) -> Vec<&'a MeetingStone> {
    let mut selected = Vec::new();
    for want in wanted {
        if !(in_capital || bot_map == want.grave_map_id) {
            continue;
        }
        selected.extend(
            stones
                .iter()
                .filter(|stone| stone.area_id == want.area_id && stone.serves_level(level)),
        );
    }
    selected
}

/// Whether a solo-queued bot should leave the queue: it has waited five minutes, is not part of a
/// group whose leader is still queued, and serves no human master. upstream:
/// `LfgLeaveAction::isUseful` (`MANGOSBOT_ZERO`).
#[must_use]
pub fn lfg_leave_useful(
    queued: Option<LfgQueued>,
    leader_queued_for_my_group: bool,
    human_master: bool,
) -> bool {
    let Some(queued) = queued else {
        return false;
    };
    queued.time_in_lfg_ms >= LFG_LEAVE_AFTER_MS && !leader_queued_for_my_group && !human_master
}

/// How many of each role a group of `group_size` takes, overall and per class.
/// upstream: `LfgAction::AllowedClassRoleNr(groupSize)` (`allowedClassNr[0]` is any class).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSlots {
    /// Any-class slots: `[tank, healer, dps]`.
    pub any: [u32; 3],
    /// Per-class caps where the size has one (only the 40-man raid).
    pub per_class: Vec<(u8, [Option<u32>; 3])>,
}

fn role_index(role: u8) -> usize {
    match role {
        ROLE_TANK => 0,
        ROLE_HEALER => 1,
        _ => 2,
    }
}

impl RoleSlots {
    /// The slots a fresh group of `group_size` offers. upstream: `AllowedClassRoleNr(groupSize)`.
    #[must_use]
    pub fn for_size(group_size: u32) -> Self {
        use shared::lfg_roles::{CLASS_HUNTER, CLASS_MAGE, CLASS_ROGUE, CLASS_WARLOCK};
        let any = match group_size {
            5 => [1, 1, 3],
            40 => [4, 16, 20],
            25 => [3, 7, 15],
            20 => [2, 5, 13],
            10 => [2, 3, 5],
            other => [other, other, other],
        };
        let per_class = if group_size == 40 {
            vec![
                (CLASS_PALADIN, [Some(0), Some(4), Some(4)]),
                (CLASS_DRUID, [Some(1), Some(3), Some(1)]),
                (CLASS_SHAMAN, [None, Some(4), Some(4)]),
                (CLASS_PRIEST, [None, Some(11), Some(1)]),
                (CLASS_WARRIOR, [None, None, Some(8)]),
                (CLASS_HUNTER, [None, None, Some(4)]),
                (CLASS_ROGUE, [None, None, Some(6)]),
                (CLASS_MAGE, [None, None, Some(15)]),
                (CLASS_WARLOCK, [None, None, Some(4)]),
            ]
        } else {
            Vec::new()
        };
        Self { any, per_class }
    }

    /// Takes one `role` slot for a member of `class` (never below zero). upstream: the
    /// `allowedClassNr[..][role]--` pair of `AllowedClassRoleNr(player, groupSize)`.
    pub fn take(&mut self, class: u8, role: u8) {
        let idx = role_index(role);
        if let Some(slot) = self.any.get_mut(idx) {
            *slot = slot.saturating_sub(1);
        }
        if let Some((_, caps)) = self.per_class.iter_mut().find(|(c, _)| *c == class)
            && let Some(Some(cap)) = caps.get_mut(idx)
        {
            *cap = cap.saturating_sub(1);
        }
    }

    /// Any-class slots left for `role`.
    #[must_use]
    pub fn left(&self, role: u8) -> u32 {
        self.any.get(role_index(role)).copied().unwrap_or(0)
    }

    /// Whether a member of `class` may still take `role`: an any-class slot is left and, where the
    /// class has a cap, it is not used up. upstream: `LfgAction::Execute`'s two `== 0` refusals.
    #[must_use]
    pub fn admits(&self, class: u8, role: u8) -> bool {
        if self.left(role) == 0 {
            return false;
        }
        let capped_out = self
            .per_class
            .iter()
            .find(|(c, _)| *c == class)
            .and_then(|(_, caps)| caps.get(role_index(role)).copied().flatten())
            == Some(0);
        !capped_out
    }

    /// The roles with any slot left, tank first.
    #[must_use]
    pub fn open_roles(&self) -> Vec<u8> {
        [ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE]
            .into_iter()
            .filter(|&role| self.left(role) > 0)
            .collect()
    }
}

/// One member of the requester's party as `lfg` counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyMember {
    /// The member's class.
    pub class: u8,
    /// The member's LFG role ([`lfg_role_of`]).
    pub role: u8,
}

/// The slots left in the requester's party: a fresh group of `group_size` less every member
/// already in it (the requester alone when ungrouped). upstream:
/// `LfgAction::AllowedClassRoleNr(player, groupSize)` — members are counted by the spec they
/// play (`IsTank` / `IsHeal` with `inGroup = false`).
#[must_use]
pub fn slots_left(group_size: u32, party: &[PartyMember]) -> RoleSlots {
    let mut slots = RoleSlots::for_size(group_size);
    for member in party {
        slots.take(member.class, member.role);
    }
    slots
}

/// The requester's side of an `lfg` request, as [`lfg_answer`] weighs it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools)]
pub struct LfgRequest {
    /// The requester's level.
    pub requester_level: u32,
    /// The size typed after `lfg`, if any.
    pub size: Option<String>,
    /// The requester's party (the requester included), empty when it cannot be read.
    pub party: Vec<PartyMember>,
    /// The requester's group is full.
    pub group_full: bool,
    /// The requester's group is a raid.
    pub group_raid: bool,
    /// The requester is grouped.
    pub grouped: bool,
    /// The band of the dungeon the call is for (see [`LevelWindow`]).
    pub band: Option<(u32, u32)>,
    /// Only the band's top (see [`LevelWindow::for_stone_top`]).
    pub band_top: bool,
}

/// The bot's side of an `lfg` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LfgCandidate {
    /// The bot's level.
    pub level: u32,
    /// The bot's class.
    pub class: u8,
    /// The bot's LFG role.
    pub role: u8,
    /// The bot is in a battleground or its queue.
    pub battleground: bool,
    /// The bot is grouped.
    pub grouped: bool,
    /// The bot serves a human master.
    pub human_master: bool,
}

/// How a bot answers an `lfg` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LfgAnswer {
    /// Join as `role`; `spots_left` of that role remain after it. `convert_to_raid` when the
    /// requester's full party must become a raid first; `leave_first` when the bot must leave its
    /// own group.
    Join {
        /// The role the bot fills.
        role: u8,
        /// That role's slots left once the bot has taken one.
        spots_left: u32,
        /// Turn the requester's party into a raid before inviting.
        convert_to_raid: bool,
        /// The bot leaves its current group first.
        leave_first: bool,
    },
    /// Tell the requester this, and do nothing.
    Tell(&'static str),
    /// Do nothing, silently (the reason is for the decision trace).
    Skip(&'static str),
}

/// The line a bot says when it joins as `role` with `spots_left` more of it open. upstream:
/// `LfgAction::Execute` — "Joining as %role, %spotsleft %role spots left." / "Joining as %role.".
#[must_use]
pub fn joining_line(role: u8, spots_left: u32) -> String {
    let word = role_word(role);
    if spots_left > 0 {
        format!("Joining as {word}, {spots_left} {word} spots left.")
    } else {
        format!("Joining as {word}.")
    }
}

/// Whether a bot answers `lfg` (or `need <role>`, with `only_role`) for a requester, and how.
/// upstream: `LfgAction::Execute`.
///
/// upstream normalises an empty size to `"5"` before its "a raid with no size means 40" branch,
/// so that branch never runs and a raid leader's bare `lfg` is counted as a five-man party (whose
/// slots a raid has long used up) — `UPSTREAM_BUGS.md` U193 (a raid leader's bare `lfg` asks for
/// five).
/// Here a raid's bare `lfg` asks for the 40-man raid.
#[must_use]
pub fn lfg_answer(req: &LfgRequest, bot: &LfgCandidate, only_role: Option<u8>) -> LfgAnswer {
    if bot.battleground {
        return LfgAnswer::Skip("in a battleground or its queue");
    }
    if !req.band_top && req.requester_level == DEFAULT_MAX_LEVEL && bot.level != DEFAULT_MAX_LEVEL {
        return LfgAnswer::Skip("a max-level requester takes only max-level bots");
    }
    let window = LevelWindow {
        requester_level: req.requester_level,
        band: req.band,
        band_top: req.band_top,
    };
    if !window.near_requester(bot.level) {
        return LfgAnswer::Skip("more than 4 levels apart");
    }
    if !window.in_band(bot.level) {
        return LfgAnswer::Skip("my level is outside the dungeon's band");
    }
    let size = match req.size.as_deref() {
        None | Some("") => {
            if req.grouped && req.group_raid {
                40
            } else {
                5
            }
        }
        Some(typed) => match typed.parse::<u32>() {
            Ok(size @ (5 | 10 | 20 | 25 | 40)) => size,
            Ok(_) | Err(_) => {
                return LfgAnswer::Tell(
                    "Unknown group size. Valid sizes for lfg are 40, 25, 20, 10 and 5.",
                );
            }
        },
    };
    let mut convert_to_raid = false;
    if req.grouped && req.group_full {
        if size == 5 || req.group_raid {
            return LfgAnswer::Skip("the requester's group is full");
        }
        convert_to_raid = true;
    }
    if only_role.is_some_and(|wanted| wanted != bot.role) {
        return LfgAnswer::Skip("not the role asked for");
    }
    let slots = slots_left(size, &req.party);
    if !slots.admits(bot.class, bot.role) {
        return LfgAnswer::Skip("my role is already filled");
    }
    if bot.grouped && bot.human_master {
        return LfgAnswer::Skip("serving a human master");
    }
    LfgAnswer::Join {
        role: bot.role,
        spots_left: slots.left(bot.role).saturating_sub(1),
        convert_to_raid,
        leave_first: bot.grouped,
    }
}

/// One meeting-stone queue a human waits in that has too few players to form a group: the bots
/// it still needs, by role (design D26 — the queue "fills missing roles with level-appropriate
/// bots"; upstream counts on a large enough random-bot pool being online).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueShortfall {
    /// The waiting human (low guid; the lowest when several share the queue).
    pub human: u32,
    /// Their side (`0` Alliance, `1` Horde).
    pub team: u8,
    /// The dungeon queued for.
    pub area_id: u32,
    /// The roles to log bots in for, tank first.
    pub roles: Vec<u8>,
}

/// Five players make a meeting-stone group. upstream: `LFGQueue::m_groupSize`.
const STONE_GROUP_SIZE: usize = 5;

/// The queues a human waits in that cannot form a group yet, and the roles they lack: solo
/// queues per side and dungeon (five players needed; no tank / healer among them is a tank /
/// healer short, the rest damage), and each queued party (its open roles, then damage, up to
/// five).
#[must_use]
pub fn queue_shortfalls(rows: &[playerbot_world::LfgQueueEntry]) -> Vec<QueueShortfall> {
    use std::collections::BTreeMap;
    let mut solo: BTreeMap<(u8, u32), Vec<&playerbot_world::LfgQueueEntry>> = BTreeMap::new();
    let mut parties: BTreeMap<(u8, u32, u32), Vec<&playerbot_world::LfgQueueEntry>> =
        BTreeMap::new();
    for row in rows {
        if row.grouped {
            // A queued party's members share its open roles; its lowest guid stands for it.
            parties
                .entry((row.team_id, row.area_id, u32::from(row.roles)))
                .or_default()
                .push(row);
        } else {
            solo.entry((row.team_id, row.area_id))
                .or_default()
                .push(row);
        }
    }
    let mut out = Vec::new();
    for ((team, area_id), queued) in solo {
        let Some(human) = queued.iter().filter(|r| !r.is_bot).map(|r| r.guid).min() else {
            continue;
        };
        let missing = STONE_GROUP_SIZE.saturating_sub(queued.len());
        let has = |role: u8| queued.iter().any(|r| r.roles & role != 0);
        let roles = fill_roles(!has(ROLE_TANK), !has(ROLE_HEALER), missing);
        if !roles.is_empty() {
            out.push(QueueShortfall {
                human,
                team,
                area_id,
                roles,
            });
        }
    }
    for ((team, area_id, open), members) in parties {
        let Some(human) = members.iter().filter(|r| !r.is_bot).map(|r| r.guid).min() else {
            continue;
        };
        let missing = STONE_GROUP_SIZE.saturating_sub(members.len());
        let open = u8::try_from(open).unwrap_or(0);
        let roles = fill_roles(open & ROLE_TANK != 0, open & ROLE_HEALER != 0, missing);
        if !roles.is_empty() {
            out.push(QueueShortfall {
                human,
                team,
                area_id,
                roles,
            });
        }
    }
    out
}

/// `missing` roles: a tank and a healer first when wanted, the rest damage.
fn fill_roles(tank: bool, healer: bool, missing: usize) -> Vec<u8> {
    let mut roles = Vec::with_capacity(missing);
    if tank {
        roles.push(ROLE_TANK);
    }
    if healer {
        roles.push(ROLE_HEALER);
    }
    while roles.len() < missing {
        roles.push(ROLE_DAMAGE);
    }
    roles.truncate(missing);
    roles
}

/// The spawned meeting stone of dungeon `area_id`, if any (a few dungeons have a second stone
/// template that is never spawned).
#[must_use]
pub fn stone_for(stones: &[MeetingStone], area_id: u32) -> Option<&MeetingStone> {
    stones
        .iter()
        .find(|stone| stone.area_id == area_id && stone.spawned)
}

/// The meeting stone whose dungeon `typed` names and whose band holds `level` — the target of
/// `need <role> for <dungeon>`. A name matching several stones (Blackrock Spire's two) prefers one
/// serving the level.
#[must_use]
pub fn stone_named<'a>(
    stones: &'a [MeetingStone],
    typed: &str,
    level: u32,
) -> Option<&'a MeetingStone> {
    let mut named = stones
        .iter()
        .filter(|stone| stone.spawned && stone.is_named(typed));
    let first = named.clone().next()?;
    Some(
        named
            .find(|stone| stone.serves_level(level))
            .unwrap_or(first),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::LfgWanted;
    use shared::lfg_roles::{CLASS_MAGE, CLASS_ROGUE};

    fn stone(
        area_id: u32,
        min_level: u32,
        max_level: u32,
        map_id: u32,
        name: &str,
    ) -> MeetingStone {
        MeetingStone {
            area_id,
            min_level,
            max_level,
            name: name.to_owned(),
            map_id,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            spawned: true,
        }
    }

    fn free_bot() -> JoinFacts {
        JoinFacts {
            enabled: true,
            human_master: false,
            grouped: false,
            battleground: false,
            dead: false,
            free: true,
            in_instance: false,
            team: 0,
            class: CLASS_MAGE,
            tab: 0,
            queued: false,
        }
    }

    fn board_wanting(area_id: u32, grave_map_id: u32) -> LfgBoard {
        LfgBoard {
            wanted: [
                vec![LfgWanted {
                    area_id,
                    grave_map_id,
                }],
                Vec::new(),
            ],
            ..LfgBoard::default()
        }
    }

    #[test]
    fn a_free_bot_joins_only_when_a_human_of_its_side_waits() {
        let board = board_wanting(1581, 0);
        assert_eq!(lfg_join_refusal(&free_bot(), &board), None);
        let horde = JoinFacts {
            team: 1,
            ..free_bot()
        };
        assert_eq!(
            lfg_join_refusal(&horde, &board),
            Some(JoinRefusal::NothingWanted)
        );
    }

    #[test]
    fn each_join_gate_refuses_with_its_reason() {
        let board = board_wanting(1581, 0);
        let cases = [
            (
                JoinFacts {
                    enabled: false,
                    ..free_bot()
                },
                JoinRefusal::Disabled,
            ),
            (
                JoinFacts {
                    human_master: true,
                    ..free_bot()
                },
                JoinRefusal::HumanMaster,
            ),
            (
                JoinFacts {
                    grouped: true,
                    ..free_bot()
                },
                JoinRefusal::Grouped,
            ),
            (
                JoinFacts {
                    battleground: true,
                    ..free_bot()
                },
                JoinRefusal::Battleground,
            ),
            (
                JoinFacts {
                    dead: true,
                    ..free_bot()
                },
                JoinRefusal::Dead,
            ),
            (
                JoinFacts {
                    free: false,
                    ..free_bot()
                },
                JoinRefusal::NotFree,
            ),
            (
                JoinFacts {
                    in_instance: true,
                    ..free_bot()
                },
                JoinRefusal::InInstance,
            ),
            (
                JoinFacts {
                    queued: true,
                    ..free_bot()
                },
                JoinRefusal::AlreadyQueued,
            ),
            // A shadow priest's damage priority is LOW.
            (
                JoinFacts {
                    class: CLASS_PRIEST,
                    tab: 2,
                    ..free_bot()
                },
                JoinRefusal::WeakRole,
            ),
        ];
        for (facts, want) in cases {
            assert_eq!(lfg_join_refusal(&facts, &board), Some(want), "{facts:?}");
        }
    }

    /// upstream asks `GetPriority` of the whole tank|damage mask a feral druid reads as and gets
    /// NONE; its best role (tank, NORMAL) is what counts here.
    #[test]
    fn a_feral_druid_is_not_shut_out_by_its_two_role_mask() {
        let board = board_wanting(1581, 0);
        let feral = JoinFacts {
            class: CLASS_DRUID,
            tab: 1,
            ..free_bot()
        };
        assert_eq!(lfg_join_refusal(&feral, &board), None);
    }

    #[test]
    fn only_stones_of_wanted_dungeons_serving_the_level_on_the_humans_continent_qualify() {
        let stones = [
            stone(1581, 17, 26, 0, "The Deadmines"),
            stone(717, 24, 32, 0, "The Stockade"),
            stone(718, 17, 24, 1, "Wailing Caverns"),
        ];
        let wanted = [
            LfgWanted {
                area_id: 1581,
                grave_map_id: 0,
            },
            LfgWanted {
                area_id: 718,
                grave_map_id: 1,
            },
        ];
        // On Eastern Kingdoms at 20: Deadmines (its human is on map 0); not Wailing Caverns.
        let picked: Vec<u32> = joinable_stones(&stones, &wanted, 20, 0, false)
            .iter()
            .map(|s| s.area_id)
            .collect();
        assert_eq!(picked, vec![1581]);
        // Too low for both bands.
        assert!(joinable_stones(&stones, &wanted, 12, 0, false).is_empty());
        // In a capital any continent's human counts.
        let picked: Vec<u32> = joinable_stones(&stones, &wanted, 20, 0, true)
            .iter()
            .map(|s| s.area_id)
            .collect();
        assert_eq!(picked, vec![1581, 718]);
    }

    #[test]
    fn a_solo_bot_leaves_the_queue_after_five_minutes_unless_kept() {
        let waited = |ms| {
            Some(LfgQueued {
                area_id: 1581,
                time_in_lfg_ms: ms,
                grouped: false,
            })
        };
        assert!(!lfg_leave_useful(None, false, false));
        assert!(!lfg_leave_useful(
            waited(LFG_LEAVE_AFTER_MS - 1),
            false,
            false
        ));
        assert!(lfg_leave_useful(waited(LFG_LEAVE_AFTER_MS), false, false));
        assert!(!lfg_leave_useful(waited(LFG_LEAVE_AFTER_MS), true, false));
        assert!(!lfg_leave_useful(waited(LFG_LEAVE_AFTER_MS), false, true));
    }

    fn row(guid: u32, is_bot: bool, roles: u8, grouped: bool) -> playerbot_world::LfgQueueEntry {
        playerbot_world::LfgQueueEntry {
            guid,
            team_id: 0,
            area_id: 1581,
            is_bot,
            grouped,
            roles,
            time_in_lfg_ms: 0,
            grave_map_id: 0,
        }
    }

    #[test]
    fn a_human_alone_in_a_stone_queue_is_four_short_tank_and_healer_first() {
        let rows = [
            row(7, false, ROLE_DAMAGE, false),
            row(9, true, ROLE_DAMAGE, false),
        ];
        assert_eq!(
            queue_shortfalls(&rows),
            vec![QueueShortfall {
                human: 7,
                team: 0,
                area_id: 1581,
                roles: vec![ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE],
            }]
        );
        // A full queue, or one with no human, needs nobody.
        let full = [
            row(7, false, ROLE_DAMAGE, false),
            row(8, true, ROLE_TANK, false),
            row(9, true, ROLE_HEALER, false),
            row(10, true, ROLE_DAMAGE, false),
            row(11, true, ROLE_DAMAGE, false),
        ];
        assert!(queue_shortfalls(&full).is_empty());
        // A queued tank: a healer and damage are short, no second tank.
        let with_tank = [
            row(7, false, ROLE_DAMAGE, false),
            row(8, true, ROLE_TANK, false),
        ];
        assert_eq!(
            queue_shortfalls(&with_tank)
                .first()
                .map(|s| s.roles.clone()),
            Some(vec![ROLE_HEALER, ROLE_DAMAGE, ROLE_DAMAGE])
        );
        assert!(queue_shortfalls(&[row(9, true, ROLE_DAMAGE, false)]).is_empty());
    }

    #[test]
    fn a_queued_party_is_short_its_open_roles() {
        let open = ROLE_HEALER | ROLE_DAMAGE;
        let rows = [
            row(7, false, open, true),
            row(8, true, open, true),
            row(9, true, open, true),
        ];
        assert_eq!(
            queue_shortfalls(&rows).first().map(|s| s.roles.clone()),
            Some(vec![ROLE_HEALER, ROLE_DAMAGE])
        );
    }

    #[test]
    fn spec_roles_follow_the_factory_table() {
        assert_eq!(player_roles(CLASS_WARRIOR, 2), BotRole::TANK);
        assert_eq!(player_roles(CLASS_WARRIOR, 0), BotRole::DPS);
        assert_eq!(player_roles(CLASS_PALADIN, 1), BotRole::TANK);
        assert_eq!(player_roles(CLASS_PALADIN, 0), BotRole::HEAL);
        assert_eq!(player_roles(CLASS_PRIEST, 1), BotRole::HEAL);
        assert_eq!(player_roles(CLASS_PRIEST, 2), BotRole::DPS);
        assert_eq!(player_roles(CLASS_DRUID, 1), BotRole::DPS);
        assert_eq!(player_roles(CLASS_DRUID, 2), BotRole::HEAL);
        assert_eq!(player_roles(CLASS_ROGUE, 0), BotRole::DPS);
    }

    fn request(level: u32, party: &[(u8, u8)]) -> LfgRequest {
        LfgRequest {
            requester_level: level,
            size: None,
            party: party
                .iter()
                .map(|&(class, role)| PartyMember { class, role })
                .collect(),
            group_full: false,
            group_raid: false,
            grouped: party.len() > 1,
            band: None,
            band_top: false,
        }
    }

    fn candidate(level: u32, class: u8, role: u8) -> LfgCandidate {
        LfgCandidate {
            level,
            class,
            role,
            battleground: false,
            grouped: false,
            human_master: false,
        }
    }

    #[test]
    fn a_bot_of_an_open_role_joins_and_says_how_many_are_left() {
        // A lone mage asks: a tank fills the one tank slot; a rogue takes one of the two dps left.
        let req = request(20, &[(CLASS_MAGE, ROLE_DAMAGE)]);
        let tank = lfg_answer(&req, &candidate(20, CLASS_WARRIOR, ROLE_TANK), None);
        assert_eq!(
            tank,
            LfgAnswer::Join {
                role: ROLE_TANK,
                spots_left: 0,
                convert_to_raid: false,
                leave_first: false
            }
        );
        let rogue = lfg_answer(&req, &candidate(22, CLASS_ROGUE, ROLE_DAMAGE), None);
        assert!(matches!(
            rogue,
            LfgAnswer::Join {
                role: ROLE_DAMAGE,
                spots_left: 1,
                ..
            }
        ));
        assert_eq!(
            joining_line(ROLE_DAMAGE, 1),
            "Joining as dps, 1 dps spots left."
        );
        assert_eq!(joining_line(ROLE_TANK, 0), "Joining as tank.");
    }

    #[test]
    fn a_filled_role_a_level_gap_and_the_wrong_role_are_skipped() {
        let req = request(20, &[(CLASS_MAGE, ROLE_DAMAGE), (CLASS_WARRIOR, ROLE_TANK)]);
        assert!(matches!(
            lfg_answer(&req, &candidate(20, CLASS_PALADIN, ROLE_TANK), None),
            LfgAnswer::Skip(_)
        ));
        assert!(matches!(
            lfg_answer(&req, &candidate(25, CLASS_PRIEST, ROLE_HEALER), None),
            LfgAnswer::Skip("more than 4 levels apart")
        ));
        assert!(matches!(
            lfg_answer(&req, &candidate(15, CLASS_PRIEST, ROLE_HEALER), None),
            LfgAnswer::Skip("more than 4 levels apart")
        ));
        assert!(matches!(
            lfg_answer(&req, &candidate(16, CLASS_PRIEST, ROLE_HEALER), None),
            LfgAnswer::Join { .. }
        ));
        assert!(matches!(
            lfg_answer(
                &req,
                &candidate(20, CLASS_PRIEST, ROLE_HEALER),
                Some(ROLE_DAMAGE)
            ),
            LfgAnswer::Skip("not the role asked for")
        ));
        assert!(matches!(
            lfg_answer(
                &req,
                &candidate(20, CLASS_PRIEST, ROLE_HEALER),
                Some(ROLE_HEALER)
            ),
            LfgAnswer::Join { .. }
        ));
    }

    #[test]
    fn a_bad_size_is_told_and_a_full_party_converts_only_for_a_raid_size() {
        let mut req = request(20, &[(CLASS_MAGE, ROLE_DAMAGE)]);
        req.size = Some("7".to_owned());
        assert!(matches!(
            lfg_answer(&req, &candidate(20, CLASS_WARRIOR, ROLE_TANK), None),
            LfgAnswer::Tell(_)
        ));
        let mut full = request(
            20,
            &[
                (CLASS_MAGE, ROLE_DAMAGE),
                (CLASS_WARRIOR, ROLE_TANK),
                (CLASS_PRIEST, ROLE_HEALER),
                (CLASS_ROGUE, ROLE_DAMAGE),
                (CLASS_ROGUE, ROLE_DAMAGE),
            ],
        );
        full.group_full = true;
        assert!(matches!(
            lfg_answer(&full, &candidate(20, CLASS_MAGE, ROLE_DAMAGE), None),
            LfgAnswer::Skip("the requester's group is full")
        ));
        full.size = Some("10".to_owned());
        assert!(matches!(
            lfg_answer(&full, &candidate(20, CLASS_MAGE, ROLE_DAMAGE), None),
            LfgAnswer::Join {
                convert_to_raid: true,
                ..
            }
        ));
    }

    /// upstream turns an empty size into "5" before its raid branch, so a raid's bare `lfg` is
    /// counted against five slots; here it asks for the raid.
    #[test]
    fn a_raid_leaders_bare_lfg_asks_for_the_raid_not_five() {
        let mut raid = request(
            60,
            &[
                (CLASS_WARRIOR, ROLE_TANK),
                (CLASS_PRIEST, ROLE_HEALER),
                (CLASS_MAGE, ROLE_DAMAGE),
                (CLASS_MAGE, ROLE_DAMAGE),
                (CLASS_MAGE, ROLE_DAMAGE),
                (CLASS_ROGUE, ROLE_DAMAGE),
            ],
        );
        raid.group_raid = true;
        assert!(matches!(
            lfg_answer(&raid, &candidate(60, CLASS_ROGUE, ROLE_DAMAGE), None),
            LfgAnswer::Join { .. }
        ));
    }

    #[test]
    fn a_call_for_a_dungeon_takes_only_levels_inside_its_band() {
        // A level-20 human asking for the Deadmines (17-26): four levels either side, inside the band.
        let window = LevelWindow::for_stone(20, Some(&stone(1581, 17, 26, 0, "The Deadmines")));
        assert!(!window.admits(16), "below the stone's band");
        assert!(window.admits(17) && window.admits(24));
        assert!(!window.admits(25), "more than four levels up");
        assert!(
            LevelWindow::of(20).admits(16),
            "no dungeon: four levels either side"
        );
        let mut req = request(20, &[]);
        req.band = Some((17, 26));
        assert_eq!(
            lfg_answer(&req, &candidate(16, CLASS_MAGE, ROLE_DAMAGE), None),
            LfgAnswer::Skip("my level is outside the dungeon's band")
        );
    }

    #[test]
    fn the_call_is_for_the_dungeon_named_or_the_one_the_requester_stands_at() {
        let mut deadmines = stone(1581, 17, 26, 0, "The Deadmines");
        deadmines.x = 100.0;
        let stones = [deadmines, stone(718, 17, 24, 1, "Wailing Caverns")];
        let named = call_stone(&stones, Some("Wailing Caverns"), 20, (0, 0.0, 0.0, 0));
        assert_eq!(named.map(|s| s.area_id), Some(718));
        let at_stone = call_stone(&stones, None, 20, (0, 110.0, 0.0, 40));
        assert_eq!(at_stone.map(|s| s.area_id), Some(1581));
        let in_area = call_stone(&stones, None, 20, (0, 900.0, 0.0, 1581));
        assert_eq!(in_area.map(|s| s.area_id), Some(1581));
        assert!(call_stone(&stones, None, 20, (0, 900.0, 0.0, 40)).is_none());
        assert!(
            call_stone(&stones, None, 10, (0, 110.0, 0.0, 1581)).is_none(),
            "a requester the stone would not queue is not asking for its dungeon"
        );
    }

    #[test]
    fn a_max_level_requester_takes_only_max_level_bots() {
        let req = request(60, &[(CLASS_MAGE, ROLE_DAMAGE)]);
        assert!(matches!(
            lfg_answer(&req, &candidate(59, CLASS_WARRIOR, ROLE_TANK), None),
            LfgAnswer::Skip(_)
        ));
    }

    #[test]
    fn the_forty_man_caps_hold_per_class() {
        let mut slots = RoleSlots::for_size(40);
        assert!(
            !slots.admits(CLASS_PALADIN, ROLE_TANK),
            "no paladin tanks in a raid"
        );
        assert!(slots.admits(CLASS_DRUID, ROLE_TANK));
        slots.take(CLASS_DRUID, ROLE_TANK);
        assert!(!slots.admits(CLASS_DRUID, ROLE_TANK), "one druid tank");
        assert!(slots.admits(CLASS_WARRIOR, ROLE_TANK));
    }

    #[test]
    fn a_typed_dungeon_finds_its_stone_by_name() {
        let stones = [
            stone(1581, 17, 26, 0, "The Deadmines"),
            stone(1583, 55, 60, 0, "Blackrock Spire"),
            stone(1583, 55, 60, 0, "Blackrock Spire"),
        ];
        assert_eq!(
            stone_named(&stones, "deadmines", 20).map(|s| s.area_id),
            Some(1581)
        );
        assert_eq!(
            stone_named(&stones, "The Deadmines", 20).map(|s| s.area_id),
            Some(1581)
        );
        assert_eq!(
            stone_named(&stones, "blackrock", 58).map(|s| s.area_id),
            Some(1583)
        );
        assert!(stone_named(&stones, "molten core", 60).is_none());
    }
}
