//! Battleground matchmaking: the cross-map queue that brackets players by battleground and level
//! and pops a match once both factions field enough players.
//!
//! This is the queue half of the battleground subsystem (the lifecycle — porting the matched
//! players into a fresh battleground instance map, running the match, scoring and rewarding — builds
//! on top, reusing the instancing transfer). A battleground is an instanceable map
//! (`instance_type 3`), so a popped match allocates a private instance exactly like a dungeon.
//!
//! upstream: `classic/src/game/BattleGround/BattleGroundQueue.cpp` (`BattleGroundQueue`) +
//! `BattleGroundMgr.cpp` (the type→map table) + `battleground_template`.

use std::collections::{BTreeSet, HashMap};

use db::PgPool;
use shared::ObjectGuid;

use crate::loot::LootStore;

/// A battleground type, keyed by `battleground_template.id`. upstream: `BattleGroundTypeId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BattlegroundType {
    /// Alterac Valley (`id 1`, map 30).
    AlteracValley,
    /// Warsong Gulch (`id 2`, map 489).
    WarsongGulch,
    /// Arathi Basin (`id 3`, map 529).
    ArathiBasin,
}

impl BattlegroundType {
    /// The battleground's display name, as `BattleGround::GetName` returns it for the realm-wide
    /// start announcement. upstream: the `m_Name` each `BattleGround*` subclass sets in its
    /// constructor.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            BattlegroundType::AlteracValley => "Alterac Valley",
            BattlegroundType::WarsongGulch => "Warsong Gulch",
            BattlegroundType::ArathiBasin => "Arathi Basin",
        }
    }

    /// The `battleground_template.id`. upstream: `BattleGroundTypeId`.
    #[must_use]
    pub const fn id(self) -> u32 {
        match self {
            BattlegroundType::AlteracValley => 1,
            BattlegroundType::WarsongGulch => 2,
            BattlegroundType::ArathiBasin => 3,
        }
    }

    /// The wire map id the battleground runs on. upstream: `BattleGroundMgr::CreateBattleGround`'s
    /// per-type `bg->SetMapId`.
    #[must_use]
    pub const fn map_id(self) -> u32 {
        match self {
            BattlegroundType::AlteracValley => 30,
            BattlegroundType::WarsongGulch => 489,
            BattlegroundType::ArathiBasin => 529,
        }
    }

    /// The minimum players per team for a match (the classic `battleground_template.minplayersperteam`
    /// values, fixed data). Used by the running match for the premature-finish trigger. upstream:
    /// `battleground_template.minPlayersPerTeam` / `BattleGround::GetMinPlayersPerTeam`.
    #[must_use]
    pub const fn min_per_team(self) -> u32 {
        match self {
            BattlegroundType::AlteracValley => 20,
            BattlegroundType::WarsongGulch => 5,
            BattlegroundType::ArathiBasin => 8,
        }
    }

    /// The type for a `battleground_template.id`, if it is a queued battleground.
    #[must_use]
    pub const fn from_id(id: u32) -> Option<Self> {
        match id {
            1 => Some(BattlegroundType::AlteracValley),
            2 => Some(BattlegroundType::WarsongGulch),
            3 => Some(BattlegroundType::ArathiBasin),
            _ => None,
        }
    }

    /// The type for a wire map id (the join opcode carries the battleground's map), if any.
    #[must_use]
    pub const fn from_map_id(map_id: u32) -> Option<Self> {
        match map_id {
            30 => Some(BattlegroundType::AlteracValley),
            489 => Some(BattlegroundType::WarsongGulch),
            529 => Some(BattlegroundType::ArathiBasin),
            _ => None,
        }
    }
}

/// A faction's start spawn in a battleground: `(map, x, y, z, orientation)`, resolved from
/// `world_safe_locs`. upstream: the `WorldSafeLocsEntry` an `AllianceStartLoc`/`HordeStartLoc` points
/// at.
pub type StartLoc = (u32, f32, f32, f32, f32);

/// One `battleground_template` row: the team-size and level limits a battleground enforces, plus the
/// two faction start spawns. upstream: `BattleGroundMgr::CreateBattleGroundData` /
/// `battleground_template`.
#[derive(Debug, Clone, Copy)]
pub struct BattlegroundTemplate {
    /// Minimum players per team before a match can pop. upstream: `MinPlayersPerTeam`.
    pub min_per_team: u32,
    /// Maximum players per team. upstream: `MaxPlayersPerTeam`.
    pub max_per_team: u32,
    /// Lowest character level allowed. upstream: `m_LevelMin`.
    pub min_level: u8,
    /// Highest character level allowed. upstream: `m_LevelMax`.
    pub max_level: u8,
    /// Where the alliance team spawns. upstream: `AllianceStartLoc` → `WorldSafeLocsEntry`.
    pub alliance_start: StartLoc,
    /// Where the horde team spawns. upstream: `HordeStartLoc` → `WorldSafeLocsEntry`.
    pub horde_start: StartLoc,
    /// The `reference_loot_template` id the stripped-insignia loot rolls from (`0` = none — WSG/AB
    /// give honor only, AV yields insignia items). upstream:
    /// `BattleGround::GetPlayerSkinRefLootId` / `battleground_template.PlayerSkinReflootId`.
    pub player_skin_ref_loot_id: u32,
}

impl BattlegroundTemplate {
    /// The start spawn for `alliance` (else horde).
    #[must_use]
    pub fn start_loc(&self, alliance: bool) -> StartLoc {
        if alliance {
            self.alliance_start
        } else {
            self.horde_start
        }
    }
}

/// Loads `battleground_template`, keyed by [`BattlegroundType`], resolving each faction's start
/// spawn from `world_safe_locs`. Rows whose id is not a queued battleground type are skipped.
/// upstream: `BattleGroundMgr::CreateInitialBattleGrounds`.
///
/// A `PlayerSkinReflootId` that `reference_loot_template` does not define is reported and reset to
/// `0`, so a stripped insignia yields nothing rather than rolling a template that is not there; the
/// ids that survive are the reference ids nothing in the loot tables reaches, and they are handed
/// to [`LootStore::check_reference_templates`](crate::loot::LootStore::check_reference_templates)
/// so it does not call them useless. On the live DB that is exactly reference id 1 — the one id the
/// whole reference sweep would otherwise misreport.
///
/// upstream: `BattleGroundMgr::CreateInitialBattleGrounds` (BattleGroundMgr.cpp:512) →
/// `LootMgr::ExistsRefLootTemplate`, whose surviving ids become `m_usedRefloot`
/// (`BattleGroundMgr::GetUsedRefLootIds`).
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_battleground_templates(
    pool: &PgPool,
    loot: &LootStore,
) -> Result<HashMap<BattlegroundType, BattlegroundTemplate>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT t.id, t.minplayersperteam, t.maxplayersperteam, t.minlvl, t.maxlvl, \
                t.playerskinreflootid, \
                a.map AS amap, a.x AS ax, a.y AS ay, a.z AS az, a.o AS ao, \
                h.map AS hmap, h.x AS hx, h.y AS hy, h.z AS hz, h.o AS ho \
         FROM vanilla.battleground_template t \
         JOIN vanilla.world_safe_locs a ON a.id = t.alliancestartloc \
         JOIN vanilla.world_safe_locs h ON h.id = t.hordestartloc"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let bg_type = BattlegroundType::from_id(u32::try_from(row.id).ok()?)?;
            let mut player_skin_ref_loot_id =
                u32::try_from(row.playerskinreflootid).unwrap_or_default();
            if player_skin_ref_loot_id != 0
                && !loot.exists_ref_loot_template(player_skin_ref_loot_id)
            {
                // Upstream logs this *after* zeroing the local, so its message always names refloot
                // id 0 — see `docs/porting/UPSTREAM_BUGS.md`. The real id is far more useful.
                tracing::error!(
                    battleground = row.id,
                    refloot = player_skin_ref_loot_id,
                    "battleground_template names a nonexistent refloot id; setting it to 0"
                );
                player_skin_ref_loot_id = 0;
            }
            Some((
                bg_type,
                BattlegroundTemplate {
                    min_per_team: u32::try_from(row.minplayersperteam).unwrap_or(0),
                    max_per_team: u32::try_from(row.maxplayersperteam).unwrap_or(0),
                    min_level: u8::try_from(row.minlvl).unwrap_or(0),
                    max_level: u8::try_from(row.maxlvl).unwrap_or(0),
                    alliance_start: (
                        u32::try_from(row.amap).unwrap_or(0),
                        row.ax,
                        row.ay,
                        row.az,
                        row.ao,
                    ),
                    horde_start: (
                        u32::try_from(row.hmap).unwrap_or(0),
                        row.hx,
                        row.hy,
                        row.hz,
                        row.ho,
                    ),
                    player_skin_ref_loot_id,
                },
            ))
        })
        .collect())
}

/// The `reference_loot_template` ids the battleground templates claim, which no loot table row
/// reaches. upstream: `BattleGroundMgr::GetUsedRefLootIds` (`m_usedRefloot`).
#[must_use]
pub fn used_ref_loot_ids<S: std::hash::BuildHasher>(
    templates: &HashMap<BattlegroundType, BattlegroundTemplate, S>,
) -> BTreeSet<u32> {
    templates
        .values()
        .map(|template| template.player_skin_ref_loot_id)
        .filter(|&id| id != 0)
        .collect()
}

/// The highest bracket index, `BG_BRACKET_ID_LAST`: every level at or above `min_level + 50` shares
/// it. upstream: `BattleGround.h` `BG_BRACKET_ID_LAST = 5`.
const BRACKET_ID_LAST: u8 = 5;

/// The level bracket a character queues in, **relative to the battleground's own `min_level`**:
/// `(level - min_level) / 10`, clamped to [`BRACKET_ID_LAST`]. Only same-bracket players are matched.
/// This is BG-relative, not absolute — Warsong (min 10) brackets 10-19/20-29/…, while Alterac Valley
/// (min 51) puts all of 51-60 in bracket 0, so a level-60 and a level-51 queue together. upstream:
/// `BattleGroundMgr::GetBattleGroundBracketIdFromLevel` (`(playerLevel - bg->GetMinLevel()) / 10`).
#[must_use]
pub fn bracket_of(level: u8, min_level: u8) -> u8 {
    (level.saturating_sub(min_level) / 10).min(BRACKET_ID_LAST)
}

/// A battleground request routed from the session to the world-scoped queue. upstream: the
/// `WorldSession` battleground opcode handlers.
#[derive(Debug, Clone, Copy)]
pub enum BgRequest {
    /// `CMSG_BATTLEMASTER_JOIN` — queue for `bg_type`.
    Join {
        /// The battleground the player asked to queue for.
        bg_type: BattlegroundType,
        /// Whether the client pressed "join as group" (the leader queues the whole party).
        /// upstream: the `joinAsGroup` flag of `HandleBattlemasterJoinOpcode`.
        as_group: bool,
        /// Low client-visible instance id selected in the list, or 0 for First Available.
        client_instance_id: u32,
    },
    /// `CMSG_LEAVE_BATTLEFIELD` — leave the queue (and any pending invitation).
    Leave,
    /// `CMSG_BATTLEFIELD_STATUS` — the client polled for a refresh; re-send the player's current
    /// queued/invited/in-progress status for every battleground they have a slot in.
    StatusPoll,
    /// Build the running-instance list for the player's bracket.
    List {
        /// Battleground type being listed.
        bg_type: BattlegroundType,
        /// Battlemaster guid for a gossip-open list, or zero for the PvP UI request.
        battlemaster_guid: u64,
        /// Whether this is a battlemaster's hello, which refuses a player outside the
        /// battleground's level range with a notification instead of the list (the PvP frame's
        /// `CMSG_BATTLEFIELD_LIST` has no such gate). upstream:
        /// `HandleBattlemasterHelloOpcode`'s `GetBGAccessByLevel` refusal.
        battlemaster_hello: bool,
    },
    /// `CMSG_BATTLEFIELD_PORT` — accept (`true`, port into the instance) or decline the invitation.
    Port {
        /// The battleground the invitation is for.
        bg_type: BattlegroundType,
        /// Whether the player accepted the port.
        accept: bool,
    },
}

/// A player waiting in the battleground queue. upstream: a `BattleGroundQueue` `PlayerQueueInfo`.
#[derive(Debug, Clone, Copy)]
pub struct BgQueuedPlayer {
    /// The queued player.
    pub guid: ObjectGuid,
    /// Whether the player is alliance (else horde) — only opposing factions fill the two sides.
    pub alliance: bool,
    /// The player's level (sets the bracket).
    pub level: u8,
    /// The party leader when this player queued as a group. Adjacent rows with the same value are
    /// one indivisible matchmaking unit. upstream: `GroupQueueInfo::players`.
    pub group: Option<ObjectGuid>,
    /// Requested running client instance, or zero for First Available.
    pub client_instance_id: u32,
    /// When this player's queue group was added. Every member of one joined party carries the same
    /// instant. upstream: classic/src/game/BattleGround/BattleGroundQueue.h `GroupQueueInfo::joinTime`.
    pub joined_at: std::time::Instant,
}

/// The battleground-specific scoreboard counters, tracked per player and sent as the trailing
/// variable `fields` of a `MSG_PVP_LOG_DATA` player row. upstream: the `BattleGround{WG,AB,AV}Score`
/// subclasses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgScoreExtra {
    /// Warsong Gulch: flag captures + returns. upstream: `BattleGroundWGScore`.
    WarsongGulch {
        /// Enemy flags captured at the player's base. upstream: `flagCaptures`.
        flag_captures: u32,
        /// Friendly flags returned from the ground. upstream: `flagReturns`.
        flag_returns: u32,
    },
    /// Arathi Basin: bases assaulted + defended. upstream: `BattleGroundABScore`.
    ArathiBasin {
        /// Nodes assaulted (banner claimed from the enemy/neutral). upstream: `basesAssaulted`.
        bases_assaulted: u32,
        /// Nodes defended (a contested friendly node re-secured). upstream: `basesDefended`.
        bases_defended: u32,
    },
    /// Alterac Valley: the seven objective counters. upstream: `BattleGroundAVScore`.
    AlteracValley {
        /// Graveyards assaulted. upstream: `graveyardsAssaulted`.
        graveyards_assaulted: u32,
        /// Graveyards defended. upstream: `graveyardsDefended`.
        graveyards_defended: u32,
        /// Towers assaulted. upstream: `towersAssaulted`.
        towers_assaulted: u32,
        /// Towers defended. upstream: `towersDefended`.
        towers_defended: u32,
        /// "Secondary objectives" = mines taken. upstream: `secondaryObjectives`.
        mines_taken: u32,
        /// Captain (lieutenant) kills. upstream: `lieutnantCount`.
        lieutenant_kills: u32,
        /// Secondary unit summons. upstream: `secondaryNPC`.
        secondary_npc: u32,
    },
}

impl BgScoreExtra {
    /// A fresh zeroed counter set for `bg_type`.
    #[must_use]
    pub fn new(bg_type: BattlegroundType) -> Self {
        match bg_type {
            BattlegroundType::WarsongGulch => BgScoreExtra::WarsongGulch {
                flag_captures: 0,
                flag_returns: 0,
            },
            BattlegroundType::ArathiBasin => BgScoreExtra::ArathiBasin {
                bases_assaulted: 0,
                bases_defended: 0,
            },
            BattlegroundType::AlteracValley => BgScoreExtra::AlteracValley {
                graveyards_assaulted: 0,
                graveyards_defended: 0,
                towers_assaulted: 0,
                towers_defended: 0,
                mines_taken: 0,
                lieutenant_kills: 0,
                secondary_npc: 0,
            },
        }
    }

    /// Records a Warsong Gulch flag capture (no-op on other battlegrounds). upstream:
    /// `BattleGroundWG::UpdatePlayerScore(SCORE_FLAG_CAPTURES)`.
    pub fn add_flag_capture(&mut self) {
        if let BgScoreExtra::WarsongGulch { flag_captures, .. } = self {
            *flag_captures += 1;
        }
    }

    /// Records a Warsong Gulch flag return. upstream: `SCORE_FLAG_RETURNS`.
    pub fn add_flag_return(&mut self) {
        if let BgScoreExtra::WarsongGulch { flag_returns, .. } = self {
            *flag_returns += 1;
        }
    }

    /// Records an Arathi Basin base assault. upstream: `SCORE_BASES_ASSAULTED`.
    pub fn add_base_assault(&mut self) {
        if let BgScoreExtra::ArathiBasin {
            bases_assaulted, ..
        } = self
        {
            *bases_assaulted += 1;
        }
    }

    /// Records an Arathi Basin base defend. upstream: `SCORE_BASES_DEFENDED`.
    pub fn add_base_defend(&mut self) {
        if let BgScoreExtra::ArathiBasin { bases_defended, .. } = self {
            *bases_defended += 1;
        }
    }

    /// Records an Alterac Valley node assault (a tower or a graveyard). upstream:
    /// `SCORE_TOWERS_ASSAULTED` / `SCORE_GRAVEYARDS_ASSAULTED`.
    pub fn add_av_assault(&mut self, is_tower: bool) {
        if let BgScoreExtra::AlteracValley {
            towers_assaulted,
            graveyards_assaulted,
            ..
        } = self
        {
            if is_tower {
                *towers_assaulted += 1;
            } else {
                *graveyards_assaulted += 1;
            }
        }
    }

    /// Records an Alterac Valley node defend (a tower or a graveyard). upstream:
    /// `SCORE_TOWERS_DEFENDED` / `SCORE_GRAVEYARDS_DEFENDED`.
    pub fn add_av_defend(&mut self, is_tower: bool) {
        if let BgScoreExtra::AlteracValley {
            towers_defended,
            graveyards_defended,
            ..
        } = self
        {
            if is_tower {
                *towers_defended += 1;
            } else {
                *graveyards_defended += 1;
            }
        }
    }

    /// Records an Alterac Valley mine claim ("secondary objective"). upstream:
    /// `SCORE_SECONDARY_OBJECTIVES`.
    pub fn add_av_mine(&mut self) {
        if let BgScoreExtra::AlteracValley { mines_taken, .. } = self {
            *mines_taken += 1;
        }
    }

    /// Records an Alterac Valley captain (lieutenant) kill. upstream: `SCORE_LIEUTNANT_COUNT`.
    pub fn add_av_lieutenant(&mut self) {
        if let BgScoreExtra::AlteracValley {
            lieutenant_kills, ..
        } = self
        {
            *lieutenant_kills += 1;
        }
    }

    /// The BG-specific counters in the exact wire order of the `MSG_PVP_LOG_DATA` extra `fields`.
    /// upstream: the per-type `data << ...` order in `BattleGroundMgr::BuildPvpLogDataPacket`.
    #[must_use]
    pub fn fields(&self) -> Vec<u32> {
        match *self {
            BgScoreExtra::WarsongGulch {
                flag_captures,
                flag_returns,
            } => vec![flag_captures, flag_returns],
            BgScoreExtra::ArathiBasin {
                bases_assaulted,
                bases_defended,
            } => vec![bases_assaulted, bases_defended],
            BgScoreExtra::AlteracValley {
                graveyards_assaulted,
                graveyards_defended,
                towers_assaulted,
                towers_defended,
                mines_taken,
                lieutenant_kills,
                secondary_npc,
            } => vec![
                graveyards_assaulted,
                graveyards_defended,
                towers_assaulted,
                towers_defended,
                mines_taken,
                lieutenant_kills,
                secondary_npc,
            ],
        }
    }
}

/// A player's running battleground scoreboard line. The four common counters are shared by every
/// battleground; `extra` holds the BG-specific objective counters. upstream: `BattleGroundScore` +
/// its per-type subclass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgPlayerScore {
    /// Killing blows (the finishing hit on an enemy player). upstream: `killingBlows`.
    pub killing_blows: u32,
    /// Honorable kills (any contributing kill). upstream: `honorableKills`.
    pub honorable_kills: u32,
    /// Deaths to enemy players. upstream: `deaths`.
    pub deaths: u32,
    /// Bonus honor earned from objectives. upstream: `bonusHonor`.
    pub bonus_honor: u32,
    /// The BG-specific objective counters. upstream: the `BattleGround{WG,AB,AV}Score` fields.
    pub extra: BgScoreExtra,
}

impl BgPlayerScore {
    /// A fresh zeroed score line for a player who just entered `bg_type`.
    #[must_use]
    pub fn new(bg_type: BattlegroundType) -> Self {
        Self {
            killing_blows: 0,
            honorable_kills: 0,
            deaths: 0,
            bonus_honor: 0,
            extra: BgScoreExtra::new(bg_type),
        }
    }
}

/// One side of a popped match. upstream: the team rosters `BattleGround::AddPlayer` ports in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgMatch {
    /// Which battleground the match is for.
    pub bg_type: BattlegroundType,
    /// The level bracket the match formed in.
    pub bracket: u8,
    /// The private instance the match runs in (assigned by the registry once popped; `0` until
    /// then). All members of the match share it.
    pub instance_id: u32,
    /// The low, per-`(type, bracket)` client-visible instance number (1, 2, …) the wire carries —
    /// distinct from the global server [`Self::instance_id`]. upstream:
    /// `BattleGroundQueue::CreateClientVisibleInstanceId`.
    pub client_instance_id: u32,
    /// The alliance roster (already removed from the queue).
    pub alliance: Vec<ObjectGuid>,
    /// The horde roster (already removed from the queue).
    pub horde: Vec<ObjectGuid>,
    /// When the invitation was sent, so an un-accepted invite can be timed out; `None` until the
    /// match is invited (set by the registry's invite step). upstream: the `BgQueueRemoveEvent`
    /// deadline (`INVITE_ACCEPT_WAIT_TIME`).
    pub invited_at: Option<std::time::Instant>,
    /// Whether the one-time "time running out" reminder has been re-sent (at `INVITATION_REMIND_TIME`
    /// into the accept window). upstream: the `BgQueueInviteEvent` that fires once at 60 s.
    pub reminded: bool,
    /// When the battleground itself was created (as opposed to when *this* wave of invitations went
    /// out) — a top-up wave copies it off the [`RunningBattleground`], so a late arrival is told the
    /// same elapsed match time the players already inside see. upstream: `BattleGround::GetStartTime`,
    /// which the `STATUS_IN_PROGRESS` packet carries.
    pub formed_at: std::time::Instant,
}

/// A battleground that exists and is still taking players — one entry of the *free-slot queue*,
/// which is a list of running battlegrounds distinct from the invitations outstanding to them.
///
/// A battleground joins it the moment it is created and leaves it when it ends
/// (`EndBattleGround`'s `RemovedFromBgFreeSlotQueue(true)`, the first statement of that function) or
/// when it stops existing at all (the destructor's identical call — here, its map task unloading).
/// For as long as it is listed, the queue keeps filling its free slots, so a player who leaves
/// mid-match is replaced.
///
/// upstream: classic/src/game/BattleGround/BattleGroundQueue.h `BattleGroundInQueueInfo` as held in
/// `BgFreeSlotQueueType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunningBattleground {
    /// Which battleground is running.
    pub bg_type: BattlegroundType,
    /// The level bracket it draws from — only that bracket's queue may fill it.
    pub bracket: u8,
    /// Its client-visible instance number, for the `SMSG_BATTLEFIELD_STATUS` of a late invitation.
    pub client_instance_id: u32,
    /// When it was created — every wave of invitations reports this as the match's start time.
    /// upstream: `BattleGround::GetStartTime`.
    pub formed_at: std::time::Instant,
}

/// How long a battleground keeps a logged-out participant on its roster before removing them for
/// good (and flagging them a deserter). Five minutes, in seconds.
///
/// upstream: classic/src/game/BattleGround/BattleGround.h `MAX_OFFLINE_TIME` (300 secs)
pub const MAX_OFFLINE_TIME: std::time::Duration = std::time::Duration::from_mins(5);

/// How long a decided battleground keeps its roster before porting everyone out and emptying it.
/// Two minutes — always shorter than [`MAX_OFFLINE_TIME`], which is why a player who logs out
/// *after* the final whistle can never be flagged a deserter for it.
///
/// upstream: classic/src/game/BattleGround/BattleGround.h `TIME_TO_AUTOREMOVE` (120000 ms)
pub const TIME_TO_AUTOREMOVE: std::time::Duration = std::time::Duration::from_mins(2);

/// A battleground participant who logged out while their match was still running. They keep their
/// slot — nobody else is invited into it — until `remove_at`, so a reconnect within
/// [`MAX_OFFLINE_TIME`] rejoins the same battleground. Past the deadline they are removed for good
/// and flagged `AT_LOGIN_ADD_BG_DESERTER`, which casts the Deserter debuff at their *next* login.
///
/// upstream: classic/src/game/BattleGround/BattleGround.h `BattleGroundPlayer::offlineRemoveTime`
/// as held in `BattleGround::m_offlineQueue`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgOfflinePlayer {
    /// The battleground map the held slot is on. Paired with `instance_id` it names the map task
    /// that must be told when the hold finally lapses, so the rest of that team hears the departure.
    pub map_id: u32,
    /// The battleground instance whose roster still holds them.
    pub instance_id: u32,
    /// Which side's slot is being held (the free-slot pass counts per team).
    pub alliance: bool,
    /// When the hold lapses and they are removed for good.
    pub remove_at: std::time::Instant,
    /// When the match's roster itself is torn down, if it has already been decided: everyone still
    /// on it is removed then, deserter or not. `None` while the match is still being fought.
    /// upstream: the `m_endTime` expiry that `RemovePlayerAtLeave`s every remaining `m_players`
    /// entry — after which the offline block can no longer find them to flag.
    pub roster_until: Option<std::time::Instant>,
}

/// Drains every offline hold that has run out, returning the removed `(guid, hold)` pairs in
/// ascending-deadline order: each guid is flagged `AT_LOGIN_ADD_BG_DESERTER` and its hold names the
/// match and side the departure must be announced to. A hold whose match tore its roster down first
/// is dropped WITHOUT a flag: upstream's end-of-match sweep removes it from `m_players`, and the
/// offline block only flags players it can still find there.
///
/// Upstream examines only the *front* of `m_offlineQueue` per `Update`, so at most one player is
/// removed per world tick; because the queue is push-back ordered by a fixed 300 s offset it is
/// already sorted by deadline, and draining every due entry at once differs only in that ordering.
/// This returns them sorted so the observable order matches.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::Update` (the
/// "remove offline players from bg after 5 minutes" block, plus the `m_endTime` sweep below it)
#[must_use]
pub fn drain_expired_offline_holds<S: std::hash::BuildHasher>(
    offline: &mut HashMap<ObjectGuid, BgOfflinePlayer, S>,
    now: std::time::Instant,
) -> Vec<(ObjectGuid, BgOfflinePlayer)> {
    // The roster is gone: nothing left to flag.
    offline.retain(|_, hold| hold.roster_until.is_none_or(|until| now < until));
    let mut due: Vec<(std::time::Instant, ObjectGuid)> = offline
        .iter()
        .filter(|(_, hold)| hold.remove_at <= now)
        .map(|(&guid, hold)| (hold.remove_at, guid))
        .collect();
    due.sort_unstable();
    due.into_iter()
        .filter_map(|(_, guid)| offline.remove(&guid).map(|hold| (guid, hold)))
        .collect()
}

/// Per-`(type, bracket)` rosters, split by faction. The two `Vec`s preserve join order so the
/// longest-waiting players are matched first. upstream: the per-bracket `m_QueuedPlayers` lists.
#[derive(Debug, Default)]
struct BracketQueue {
    alliance: Vec<BgQueuedPlayer>,
    horde: Vec<BgQueuedPlayer>,
    wait: [WaitTimeHistory; 2],
}

/// CMaNGOS's faction/bracket rolling wait-time sample set. It reports no estimate until all ten
/// slots have been populated, then replaces them in a ring.
/// upstream: classic/src/game/BattleGround/BattleGroundQueue.h
/// `BattleGroundQueueItem::m_waitTimes` / `m_waitTimeLastPlayer` / `m_sumOfWaitTimes`.
#[derive(Debug, Default, Clone, Copy)]
struct WaitTimeHistory {
    samples: [u32; 10],
    next: usize,
    sum: u64,
}

impl WaitTimeHistory {
    fn record(&mut self, wait_ms: u32) {
        let sample = self
            .samples
            .get_mut(self.next)
            .expect("wait sample ring index is always in bounds");
        self.sum -= u64::from(*sample);
        *sample = wait_ms;
        self.sum += u64::from(wait_ms);
        self.next = (self.next + 1) % self.samples.len();
    }

    fn average(&self) -> u32 {
        // upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
        // `BattleGroundQueueItem::GetAverageQueueWaitTime` checks the final array slot, not a count.
        if self.samples.last().copied().unwrap_or(0) == 0 {
            return 0;
        }
        u32::try_from(self.sum / self.samples.len() as u64).unwrap_or(u32::MAX)
    }
}

/// Takes whole queued groups in FIFO order. A group is never split merely to hit a team limit.
/// upstream: `SelectionPool::AddGroup` adding `GroupQueueInfo::players` atomically.
fn take_atomic(
    players: &mut Vec<BgQueuedPlayer>,
    minimum: usize,
    maximum: usize,
    client_instance_id: Option<u32>,
) -> Vec<BgQueuedPlayer> {
    let mut taken = Vec::new();
    while taken.len() < minimum {
        let Some(start) = players.iter().position(|player| match client_instance_id {
            Some(id) => player.client_instance_id == 0 || player.client_instance_id == id,
            None => player.client_instance_id == 0,
        }) else {
            break;
        };
        let unit_len = players
            .get(start)
            .and_then(|player| player.group)
            .map_or(1, |group| {
                players
                    .get(start..)
                    .into_iter()
                    .flatten()
                    .take_while(|player| player.group == Some(group))
                    .count()
            });
        if taken.len() + unit_len > maximum {
            break;
        }
        taken.extend(players.drain(start..start + unit_len));
    }
    taken
}

/// The cross-map battleground queue. Owned by the world-registry task (like the LFG queue), so a
/// player on any map queues into the same brackets. upstream: `BattleGroundMgr::m_BattleGroundQueues`.
#[derive(Debug, Default)]
pub struct BgQueue {
    brackets: HashMap<(BattlegroundType, u8), BracketQueue>,
    /// The three client queue slots retained across queued, invited, and in-progress states.
    /// upstream: `Player::m_bgBattleGroundQueueID[PLAYER_MAX_BATTLEGROUND_QUEUES]`.
    slots: HashMap<ObjectGuid, [Option<BattlegroundType>; 3]>,
}

impl BgQueue {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every queued `(bg_type, bracket, player)` across all brackets and both factions. Feeds the
    /// random-bot population manager's BG-fill introspection (which brackets have real players
    /// waiting). upstream: `RandomPlayerbotMgr::CheckBgQueue`'s walk over `m_BattleGroundQueues`.
    pub fn queued(&self) -> impl Iterator<Item = (BattlegroundType, u8, BgQueuedPlayer)> + '_ {
        self.brackets.iter().flat_map(|(&(ty, bracket), queue)| {
            queue
                .alliance
                .iter()
                .chain(&queue.horde)
                .map(move |player| (ty, bracket, *player))
        })
    }

    /// Whether `guid` is waiting in *any* battleground queue (any type/bracket). upstream:
    /// `Player::InBattleGroundQueue` (the player holds a non-empty queue slot).
    #[must_use]
    pub fn is_queued_any(&self, guid: ObjectGuid) -> bool {
        self.brackets.values().any(|bracket| {
            bracket
                .alliance
                .iter()
                .chain(&bracket.horde)
                .any(|p| p.guid == guid)
        })
    }

    /// Whether `guid` is already queued for `bg_type` (a player may not double-queue one type).
    #[must_use]
    pub fn is_queued(&self, guid: ObjectGuid, bg_type: BattlegroundType) -> bool {
        self.brackets.iter().any(|((ty, _), bracket)| {
            *ty == bg_type
                && bracket
                    .alliance
                    .iter()
                    .chain(&bracket.horde)
                    .any(|p| p.guid == guid)
        })
    }

    /// The two `STATUS_WAIT_QUEUE` clocks for `guid`: rolling average first, elapsed queue time
    /// second. Returns `None` once the player has left the waiting roster (including while invited).
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
    /// `WorldSession::HandleBattlefieldStatusOpcode` (`GetAverageQueueWaitTime` +
    /// `WorldTimer::getMSTimeDiff(queueInfo.joinTime, ...)`).
    #[must_use]
    pub fn queued_status(
        &self,
        guid: ObjectGuid,
        bg_type: BattlegroundType,
        now: std::time::Instant,
    ) -> Option<(u32, u32)> {
        self.brackets
            .iter()
            .filter(|((ty, _), _)| *ty == bg_type)
            .find_map(|(_, bracket)| {
                bracket
                    .alliance
                    .iter()
                    .find(|player| player.guid == guid)
                    .map(|player| (&bracket.wait[0], player))
                    .or_else(|| {
                        bracket
                            .horde
                            .iter()
                            .find(|player| player.guid == guid)
                            .map(|player| (&bracket.wait[1], player))
                    })
            })
            .map(|(wait, player)| {
                (
                    wait.average(),
                    u32::try_from(now.saturating_duration_since(player.joined_at).as_millis())
                        .unwrap_or(u32::MAX),
                )
            })
    }

    /// Current rolling wait estimate for one faction in a battleground bracket. Zero means fewer
    /// than ten invitations have supplied samples.
    /// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
    /// `BattleGroundQueueItem::GetAverageQueueWaitTime`.
    #[must_use]
    pub fn average_wait_time(&self, bg_type: BattlegroundType, bracket: u8, alliance: bool) -> u32 {
        self.brackets
            .get(&(bg_type, bracket))
            .and_then(|queue| {
                if alliance {
                    queue.wait.first()
                } else {
                    queue.wait.last()
                }
            })
            .map_or(0, WaitTimeHistory::average)
    }

    /// The player's slot for `bg_type`, whether queued, invited, or in progress.
    #[must_use]
    pub fn queue_slot(&self, guid: ObjectGuid, bg_type: BattlegroundType) -> Option<u32> {
        self.slots.get(&guid).and_then(|slots| {
            slots
                .iter()
                .position(|&slot| slot == Some(bg_type))
                .and_then(|slot| u32::try_from(slot).ok())
        })
    }

    /// Whether the player has one of the three queue slots free.
    #[must_use]
    pub fn has_free_queue_slot(&self, guid: ObjectGuid) -> bool {
        self.slots
            .get(&guid)
            .is_none_or(|slots| slots.iter().any(Option::is_none))
    }

    /// Clears one type-specific queue slot without disturbing the player's other queues.
    pub fn remove_player_from(&mut self, guid: ObjectGuid, bg_type: BattlegroundType) -> bool {
        let mut removed = false;
        for ((ty, _), bracket) in &mut self.brackets {
            if *ty != bg_type {
                continue;
            }
            let before = bracket.alliance.len() + bracket.horde.len();
            bracket.alliance.retain(|player| player.guid != guid);
            bracket.horde.retain(|player| player.guid != guid);
            removed |= before != bracket.alliance.len() + bracket.horde.len();
        }
        if let Some(slots) = self.slots.get_mut(&guid)
            && let Some(slot) = slots.iter_mut().find(|slot| **slot == Some(bg_type))
        {
            *slot = None;
            removed = true;
        }
        if self
            .slots
            .get(&guid)
            .is_some_and(|slots| slots.iter().all(Option::is_none))
        {
            self.slots.remove(&guid);
        }
        removed
    }

    /// Adds a player to `bg_type`'s queue in their level bracket (BG-relative to `min_level`, the
    /// battleground template's lowest level). A duplicate join is ignored. upstream:
    /// `BattleGroundQueue::AddPlayer`.
    pub fn add_player(
        &mut self,
        bg_type: BattlegroundType,
        min_level: u8,
        player: BgQueuedPlayer,
    ) -> Option<u32> {
        if self.queue_slot(player.guid, bg_type).is_some() {
            return None;
        }
        let slots = self.slots.entry(player.guid).or_default();
        let slot = slots.iter().position(Option::is_none)?;
        *slots.get_mut(slot)? = Some(bg_type);
        let bracket = self
            .brackets
            .entry((bg_type, bracket_of(player.level, min_level)))
            .or_default();
        if player.alliance {
            bracket.alliance.push(player);
        } else {
            bracket.horde.push(player);
        }
        u32::try_from(slot).ok()
    }

    /// Removes `guid` from every queue (a leave, a logout, or being pulled into a match). Returns
    /// whether anything was removed. upstream: `BattleGroundQueue::RemovePlayer`.
    pub fn remove_player(&mut self, guid: ObjectGuid) -> bool {
        let mut removed = false;
        for bracket in self.brackets.values_mut() {
            let before = bracket.alliance.len() + bracket.horde.len();
            bracket.alliance.retain(|p| p.guid != guid);
            bracket.horde.retain(|p| p.guid != guid);
            removed |= bracket.alliance.len() + bracket.horde.len() != before;
        }
        removed |= self.slots.remove(&guid).is_some();
        removed
    }

    /// Takes up to `alliance_free` / `horde_free` more players out of one `(type, bracket)` queue to
    /// top a match that is already running back up towards its maximum, longest wait first. The two
    /// sides are filled independently — with the default `Battleground.InvitationType` of 0,
    /// `FillPlayersToBg` returns right after the two fill loops and never runs its
    /// kick-and-rebalance pass, so a top-up may leave the teams uneven. upstream:
    /// `BattleGroundQueueItem::FillPlayersToBg`.
    pub fn fill_players_to_bg(
        &mut self,
        bg_type: BattlegroundType,
        bracket: u8,
        alliance_free: usize,
        horde_free: usize,
        client_instance_id: u32,
    ) -> (Vec<ObjectGuid>, Vec<ObjectGuid>) {
        let Some(queue) = self.brackets.get_mut(&(bg_type, bracket)) else {
            return (Vec::new(), Vec::new());
        };
        let alliance = take_atomic(
            &mut queue.alliance,
            alliance_free,
            alliance_free,
            Some(client_instance_id),
        );
        let horde = take_atomic(
            &mut queue.horde,
            horde_free,
            horde_free,
            Some(client_instance_id),
        );
        let now = std::time::Instant::now();
        for player in &alliance {
            queue.wait[0].record(
                u32::try_from(now.saturating_duration_since(player.joined_at).as_millis())
                    .unwrap_or(u32::MAX),
            );
        }
        for player in &horde {
            queue.wait[1].record(
                u32::try_from(now.saturating_duration_since(player.joined_at).as_millis())
                    .unwrap_or(u32::MAX),
            );
        }
        (
            alliance.into_iter().map(|player| player.guid).collect(),
            horde.into_iter().map(|player| player.guid).collect(),
        )
    }

    /// Pops every match that can now form: a `(type, bracket)` whose both factions hold at least the
    /// template's `min_per_team` yields a [`BgMatch`] of up to `max_per_team` per side (the
    /// longest-waiting players first), and those players leave the queue. upstream:
    /// `BattleGroundQueue::Update` (the invite-when-enough path, simplified to an immediate pop).
    ///
    /// `testing` is `.debug bg` — upstream's `BattleGroundQueue::IsTesting()`, mirrored onto the
    /// queue thread by `BattleGroundMgr::ToggleTesting`. It relaxes the pop in two independent ways,
    /// and BOTH are needed for a one-player debug match: `minPlayersPerTeam` is forced to 1
    /// (`BattleGroundQueue.cpp:840`), which alone would still want one player on *each* side, and
    /// `CheckNormalMatch` additionally returns true as soon as *either* pool is non-empty
    /// (`BattleGroundQueue.cpp:687-689`), which is what makes 1v0 pop. `maxPlayersPerTeam` is not
    /// touched. upstream: `BattleGroundQueueItem::Update` + `BattleGroundQueueItem::CheckNormalMatch`.
    pub fn form_matches(
        &mut self,
        templates: &HashMap<BattlegroundType, BattlegroundTemplate>,
        testing: bool,
    ) -> Vec<BgMatch> {
        let mut matches = Vec::new();
        for (&(bg_type, bracket), queue) in &mut self.brackets {
            let Some(template) = templates.get(&bg_type) else {
                continue;
            };
            // upstream: `if (queue.IsTesting()) minPlayersPerTeam = 1;` — the template's maximum is
            // deliberately left alone.
            let min = if testing {
                1
            } else {
                template.min_per_team as usize
            };
            let max = template.max_per_team as usize;
            // upstream: `if (queue.IsTesting() && (alliancePool.GetPlayerCount() ||
            // hordePool.GetPlayerCount())) return true;` — an OR, so one queued player of either
            // faction pops a match against an empty opposing side.
            let available_alliance = queue
                .alliance
                .iter()
                .filter(|player| player.client_instance_id == 0)
                .count();
            let available_horde = queue
                .horde
                .iter()
                .filter(|player| player.client_instance_id == 0)
                .count();
            let one_sided = testing && (available_alliance != 0 || available_horde != 0);
            if !one_sided && (min == 0 || available_alliance < min || available_horde < min) {
                continue;
            }
            // Each side's selection pool takes queued players until it reaches the minimum and then
            // stops — upstream's per-team `AddGroup` loop breaks on `GetPlayerCount() >= minPlayers`,
            // and the pass that would go on to even the teams up against each other is gated behind
            // `Battleground.InvitationType`, which defaults to 0. The surplus stays queued and is
            // pulled in by the free-slot top-up (`fill_players_to_bg`) once the match exists.
            // upstream: `BattleGroundQueueItem::CheckNormalMatch`.
            //
            // Under the 1v0 arm a side may hold fewer than `take`, so each drain is clamped to what
            // that side actually has — the empty side simply contributes nobody.
            let take = min.min(max);
            let alliance = take_atomic(&mut queue.alliance, take, max, None);
            let horde = take_atomic(&mut queue.horde, take, max, None);
            let now = std::time::Instant::now();
            for player in &alliance {
                queue.wait[0].record(
                    u32::try_from(now.saturating_duration_since(player.joined_at).as_millis())
                        .unwrap_or(u32::MAX),
                );
            }
            for player in &horde {
                queue.wait[1].record(
                    u32::try_from(now.saturating_duration_since(player.joined_at).as_millis())
                        .unwrap_or(u32::MAX),
                );
            }
            matches.push(BgMatch {
                bg_type,
                bracket,
                instance_id: 0,
                client_instance_id: 0,
                alliance: alliance.into_iter().map(|player| player.guid).collect(),
                horde: horde.into_iter().map(|player| player.guid).collect(),
                invited_at: None,
                reminded: false,
                formed_at: std::time::Instant::now(),
            });
        }
        matches
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::{
        BattlegroundTemplate, BattlegroundType, BgOfflinePlayer, BgQueue, BgQueuedPlayer,
        MAX_OFFLINE_TIME, TIME_TO_AUTOREMOVE, bracket_of, drain_expired_offline_holds,
    };

    fn player(counter: u32, alliance: bool, level: u8) -> BgQueuedPlayer {
        BgQueuedPlayer {
            guid: ObjectGuid::from_high_counter(HighGuid::Player, counter),
            alliance,
            level,
            group: None,
            client_instance_id: 0,
            joined_at: std::time::Instant::now(),
        }
    }

    fn wsg_templates() -> std::collections::HashMap<BattlegroundType, BattlegroundTemplate> {
        let mut t = std::collections::HashMap::new();
        t.insert(
            BattlegroundType::WarsongGulch,
            BattlegroundTemplate {
                min_per_team: 2,
                max_per_team: 3,
                min_level: 10,
                max_level: 60,
                alliance_start: (489, 0.0, 0.0, 0.0, 0.0),
                horde_start: (489, 0.0, 0.0, 0.0, 0.0),
                player_skin_ref_loot_id: 0,
            },
        );
        t
    }

    #[test]
    fn brackets_split_by_ten_level_bands_relative_to_bg_min_level() {
        // Warsong Gulch's min level is 10: bands are 10-19, 20-29, …
        assert_eq!(bracket_of(19, 10), 0);
        assert_eq!(bracket_of(20, 10), 1);
        assert_eq!(bracket_of(60, 10), 5);
        assert_eq!(bracket_of(63, 10), 5, "level 60+ stays in the top bracket");
    }

    #[test]
    fn alterac_valley_keeps_the_whole_top_band_in_one_bracket() {
        // AV's min level is 51, so 51-60 is a single bracket — a 51 and a 60 must match.
        assert_eq!(bracket_of(51, 51), 0);
        assert_eq!(bracket_of(59, 51), 0);
        assert_eq!(bracket_of(60, 51), 0);
    }

    #[test]
    fn queued_yields_every_bracket_and_faction() {
        let mut queue = BgQueue::new();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 15));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(2, false, 25));
        let mut got: Vec<(u8, bool, u8)> = queue
            .queued()
            .map(|(ty, bracket, queued)| {
                assert_eq!(ty, BattlegroundType::WarsongGulch);
                (bracket, queued.alliance, queued.level)
            })
            .collect();
        got.sort_unstable();
        // bracket_of(15, 10) = 0 (the alliance player), bracket_of(25, 10) = 1 (the horde player).
        assert_eq!(got, vec![(0, true, 15), (1, false, 25)]);
    }

    #[test]
    fn a_match_pops_only_when_both_factions_reach_the_minimum() {
        // Arrange: two alliance, one horde — short a horde for the 2-per-team minimum.
        let mut queue = BgQueue::new();
        let templates = wsg_templates();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(2, true, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(3, false, 19));

        // Act / Assert: no match yet.
        assert!(queue.form_matches(&templates, false).is_empty());

        // A second horde completes both sides.
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(4, false, 19));
        let matches = queue.form_matches(&templates, false);

        // Assert
        let popped = match matches.as_slice() {
            [single] => single,
            other => panic!("expected one match, got {}", other.len()),
        };
        assert_eq!(popped.alliance.len(), 2);
        assert_eq!(popped.horde.len(), 2);
        assert!(
            queue.form_matches(&templates, false).is_empty(),
            "queue is drained"
        );
    }

    /// `.debug bg` forces `minPlayersPerTeam` to 1, so one player on EACH side is a full match
    /// where the template's minimum of 2 would have refused.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
    /// `BattleGroundQueueItem::Update` (:842) — `if (queue.IsTesting()) minPlayersPerTeam = 1;`
    #[test]
    fn debug_bg_testing_drops_the_minimum_per_team_to_one() {
        // Arrange: one per side, against a template whose minimum is 2.
        let mut queue = BgQueue::new();
        let templates = wsg_templates();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(2, false, 19));

        // Assert: without testing the template's minimum still governs.
        assert!(
            queue.form_matches(&templates, false).is_empty(),
            "1v1 is below the template minimum of 2"
        );

        // Act
        let matches = queue.form_matches(&templates, true);

        // Assert
        let popped = match matches.as_slice() {
            [single] => single,
            other => panic!("expected one match, got {}", other.len()),
        };
        assert_eq!(popped.alliance.len(), 1);
        assert_eq!(popped.horde.len(), 1);
    }

    /// The second, independent relaxation: with testing on, a queue holding players on only ONE
    /// side still pops. Forcing the minimum to 1 is not enough on its own — a 1v0 has an empty
    /// opposing pool, which the ordinary both-sides test rejects however low the minimum goes.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
    /// `BattleGroundQueueItem::CheckNormalMatch` (:687) — the `// allow 1v0 if debug bg` early
    /// return, an OR over the two pools.
    #[test]
    fn debug_bg_testing_pops_a_one_sided_match() {
        // Arrange: a single alliance player, nobody on horde.
        let mut queue = BgQueue::new();
        let templates = wsg_templates();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 19));

        // Assert: an empty horde side never pops without testing.
        assert!(queue.form_matches(&templates, false).is_empty());

        // Act
        let matches = queue.form_matches(&templates, true);

        // Assert: the match forms with the empty side contributing nobody.
        let popped = match matches.as_slice() {
            [single] => single,
            other => panic!("expected one match, got {}", other.len()),
        };
        assert_eq!(popped.alliance.len(), 1);
        assert!(popped.horde.is_empty());
        assert!(
            queue.form_matches(&templates, true).is_empty(),
            "the one queued player was drained into the match"
        );
    }

    #[test]
    fn a_match_pops_at_the_minimum_per_team_not_at_the_whole_queue() {
        // Arrange: three per side, against a template of min 2 / max 3.
        let mut queue = BgQueue::new();
        let templates = wsg_templates();
        for counter in 1..=3 {
            queue.add_player(
                BattlegroundType::WarsongGulch,
                10,
                player(counter, true, 19),
            );
        }
        for counter in 4..=6 {
            queue.add_player(
                BattlegroundType::WarsongGulch,
                10,
                player(counter, false, 19),
            );
        }

        // Act
        let matches = queue.form_matches(&templates, false);

        // Assert: each selection pool stops at the minimum (upstream's `AddGroup` loop breaks on
        // `GetPlayerCount() >= minPlayers`), so the third player per side stays queued for the
        // free-slot top-up rather than popping straight into the match.
        let popped = match matches.as_slice() {
            [single] => single,
            other => panic!("expected one match, got {}", other.len()),
        };
        assert_eq!(popped.alliance.len(), 2);
        assert_eq!(popped.horde.len(), 2);
        assert_eq!(
            queue
                .queued()
                .filter(|(ty, _, _)| *ty == BattlegroundType::WarsongGulch)
                .count(),
            2,
            "the surplus player on each side is still queued"
        );
    }

    #[test]
    fn a_running_match_is_topped_up_from_its_own_bracket_queue() {
        // Arrange: one alliance and two horde left over in the level-19 bracket.
        let mut queue = BgQueue::new();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(2, false, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(3, false, 19));

        // Act: the running match has one alliance slot and one horde slot free.
        let (alliance, horde) =
            queue.fill_players_to_bg(BattlegroundType::WarsongGulch, 0, 1, 1, 1);

        // Assert: each side is filled independently, to its own free-slot count (the default
        // `Battleground.InvitationType` 0 does no cross-team balancing), longest wait first.
        assert_eq!(alliance, vec![player(1, true, 19).guid]);
        assert_eq!(horde, vec![player(2, false, 19).guid]);
        // Only the un-taken horde player is left queued.
        assert_eq!(
            queue
                .queued()
                .map(|(_, _, queued)| queued.guid)
                .collect::<Vec<_>>(),
            vec![player(3, false, 19).guid]
        );
    }

    #[test]
    fn different_brackets_do_not_match_together() {
        // Arrange: a level-19 pair and a level-29 pair per faction — different brackets.
        let mut queue = BgQueue::new();
        let templates = wsg_templates();
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(2, false, 19));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(3, true, 29));
        queue.add_player(BattlegroundType::WarsongGulch, 10, player(4, false, 29));

        // Act: each bracket has only one per side (min is 2) — no match.
        assert!(queue.form_matches(&templates, false).is_empty());
    }

    #[test]
    fn av_score_fields_are_in_the_wire_order() {
        // The MSG_PVP_LOG_DATA AV extra fields must be in exactly this order:
        // graveyardsAssaulted, graveyardsDefended, towersAssaulted, towersDefended,
        // mines (secondaryObjectives), lieutenantCount, secondaryNPC.
        let extra = super::BgScoreExtra::AlteracValley {
            graveyards_assaulted: 1,
            graveyards_defended: 2,
            towers_assaulted: 3,
            towers_defended: 4,
            mines_taken: 5,
            lieutenant_kills: 6,
            secondary_npc: 7,
        };
        assert_eq!(extra.fields(), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn wsg_and_ab_score_fields_are_in_the_wire_order() {
        let wsg = super::BgScoreExtra::WarsongGulch {
            flag_captures: 3,
            flag_returns: 5,
        };
        assert_eq!(wsg.fields(), vec![3, 5]);
        let ab = super::BgScoreExtra::ArathiBasin {
            bases_assaulted: 8,
            bases_defended: 2,
        };
        assert_eq!(ab.fields(), vec![8, 2]);
    }

    #[test]
    fn a_double_queue_is_ignored() {
        // Arrange
        let mut queue = BgQueue::new();
        let alice = player(1, true, 19);

        // Act
        queue.add_player(BattlegroundType::WarsongGulch, 10, alice);
        queue.add_player(BattlegroundType::WarsongGulch, 10, alice);

        // Assert: still just one entry (removing once empties the queue of her).
        assert!(queue.remove_player(alice.guid));
        assert!(!queue.is_queued(alice.guid, BattlegroundType::WarsongGulch));
    }

    /// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
    /// `BattleGroundQueueItem::PlayerInvitedToBgUpdateAverageWaitTime` /
    /// `GetAverageQueueWaitTime`.
    #[test]
    fn average_wait_requires_ten_invites_and_then_rolls_oldest_first() {
        let mut history = super::WaitTimeHistory::default();
        for wait_ms in (100..=900).step_by(100) {
            history.record(wait_ms);
            assert_eq!(
                history.average(),
                0,
                "fewer than ten samples is unavailable"
            );
        }

        history.record(1_000);
        assert_eq!(history.average(), 550);
        history.record(1_100);
        assert_eq!(history.average(), 650, "the eleventh replaces the first");
    }

    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
    /// `WorldSession::HandleBattlefieldStatusOpcode` (`STATUS_WAIT_QUEUE`, `avgTime`,
    /// `WorldTimer::getMSTimeDiff(queueInfo.joinTime, WorldTimer::getMSTime())`).
    #[test]
    fn queued_status_reports_faction_average_and_elapsed_join_clock() {
        let now = std::time::Instant::now();
        let mut queue = BgQueue::new();
        let mut waiting = player(1, true, 19);
        waiting.joined_at = now
            .checked_sub(std::time::Duration::from_millis(1_250))
            .expect("the process has been up for the synthetic queue age");
        assert!(
            queue
                .add_player(BattlegroundType::WarsongGulch, 10, waiting)
                .is_some()
        );
        let bracket = queue
            .brackets
            .get_mut(&(BattlegroundType::WarsongGulch, 0))
            .expect("the waiting player created the bracket");
        for _ in 0..10 {
            bracket.wait[0].record(4_000);
        }

        assert_eq!(
            queue.queued_status(waiting.guid, BattlegroundType::WarsongGulch, now),
            Some((4_000, 1_250))
        );
    }

    /// A hold for a battleground participant who logged out `ago` ago.
    fn hold(ago: std::time::Duration) -> BgOfflinePlayer {
        BgOfflinePlayer {
            map_id: 30,
            instance_id: 77,
            alliance: true,
            remove_at: std::time::Instant::now()
                .checked_sub(ago)
                .expect("the process has been up longer than the test's synthetic logout age")
                + MAX_OFFLINE_TIME,
            roster_until: None,
        }
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.h `MAX_OFFLINE_TIME` (300 secs) /
    /// `TIME_TO_AUTOREMOVE` (120000 ms)
    #[test]
    fn the_offline_hold_lasts_five_minutes_and_the_end_linger_two() {
        // Assert: the two constants BY NUMBER — 300 seconds and 120 seconds. The first must be the
        // longer of the two, which is why logging out after the final whistle can never be
        // desertion.
        assert_eq!(MAX_OFFLINE_TIME.as_secs(), 300);
        assert_eq!(TIME_TO_AUTOREMOVE.as_secs(), 120);
        assert!(TIME_TO_AUTOREMOVE < MAX_OFFLINE_TIME);
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::Update` — the
    /// "remove offline players from bg after 5 minutes" block (`offlineRemoveTime <= GetGameTime()`)
    #[test]
    fn a_participant_offline_under_five_minutes_keeps_their_slot() {
        // Arrange: logged out four minutes ago — still inside the window.
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let mut offline =
            std::collections::HashMap::from([(guid, hold(std::time::Duration::from_mins(4)))]);

        // Act
        let deserters = drain_expired_offline_holds(&mut offline, std::time::Instant::now());

        // Assert: nobody is flagged, and the slot is still held for them to come back to.
        assert!(deserters.is_empty());
        assert!(offline.contains_key(&guid));
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::Update` — the
    /// `at_login | AT_LOGIN_ADD_BG_DESERTER` UPDATE followed by `RemovePlayerAtLeave`
    #[test]
    fn a_participant_offline_past_five_minutes_is_removed_and_flagged() {
        // Arrange: two deserters, the second offline a minute longer than the first.
        let (first, second) = (
            ObjectGuid::from_high_counter(HighGuid::Player, 1),
            ObjectGuid::from_high_counter(HighGuid::Player, 2),
        );
        let mut offline = std::collections::HashMap::from([
            (first, hold(std::time::Duration::from_mins(6))),
            (second, hold(std::time::Duration::from_mins(7))),
        ]);

        // Act
        let deserters = drain_expired_offline_holds(&mut offline, std::time::Instant::now());

        // Assert: both are flagged, longest-offline first (upstream walks the queue front-first),
        // and neither holds a slot any more.
        assert_eq!(
            deserters.iter().map(|&(guid, _)| guid).collect::<Vec<_>>(),
            vec![second, first]
        );
        assert!(offline.is_empty());
        // …and each comes back with its hold, which is what names the match and the side the
        // departure must be announced to — the player is offline and cannot be asked.
        for (_, hold) in &deserters {
            assert_eq!((hold.map_id, hold.instance_id), (30, 77));
            assert!(hold.alliance);
        }
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::Update` — the
    /// `m_endTime` sweep, which `RemovePlayerAtLeave`s every remaining `m_players` entry, after
    /// which the offline block can no longer find them to flag
    #[test]
    fn a_hold_outlived_by_its_match_is_dropped_without_a_deserter_flag() {
        // Arrange: five minutes and one second offline — due — but the match ended and its
        // two-minute scoreboard linger has already swept the roster.
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let mut expired = hold(std::time::Duration::from_secs(301));
        expired.roster_until =
            std::time::Instant::now().checked_sub(std::time::Duration::from_secs(1));
        let mut offline = std::collections::HashMap::from([(guid, expired)]);

        // Act
        let deserters = drain_expired_offline_holds(&mut offline, std::time::Instant::now());

        // Assert: no flag — there was no roster left to remove them from.
        assert!(deserters.is_empty());
        assert!(offline.is_empty());
    }

    #[test]
    fn a_player_has_three_type_specific_queue_slots_and_reuses_the_lowest_free_slot() {
        let mut queue = BgQueue::new();
        let guid = player(1, true, 60).guid;
        assert_eq!(
            queue.add_player(BattlegroundType::AlteracValley, 51, player(1, true, 60)),
            Some(0)
        );
        assert_eq!(
            queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 60)),
            Some(1)
        );
        assert_eq!(
            queue.add_player(BattlegroundType::ArathiBasin, 20, player(1, true, 60)),
            Some(2)
        );
        assert!(!queue.has_free_queue_slot(guid));

        queue.remove_player_from(guid, BattlegroundType::WarsongGulch);
        assert_eq!(
            queue.add_player(BattlegroundType::WarsongGulch, 10, player(1, true, 60)),
            Some(1)
        );
        assert_eq!(
            queue.queue_slot(guid, BattlegroundType::ArathiBasin),
            Some(2)
        );
    }

    #[test]
    fn a_queued_party_is_selected_as_one_atomic_unit() {
        let mut queue = BgQueue::new();
        let leader = player(1, true, 19).guid;
        for counter in 1..=3 {
            let mut member = player(counter, true, 19);
            member.group = Some(leader);
            assert!(
                queue
                    .add_player(BattlegroundType::WarsongGulch, 10, member)
                    .is_some()
            );
        }
        for counter in 10..=11 {
            assert!(
                queue
                    .add_player(
                        BattlegroundType::WarsongGulch,
                        10,
                        player(counter, false, 19),
                    )
                    .is_some()
            );
        }
        let mut templates = wsg_templates();
        let template = templates
            .get_mut(&BattlegroundType::WarsongGulch)
            .expect("WSG template");
        template.min_per_team = 2;
        template.max_per_team = 3;

        let matches = queue.form_matches(&templates, false);

        let match_ = matches.first().expect("one formed match");
        assert_eq!(matches.len(), 1);
        assert_eq!(match_.alliance.len(), 3);
        assert_eq!(match_.horde.len(), 2);
    }

    #[test]
    fn a_specific_instance_request_only_fills_that_running_instance() {
        let mut queue = BgQueue::new();
        let mut requested = player(1, true, 19);
        requested.client_instance_id = 7;
        assert!(
            queue
                .add_player(BattlegroundType::WarsongGulch, 10, requested)
                .is_some()
        );

        let (wrong, _) = queue.fill_players_to_bg(BattlegroundType::WarsongGulch, 0, 1, 0, 8);
        assert!(wrong.is_empty());
        let (selected, _) = queue.fill_players_to_bg(BattlegroundType::WarsongGulch, 0, 1, 0, 7);
        assert_eq!(selected, vec![requested.guid]);
    }
}
