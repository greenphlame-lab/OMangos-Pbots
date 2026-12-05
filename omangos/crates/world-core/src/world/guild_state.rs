//! Per-map guild cache, extracted from [`MapState`](super::MapState).
//!
//! Eight flat `guild_*` hash maps on `MapState` — read-only per-map mirrors of guild data pushed down
//! from the authoritative cross-map [`guilds::GuildRegistry`](crate::guilds::GuildRegistry) (a
//! different task) so in-map bots can read their guild's names/rights/notes/share lists without
//! reaching the registry. This is pure data grouped behind one field; the map-coupled guild
//! *operations* (the packet handlers + the registry-backed setters) stay on `MapState`. Byte-identical
//! — the fields, their docs, and the `playerbots` cfg gate move verbatim.

use std::collections::HashMap;

use crate::guilds::{GuildCommand, GuildCommandResult, GuildEvent};
use db::PgPool;
use rand::Rng;
use shared::{HighGuid, ObjectGuid};

use super::chat_state::{online_chat_tag, system_chat_line};
use super::{MapHandle, OnlinePlayer, chat_wire, is_alliance_race, send_raw_to};
use crate::config::ServerConfig;
use crate::entities;
#[cfg(feature = "playerbots")]
use crate::guild_share;
use crate::guilds;
use crate::lang;
#[cfg(feature = "playerbots")]
use crate::lfg;
use crate::locales::{DEFAULT_LOCALE, Locale};
use crate::mangos_strings::MangosStrings;

/// The locale of the session founding a guild — the one its five default rank names are written in,
/// permanently.
///
/// Upstream reaches it as `lSession->GetSessionDbLocaleIndex()` and can only ever be called with a
/// live session, because `Guild::Create` takes a `Player*`. Every founding path here likewise runs
/// off a player who is in world; the default is the unreachable-arm answer, matching upstream's
/// session-less `DEFAULT_LOCALE`.
/// upstream: classic/src/game/Guilds/Guild.cpp `Guild::Create` (:151)
fn founder_locale(online: &HashMap<ObjectGuid, OnlinePlayer>, founder: ObjectGuid) -> Locale {
    online
        .get(&founder)
        .map_or(DEFAULT_LOCALE, |session| session.locale)
}

/// A map's read-only cache of guild data, mirrored from the cross-map guild registry.
#[derive(Default)]
pub(crate) struct GuildCache {
    /// Each member's `(guild_name, rank_name)`, pushed from the guild registry — bots read
    /// their guild's display names in-map (the registry is a different task).
    pub(crate) names: HashMap<ObjectGuid, (String, String)>,
    /// Each guild's GINFO text keyed by guild id, pushed from the guild registry — the playerbot
    /// item brain parses its `Share:` section to keep guild-shared materials. Empty for guilds with
    /// no GINFO set (the common case for the random-bot population).
    pub(crate) info: HashMap<u32, String>,
    /// Each guild's member count keyed by guild id, pushed from the guild registry — in-map bots read
    /// it for the "leave large guild" overflow guard. upstream: `Guild::GetMemberSize`.
    pub(crate) member_counts: HashMap<u32, u32>,
    /// Each member's own rank-rights bitmask keyed by player guid, pushed from the guild registry —
    /// in-map bots read it for the guild manage-nearby promote/demote/invite gate. Absent (→ `0`)
    /// when guildless. upstream: `Guild::GetRankRights(MemberSlot::RankId)`.
    pub(crate) rank_rights: HashMap<ObjectGuid, u32>,
    /// Each guild's lowest (most junior) rank id keyed by guild id, pushed from the guild registry —
    /// the demote floor for the guild manage-nearby action. upstream: `Guild::GetLowestRank`.
    pub(crate) lowest_ranks: HashMap<u32, u32>,
    /// Each member's own officer note keyed by player guid, pushed from the guild registry — in-map
    /// bots parse it for their `Craft:`/`Farm:`/`Kill:`/`Explore:` guild order. Empty for members
    /// with no officer note (the common case for the random-bot population). upstream:
    /// `MemberSlot::OFFnote`.
    pub(crate) officer_note: HashMap<ObjectGuid, String>,
    /// The distinct item ids each guild's `Share:` list tracks (`guild_id` → items), pushed from
    /// the world loop — this map's periodic guild-share report counts only these for the guild's
    /// resident members. Empty unless a bot in that guild has published a share list. Playerbots
    /// guild-task subsystem.
    #[cfg(feature = "playerbots")]
    pub(crate) share_items: HashMap<u32, Vec<u32>>,
    /// The world-wide guild item deficits (`guild_id` → `item_id` → shortfall), pushed down from the
    /// world loop's aggregate. Playerbots guild-task subsystem; since the guild chores were deleted
    /// (D25 §3) no bot publishes a share list, so it stays empty. upstream:
    /// `CountGuildFinishedItemDeficit`.
    #[cfg(feature = "playerbots")]
    pub(crate) deficits: HashMap<u32, HashMap<u32, u32>>,
}

// ---------------------------------------------------------------------------
// Guild orchestration free functions relocated verbatim from `super` (world.rs).
// ---------------------------------------------------------------------------

/// A player's current guild membership, pushed from the world guild registry to the map so in-map
/// bots can read their guild state. All fields are empty / zero when the player is guildless.
/// upstream: the `Player`/`MemberSlot` facts read by the playerbot guild values.
#[derive(Clone)]
pub(crate) struct GuildMembership {
    /// The guild id (`0` = guildless).
    pub(crate) guild_id: u32,
    /// The player's rank id (`0` = guild master).
    pub(crate) rank: u32,
    /// The guild's name.
    pub(crate) guild_name: String,
    /// The player's rank name.
    pub(crate) rank_name: String,
    /// The guild's GINFO text (the item brain parses its `Share:` section).
    pub(crate) guild_info: String,
    /// The player's own officer note (its `Craft:`/`Farm:`/`Kill:`/`Explore:` guild order).
    pub(crate) officer_note: String,
    /// The guild's current member count (shared by all members), so bots can read it in-map for the
    /// "leave large guild" overflow guard. `0` when guildless.
    pub(crate) member_count: u32,
    /// The rights bitmask of the player's own rank (the bot reads it for the guild manage-nearby
    /// promote/demote/invite gate). `0` when guildless. upstream: `Guild::GetRankRights`.
    pub(crate) rank_rights: u32,
    /// The guild's lowest (most junior) rank id, shared by all members — the demote floor. `0` when
    /// guildless. upstream: `Guild::GetLowestRank`.
    pub(crate) lowest_rank: u32,
}

/// A command sent to the world registry.
/// A snapshot of an online player's petition-relevant status, resolved from the world registry's
/// online directory + guild registry. upstream: the `Player` reads in the petition sign/offer
/// pre-checks (`GetTeam`, `GetGuildId`, `GetGuildIdInvited`).
#[derive(Clone, Copy)]
pub(crate) struct PetitionPlayerInfo {
    /// Whether the player is on the Alliance team (else Horde). upstream: `Player::GetTeam`.
    pub(crate) alliance: bool,
    /// Whether the player already belongs to a guild. upstream: `Player::GetGuildId`.
    pub(crate) in_guild: bool,
    /// Whether the player has a pending guild invite. upstream: `Player::GetGuildIdInvited`.
    pub(crate) invited: bool,
}

/// One guild client request. The world registry (the cross-map owner) resolves names against the
/// online directory and drives the [`guilds::GuildRegistry`]. upstream: the `GuildHandler` opcodes.
pub enum GuildRequest {
    /// `CMSG_GUILD_CREATE` — found a guild with this name (the creator becomes guild master).
    Create {
        /// The new guild's name.
        name: String,
    },
    /// `CMSG_GUILD_QUERY` — the client asks for a guild's name/ranks/emblem by id.
    Query {
        /// The queried guild id.
        guild_id: u32,
    },
    /// `CMSG_GUILD_INVITE` — invite the named character into the inviter's guild.
    Invite {
        /// The invited character's name.
        target_name: String,
    },
    /// `CMSG_GUILD_ACCEPT` — accept the pending guild invite.
    Accept,
    /// `CMSG_GUILD_DECLINE` — refuse the pending guild invite.
    Decline,
    /// `CMSG_GUILD_INFO` — the founding date + member/account counts.
    Info,
    /// `CMSG_GUILD_ROSTER` — the full member list.
    Roster,
    /// `CMSG_GUILD_PROMOTE` — raise the named member one rank.
    Promote {
        /// The promoted member's name.
        name: String,
    },
    /// `CMSG_GUILD_DEMOTE` — lower the named member one rank.
    Demote {
        /// The demoted member's name.
        name: String,
    },
    /// `CMSG_GUILD_SET_PUBLIC_NOTE` — set the named member's public note.
    SetPublicNote {
        /// The member's name.
        name: String,
        /// The new public note.
        note: String,
    },
    /// `CMSG_GUILD_SET_OFFICER_NOTE` — set the named member's officer note.
    SetOfficerNote {
        /// The member's name.
        name: String,
        /// The new officer note.
        note: String,
    },
    /// `CMSG_GUILD_LEAVE` — leave the guild (disbanding it if the leader leaves).
    Leave,
    /// `CMSG_GUILD_REMOVE` — kick the named member.
    Remove {
        /// The kicked member's name.
        name: String,
    },
    /// `CMSG_GUILD_DISBAND` — the leader disbands the guild.
    Disband,
    /// `CMSG_GUILD_LEADER` — hand leadership to the named member.
    SetLeader {
        /// The new leader's name.
        name: String,
    },
    /// `CMSG_GUILD_MOTD` — set the message of the day.
    SetMotd {
        /// The new MOTD.
        motd: String,
    },
    /// `CMSG_GUILD_INFO_TEXT` — set the guild info text.
    SetInfo {
        /// The new info text.
        info: String,
    },
    /// `CMSG_GUILD_RANK` — rename a rank and set its rights (leader only).
    SetRank {
        /// The rank id.
        rank_id: u32,
        /// The new rights mask.
        rights: u32,
        /// The new rank name.
        name: String,
    },
    /// `CMSG_GUILD_ADD_RANK` — append a new rank (leader only).
    AddRank {
        /// The new rank's name.
        name: String,
    },
    /// `CMSG_GUILD_DEL_RANK` — drop the lowest rank (leader only).
    DelRank,
    /// `CMSG_MESSAGECHAT` Guild/Officer — fan a chat line to the guild (or its officers).
    Chat {
        /// Whether this is officer chat (else guild chat).
        officer: bool,
        /// The wire language id.
        language: u32,
        /// The chat line.
        message: String,
    },
    /// `MSG_SAVE_GUILD_EMBLEM` (after the map verified the tabard vendor, leader, and payment):
    /// store the guild's emblem/tabard. upstream: `Guild::SetEmblem`.
    SetEmblem {
        /// Emblem style.
        style: u32,
        /// Emblem color.
        color: u32,
        /// Border style.
        border_style: u32,
        /// Border color.
        border_color: u32,
        /// Background color.
        background: u32,
    },
}

/// Loads every persisted guild (with its ranks and members) at startup. upstream:
/// `GuildMgr::LoadGuilds`.
/// The stored race of each of `guids`, keyed by low guid. `vanilla.guild_member` has no race
/// column, but the cross-faction gates need the (possibly offline) leader's team, so the roster
/// carries it in memory; a member with no character row is simply absent here and keeps race `0`,
/// which reads as upstream's `TEAM_NONE`.
///
/// upstream: the `SELECT race FROM characters` of `ObjectMgr::GetPlayerTeamByGUID`
async fn member_races(pool: &PgPool, guids: &[ObjectGuid]) -> HashMap<i32, u8> {
    let low: Vec<i32> = guids
        .iter()
        .map(|guid| i32::try_from(guid.counter()).unwrap_or(0))
        .collect();
    // `guid` is `integer` and `race` is `smallint`, so the row decodes as `(i32, i16)`.
    sqlx::query_as::<_, (i32, i16)>("SELECT guid, race FROM vanilla.character WHERE guid = ANY($1)")
        .bind(&low)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(guid, race)| Some((guid, u8::try_from(race).ok()?)))
        .collect()
}

/// Every persisted guild roster, grouped by guild id, with each member's race resolved from their
/// character row. upstream: `Guild::LoadMembersFromDB`
async fn load_guild_members(pool: &PgPool) -> HashMap<i32, Vec<guilds::MemberSlot>> {
    let member_rows = sqlx::query!(
        "SELECT guild_id, player_guid, player_name, rank_id, level, class, zone, account_id, \
                public_note, officer_note, logout_unix FROM vanilla.guild_member"
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let races = member_races(
        pool,
        &member_rows
            .iter()
            .map(|row| ObjectGuid::from_raw(u64::from_ne_bytes(row.player_guid.to_ne_bytes())))
            .collect::<Vec<_>>(),
    )
    .await;
    let mut members_by_guild: HashMap<i32, Vec<guilds::MemberSlot>> = HashMap::new();
    for row in member_rows {
        let guid = ObjectGuid::from_raw(u64::from_ne_bytes(row.player_guid.to_ne_bytes()));
        members_by_guild
            .entry(row.guild_id)
            .or_default()
            .push(guilds::MemberSlot {
                guid,
                name: row.player_name,
                rank: u32::try_from(row.rank_id).unwrap_or(0),
                level: u8::try_from(row.level).unwrap_or(1),
                class: u8::try_from(row.class).unwrap_or(1),
                race: i32::try_from(guid.counter())
                    .ok()
                    .and_then(|low| races.get(&low).copied())
                    .unwrap_or(0),
                zone: u32::try_from(row.zone).unwrap_or(0),
                account_id: u32::try_from(row.account_id).unwrap_or(0),
                public_note: row.public_note,
                officer_note: row.officer_note,
                logout_time: row.logout_unix,
            });
    }
    members_by_guild
}

pub(crate) async fn load_guilds(pool: &PgPool) -> Vec<guilds::Guild> {
    let guild_rows = match sqlx::query!(
        "SELECT id, name, leader_guid, motd, info, created_unix, emblem_style, emblem_color, \
                border_style, border_color, background_color FROM vanilla.guild ORDER BY id"
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(?err, "could not load guilds");
            return Vec::new();
        }
    };
    let rank_rows = sqlx::query!(
        "SELECT guild_id, rank_id, name, rights FROM vanilla.guild_rank ORDER BY guild_id, rank_id"
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut ranks_by_guild: HashMap<i32, Vec<guilds::RankInfo>> = HashMap::new();
    for row in rank_rows {
        ranks_by_guild
            .entry(row.guild_id)
            .or_default()
            .push(guilds::RankInfo {
                name: row.name,
                rights: u32::from_ne_bytes(row.rights.to_ne_bytes()),
            });
    }
    let mut members_by_guild = load_guild_members(pool).await;
    let mut out = Vec::new();
    for row in guild_rows {
        let ranks = ranks_by_guild.remove(&row.id).unwrap_or_default();
        let members = members_by_guild.remove(&row.id).unwrap_or_default();
        if ranks.len() < guilds::GUILD_RANKS_MIN_COUNT || members.is_empty() {
            continue;
        }
        let mut guild = guilds::Guild {
            id: u32::try_from(row.id).unwrap_or(0),
            name: row.name,
            leader: ObjectGuid::from_raw(u64::from_ne_bytes(row.leader_guid.to_ne_bytes())),
            motd: row.motd,
            info: row.info,
            created_unix: row.created_unix,
            emblem_style: u32::from_ne_bytes(row.emblem_style.to_ne_bytes()),
            emblem_color: u32::from_ne_bytes(row.emblem_color.to_ne_bytes()),
            border_style: u32::from_ne_bytes(row.border_style.to_ne_bytes()),
            border_color: u32::from_ne_bytes(row.border_color.to_ne_bytes()),
            background_color: u32::from_ne_bytes(row.background_color.to_ne_bytes()),
            ranks,
            members,
        };
        // Demote any member whose stored rank no longer exists. upstream: LoadMembersFromDB.
        guild.clamp_member_ranks();
        // Repair the leadership structure (dangling leader / wrong-rank GM / stray GM); drop the
        // guild if no leader can be established. upstream: GuildMgr's CheckGuildStructure on load.
        if !guild.check_structure() {
            tracing::warn!(
                guild = guild.id,
                "dropping guild with no establishable leader"
            );
            continue;
        }
        out.push(guild);
    }
    out
}

/// Persists every guild the registry marked dirty, and drops the charters and signatures of
/// everyone who joined a guild meanwhile — a signature given to another charter must stop
/// counting toward it once the signer is guilded, so that charter cannot be turned in short of
/// the signature minimum.
///
/// upstream: the per-change `Guild` DB writes, plus classic/src/game/Guilds/Guild.cpp
/// `Guild::AddMember` → `Player::RemovePetitionsAndSigns`
pub(crate) fn persist_dirty_guilds(pool: &PgPool, registry: &mut guilds::GuildRegistry) {
    for id in registry.take_dirty() {
        persist_guild(pool.clone(), registry, id);
    }
    for joined in registry.take_joined() {
        let pool = pool.clone();
        tokio::spawn(async move {
            let guid = joined.counter();
            if let Err(err) =
                crate::entities::deleted_characters::remove_petitions_and_signs(&pool, guid).await
            {
                tracing::error!(
                    guid,
                    ?err,
                    "could not remove a new guild member's charters and signatures"
                );
            }
        });
    }
}

/// Persists a guild after a change: saves it (with ranks + members) when it still exists, else
/// deletes it (cascade). upstream: the per-change `Guild` DB writes / `Guild::Disband`'s deletes.
pub(crate) fn persist_guild(pool: PgPool, registry: &guilds::GuildRegistry, id: u32) {
    let id_signed = i32::try_from(id).unwrap_or(0);
    let snapshot = registry.guild(id).map(|g| {
        let ranks: Vec<(i16, String, i32)> = g
            .ranks
            .iter()
            .enumerate()
            .map(|(idx, info)| {
                (
                    i16::try_from(idx).unwrap_or(0),
                    info.name.clone(),
                    i32::from_ne_bytes(info.rights.to_ne_bytes()),
                )
            })
            .collect();
        let members: Vec<GuildMemberRow> = g
            .members
            .iter()
            .map(|m| GuildMemberRow {
                guid: i64::from_ne_bytes(m.guid.raw().to_ne_bytes()),
                name: m.name.clone(),
                rank: i16::try_from(m.rank).unwrap_or(0),
                level: i16::from(m.level),
                class: i16::from(m.class),
                zone: i32::try_from(m.zone).unwrap_or(0),
                account_id: i32::try_from(m.account_id).unwrap_or(0),
                public_note: m.public_note.clone(),
                officer_note: m.officer_note.clone(),
                logout_unix: m.logout_time,
            })
            .collect();
        GuildRow {
            name: g.name.clone(),
            leader: i64::from_ne_bytes(g.leader.raw().to_ne_bytes()),
            motd: g.motd.clone(),
            info: g.info.clone(),
            created_unix: g.created_unix,
            emblem: [
                i32::from_ne_bytes(g.emblem_style.to_ne_bytes()),
                i32::from_ne_bytes(g.emblem_color.to_ne_bytes()),
                i32::from_ne_bytes(g.border_style.to_ne_bytes()),
                i32::from_ne_bytes(g.border_color.to_ne_bytes()),
                i32::from_ne_bytes(g.background_color.to_ne_bytes()),
            ],
            ranks,
            members,
        }
    });
    // Ordered on the guild id so a save and a later delete of the same guild can't reorder.
    crate::persist::submit(u64::from(id), async move {
        let result = match snapshot {
            Some(row) => save_guild(&pool, id_signed, row).await,
            None => sqlx::query!("DELETE FROM vanilla.guild WHERE id = $1", id_signed)
                .execute(&pool)
                .await
                .map(|_| ()),
        };
        if let Err(err) = result {
            tracing::error!(?err, id, "could not persist guild");
        }
    });
}

/// A guild member row staged for persistence.
pub(crate) struct GuildMemberRow {
    guid: i64,
    name: String,
    rank: i16,
    level: i16,
    class: i16,
    zone: i32,
    account_id: i32,
    public_note: String,
    officer_note: String,
    logout_unix: i64,
}

/// A guild row staged for persistence (plus its ranks and members).
pub(crate) struct GuildRow {
    name: String,
    leader: i64,
    motd: String,
    info: String,
    created_unix: i64,
    emblem: [i32; 5],
    ranks: Vec<(i16, String, i32)>,
    members: Vec<GuildMemberRow>,
}

/// Upserts a guild and rewrites its ranks and members in one transaction.
pub(crate) async fn save_guild(pool: &PgPool, id: i32, row: GuildRow) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO vanilla.guild \
             (id, name, leader_guid, motd, info, created_unix, emblem_style, emblem_color, \
              border_style, border_color, background_color) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (id) DO UPDATE SET \
             name = $2, leader_guid = $3, motd = $4, info = $5, emblem_style = $7, \
             emblem_color = $8, border_style = $9, border_color = $10, background_color = $11",
        id,
        row.name,
        row.leader,
        row.motd,
        row.info,
        row.created_unix,
        row.emblem[0],
        row.emblem[1],
        row.emblem[2],
        row.emblem[3],
        row.emblem[4],
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM vanilla.guild_rank WHERE guild_id = $1", id)
        .execute(&mut *tx)
        .await?;
    for (rank_id, name, rights) in row.ranks {
        sqlx::query!(
            "INSERT INTO vanilla.guild_rank (guild_id, rank_id, name, rights) \
             VALUES ($1, $2, $3, $4)",
            id,
            rank_id,
            name,
            rights,
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!("DELETE FROM vanilla.guild_member WHERE guild_id = $1", id)
        .execute(&mut *tx)
        .await?;
    for member in row.members {
        sqlx::query!(
            "INSERT INTO vanilla.guild_member \
                 (guild_id, player_guid, player_name, rank_id, level, class, zone, account_id, \
                  public_note, officer_note, logout_unix) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            id,
            member.guid,
            member.name,
            member.rank,
            member.level,
            member.class,
            member.zone,
            member.account_id,
            member.public_note,
            member.officer_note,
            member.logout_unix,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Sends a `SMSG_GUILD_COMMAND_RESULT` (the error/feedback toast). upstream:
/// `WorldSession::SendGuildCommandResult`.
#[expect(
    clippy::needless_pass_by_value,
    reason = "the ~30 call sites already hold an owned String (often just built or cloned); \
              only this function's own body needs a borrow"
)]
pub(crate) fn send_guild_result(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    command: GuildCommand,
    string: String,
    result: GuildCommandResult,
) {
    // `GuildCommand`/`GuildCommandResult` stay as domain-level labels for readability at the many
    // call sites; the wire itself only ever carries the plain `u32`s their `.as_int()` gives.
    let (opcode, body) = wire::server::guild::command_result(
        u32::from(command.get()),
        &string,
        u32::from(result.get()),
    );
    send_raw_to(online, player, opcode, body);
}

/// Builds one roster entry: live stats when the member is online, the stored last-seen snapshot
/// (with a logout age) when offline. upstream: `Guild::Roster`'s per-member loop.
///
/// `class`/`zone` ride the wire as plain integers (`uint8`/`uint32`), not through the typed
/// crate's `Class`/`Area` enums — this removes another instance of the already-documented
/// Area/Class closed-enum latent shape (see `WIRE_MIGRATION.md`), since a class or zone id outside
/// either enum's known range used to fall back to `Warrior`/`None` instead of the real value.
pub(crate) fn guild_member_entry(
    slot: &guilds::MemberSlot,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    show_officer_note: bool,
    now: i64,
) -> wire::server::guild::RosterMember {
    let officer_note = if show_officer_note {
        slot.officer_note.clone()
    } else {
        String::new()
    };
    let (online_now, level, class, zone, logout_days) = if let Some(entry) = online.get(&slot.guid)
    {
        (
            true,
            u8::try_from(entry.party_stats.level).unwrap_or(slot.level),
            entry.class,
            u32::from(entry.party_stats.zone),
            0.0,
        )
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a logout age of days is fine as an approximate f32"
        )]
        let days = (now - slot.logout_time).max(0) as f32 / 86_400.0;
        (false, slot.level, slot.class, slot.zone, days)
    };
    wire::server::guild::RosterMember {
        guid: slot.guid.raw(),
        online: online_now,
        name: slot.name.clone(),
        rank: slot.rank,
        level,
        class,
        zone,
        logout_days,
        public_note: slot.public_note.clone(),
        officer_note,
    }
}

/// Sends `SMSG_GUILD_ROSTER`. With `to` set it goes to that one viewer (officer notes shown if they
/// have the right); otherwise it broadcasts to every online member with officer notes hidden.
/// upstream: `Guild::Roster` (session vs broadcast).
pub(crate) fn send_guild_roster(
    registry: &guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    guild_id: u32,
    to: Option<ObjectGuid>,
) {
    let Some(guild) = registry.guild(guild_id) else {
        return;
    };
    let now = jiff::Timestamp::now().as_second();
    let viewer_sees_officer_notes = to.is_some_and(|viewer| {
        guild
            .rank_of(viewer)
            .is_some_and(|rank| guild.has_right(rank, guilds::rights::VIEW_OFFICER_NOTE))
    });
    if let Some(viewer) = to {
        let (opcode, body) = build_guild_roster(guild, online, viewer_sees_officer_notes, now);
        send_raw_to(online, viewer, opcode, body);
    } else {
        let (opcode, body) = build_guild_roster(guild, online, false, now);
        for member in &guild.members {
            send_raw_to(online, member.guid, opcode, body.clone());
        }
    }
}

/// Builds the `SMSG_GUILD_ROSTER` body: member count, MOTD, GINFO, the rank-rights table, then one
/// entry per member. upstream: `Guild::Roster`
fn build_guild_roster(
    guild: &guilds::Guild,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    show_officer: bool,
    now: i64,
) -> (wire::ServerOpcode, Vec<u8>) {
    let rights: Vec<u32> = guild.ranks.iter().map(|r| r.rights).collect();
    let members: Vec<wire::server::guild::RosterMember> = guild
        .members
        .iter()
        .map(|slot| guild_member_entry(slot, online, show_officer, now))
        .collect();
    wire::server::guild::roster(&guild.motd, &guild.info, &rights, &members)
}

/// Sends `SMSG_GUILD_QUERY_RESPONSE` (name, the ten rank names, emblem). upstream: `Guild::Query`.
pub(crate) fn send_guild_query(
    registry: &guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    guild_id: u32,
    to: ObjectGuid,
) {
    let Some(guild) = registry.guild(guild_id) else {
        return;
    };
    let (opcode, body) = build_guild_query(guild);
    send_raw_to(online, to, opcode, body);
}

/// Builds the `SMSG_GUILD_QUERY_RESPONSE` body. Always ten rank names — a guild with fewer ranks
/// pads with empty (null) strings. upstream: `Guild::Query` (the "show always 10 ranks" loop)
fn build_guild_query(guild: &guilds::Guild) -> (wire::ServerOpcode, Vec<u8>) {
    let rank_names: Vec<String> = guild.ranks.iter().map(|r| r.name.clone()).collect();
    wire::server::guild::query_response(
        guild.id,
        &guild.name,
        &rank_names,
        [
            guild.emblem_style,
            guild.emblem_color,
            guild.border_style,
            guild.border_color,
            guild.background_color,
        ],
    )
}

/// The guild half of a member's login: the arriving member is shown the guild's message of the
/// day, then the whole guild is told they signed on.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
/// (`SMSG_GUILD_EVENT` `GE_MOTD` to the player, then `guild->BroadcastEvent(GE_SIGNED_ON, …)`)
pub(crate) fn announce_sign_on(
    registry: &guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    guild_id: u32,
    member: ObjectGuid,
    name: String,
) {
    let Some(guild) = registry.guild(guild_id) else {
        return;
    };
    // "Sent guild-motd": `GE_MOTD`, one string, no guid — to the arriving member only.
    let (opcode, body) = wire::server::guild::event(GuildEvent::MOTD.get(), &[&guild.motd], 0);
    send_raw_to(online, member, opcode, body);
    broadcast_guild_event(
        registry,
        online,
        guild_id,
        GuildEvent::SIGNED_ON,
        &[name],
        Some(member),
    );
}

/// Broadcasts a `SMSG_GUILD_EVENT` to every online guild member. The join / leave / sign-on /
/// sign-off events carry the acting player's guid (`actor`); the others pass `None`, which the
/// layout writes as an ABSENT field rather than a zero one. Off the typed lane because that
/// crate's model drops the trailing guid entirely; the layout is
/// [`wire::server::guild::event`]. upstream: `Guild::BroadcastEvent`.
pub(crate) fn broadcast_guild_event(
    registry: &guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    guild_id: u32,
    event: GuildEvent,
    descriptions: &[String],
    actor: Option<ObjectGuid>,
) {
    let Some(guild) = registry.guild(guild_id) else {
        return;
    };
    let strings: Vec<&str> = descriptions.iter().map(String::as_str).collect();
    let (opcode, body) =
        wire::server::guild::event(event.get(), &strings, actor.map_or(0, ObjectGuid::raw));
    for member in &guild.members {
        send_raw_to(online, member.guid, opcode, body.clone());
    }
}

/// Fans a guild- or officer-chat line to the members who may listen. upstream:
/// `Guild::BroadcastToGuild` / `BroadcastToOfficers` (the `GR_RIGHT_*CHAT*` gate).
pub(crate) fn fan_guild_chat(
    registry: &guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    officer: bool,
    language: u32,
    message: &str,
) {
    let Some(guild) = registry.guild_of(player) else {
        return;
    };
    // The speaker needs the speak right; listeners need the listen right.
    let speak = if officer {
        guilds::rights::OFFCHAT_SPEAK
    } else {
        guilds::rights::GCHAT_SPEAK
    };
    let listen = if officer {
        guilds::rights::OFFCHAT_LISTEN
    } else {
        guilds::rights::GCHAT_LISTEN
    };
    if !guild
        .rank_of(player)
        .is_some_and(|rank| guild.has_right(rank, speak))
    {
        return;
    }
    // upstream: GetChatTag() stamp on the speaker's guild/officer line.
    let tag = online
        .get(&player)
        .map_or(chat_wire::CHAT_TAG_NONE, online_chat_tag);
    // Guild and officer lines are always readable: whatever language was typed goes out as
    // `LANG_UNIVERSAL`, and only an addon frame keeps `LANG_ADDON`.
    // upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    // (`BroadcastToGuild(.., lang == LANG_ADDON ? LANG_ADDON : LANG_UNIVERSAL)`)
    let language = if language == wire::server::chat::LANG_ADDON {
        wire::server::chat::LANG_ADDON
    } else {
        wire::server::chat::LANG_UNIVERSAL
    };
    let chat_type = if officer {
        wire::server::chat::CHAT_MSG_OFFICER
    } else {
        wire::server::chat::CHAT_MSG_GUILD
    };
    let speaker = chat_wire::ChatSpeaker::from_unit(chat_type, player);
    for member in &guild.members {
        // A listener who has ignored the speaker is skipped, like the rest of chat fan-out.
        // upstream: Guild::BroadcastToGuild/BroadcastToOfficers — `!pl->GetSocial()->HasIgnore`.
        let ignores_speaker = online
            .get(&member.guid)
            .is_some_and(|entry| entry.ignores.contains(&player));
        if guild.has_right(member.rank, listen) && !ignores_speaker {
            let (opcode, body) = speaker.line(language, message, tag);
            send_raw_to(online, member.guid, opcode, body);
        }
    }
}

/// The guild's team (`true` = Alliance), derived from the leader's stored race — so it answers
/// whether or not anybody is online, exactly like the `SELECT race FROM characters` fallback of
/// `GetPlayerTeamByGUID`. `None` is upstream's `TEAM_NONE`: no such guild, or a leader with no
/// character row. Since `TEAM_NONE` equals neither `ALLIANCE` nor `HORDE`, a caller must treat
/// `None` as a *mismatch*, not as "skip the check".
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetPlayerTeamByGUID`
pub(crate) fn guild_team(registry: &guilds::GuildRegistry, guild_id: u32) -> Option<bool> {
    let guild = registry.guild(guild_id)?;
    let leader = guild.leader;
    let race = guild
        .members
        .iter()
        .find(|member| member.guid == leader)
        .map_or(0, |member| member.race);
    (race != 0).then(|| is_alliance_race(race))
}

/// Builds a guild [`NewMember`](guilds::NewMember) from a live online entry.
pub(crate) fn new_guild_member(guid: ObjectGuid, entry: &OnlinePlayer) -> guilds::NewMember {
    guilds::NewMember {
        guid,
        name: entry.name.clone(),
        level: u8::try_from(entry.party_stats.level).unwrap_or(1),
        class: entry.class,
        race: entry.race,
        zone: u32::from(entry.party_stats.zone),
        account_id: entry.account_id,
    }
}

/// The race stored on a character row, for a player who may be offline. `None` means there is no
/// such character — upstream's `TEAM_NONE`, which mismatches both teams in every cross-faction
/// gate. upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetPlayerTeamByGUID`
pub(crate) async fn stored_race(pool: &PgPool, guid: ObjectGuid) -> Option<u8> {
    // `vanilla.character.race` is `smallint`, so it decodes as `i16` — asking sqlx for an `i32`
    // fails the type check at runtime and silently yields "no row".
    sqlx::query_scalar::<_, i16>("SELECT race FROM vanilla.character WHERE guid = $1")
        .bind(i32::try_from(guid.counter()).unwrap_or(0))
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .and_then(|race| u8::try_from(race).ok())
}

/// Builds a guild [`NewMember`](guilds::NewMember) for a player who may be offline: from the live
/// online entry, else from their character row. Returns `None` if the character no longer exists.
pub(crate) async fn guild_member_for(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    guid: ObjectGuid,
) -> Option<guilds::NewMember> {
    if let Some(entry) = online.get(&guid) {
        return Some(new_guild_member(guid, entry));
    }
    match entities::guild_member_data(pool, guid.counter()).await {
        Ok(Some((name, level, class, zone, account_id))) => Some(guilds::NewMember {
            guid,
            name,
            level,
            class,
            race: stored_race(pool, guid).await.unwrap_or(0),
            zone,
            account_id,
        }),
        _ => None,
    }
}

/// Founds a guild from a turned-in charter: `owner` becomes the guild master and the `signers` join
/// at the lowest rank. Returns whether the guild was created (a taken name / already-guilded owner
/// fails). upstream: the `Guild::Create` + `AddMember` loop of `HandleTurnInPetitionOpcode`.
// One parameter per collaborator the upstream `Guild::Create` reaches through `sObjectMgr`/`sWorld`
// globals; bundling them would only hide which ones this path actually touches.
#[expect(clippy::too_many_arguments)]
pub(crate) async fn create_guild_from_petition(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    pool: &PgPool,
    strings: &MangosStrings,
    owner: ObjectGuid,
    name: String,
    signers: &[ObjectGuid],
) -> bool {
    let now = jiff::Timestamp::now().as_second();
    let Some(founder) = guild_member_for(online, pool, owner).await else {
        return false;
    };
    let locale = founder_locale(online, owner);
    let id = match registry.create(founder, name.clone(), now, strings, locale) {
        Ok(id) => id,
        Err(result) => {
            send_guild_result(online, owner, GuildCommand::CREATE_S, name, result);
            return false;
        }
    };
    set_guild_on_maps(registry, maps, owner, id, guilds::GR_GUILDMASTER);
    let lowest = registry.guild(id).map_or(0, guilds::Guild::lowest_rank);
    for &signer in signers {
        if signer == owner {
            continue;
        }
        let Some(member) = guild_member_for(online, pool, signer).await else {
            continue;
        };
        if registry.add_member(id, member, now).is_ok() {
            set_guild_on_maps(registry, maps, signer, id, lowest);
            // Tell an online signee they founded the guild (result code 0 = success).
            send_guild_result(
                online,
                signer,
                GuildCommand::FOUNDER_S,
                name.clone(),
                GuildCommandResult::PLAYER_NO_MORE_IN_GUILD,
            );
        }
    }
    // A bot that founds its own guild gives it a random emblem and opens up the mid ranks (so its
    // recruits can chat, invite, and edit public notes). upstream: the post-turn-in `SetEmblem` +
    // `SetRankRights(2/3/4)` block of `PetitionTurnInAction`. Human-founded guilds keep the defaults.
    if online.get(&owner).is_some_and(|entry| entry.is_bot) {
        let mut rng = rand::rng();
        registry.set_emblem(
            id,
            rng.random_range(0..=180), // style
            rng.random_range(0..=17),  // color
            rng.random_range(0..=7),   // border style
            rng.random_range(0..=17),  // border color
            rng.random_range(0..=51),  // background colour
        );
        let chat = guilds::rights::GCHAT_LISTEN | guilds::rights::GCHAT_SPEAK;
        // Rank 2 (veteran): chat + invite + edit public note; ranks 3/4: chat + edit public note.
        registry.set_rank_rights(
            id,
            2,
            chat | guilds::rights::INVITE | guilds::rights::EDIT_PUBLIC_NOTE,
        );
        registry.set_rank_rights(id, 3, chat | guilds::rights::EDIT_PUBLIC_NOTE);
        registry.set_rank_rights(id, 4, chat | guilds::rights::EDIT_PUBLIC_NOTE);
    }
    send_guild_query(registry, online, id, owner);
    send_guild_roster(registry, online, id, Some(owner));
    true
}

/// Founds a guild led by `leader` for the random-bot factory, returning the new guild id (`0` on
/// failure). Unlike [`create_guild_from_petition`] there are no signers and no client packets: the
/// factory only needs the guild created in the authoritative registry (and the leader's in-map
/// `PLAYER_GUILDID` updated). The caller persists the registry's dirty set. upstream:
/// `RandomPlayerbotFactory::CreateRandomGuilds`' `Guild::Create` + leader `AddMember`.
#[cfg(feature = "playerbots")]
pub(crate) async fn create_random_bot_guild(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    pool: &PgPool,
    strings: &MangosStrings,
    leader: ObjectGuid,
    name: String,
) -> u32 {
    let now = jiff::Timestamp::now().as_second();
    let Some(founder) = guild_member_for(online, pool, leader).await else {
        return 0;
    };
    let locale = founder_locale(online, leader);
    match registry.create(founder, name, now, strings, locale) {
        Ok(id) => {
            set_guild_on_maps(registry, maps, leader, id, guilds::GR_GUILDMASTER);
            id
        }
        Err(_) => 0,
    }
}

/// Tells every map a player's guild membership changed, so whichever map owns them updates the
/// `PLAYER_GUILDID`/`PLAYER_GUILDRANK` fields. upstream: `Player::SetInGuild`/`SetRank`.
pub(crate) fn set_guild_on_maps(
    registry: &guilds::GuildRegistry,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    guild_id: u32,
    rank: u32,
) {
    // Resolve the guild + rank names, GINFO, and the player's own officer note so bots can read them
    // in-map (all empty when guildless).
    let membership = registry.guild(guild_id).map_or_else(
        || GuildMembership {
            guild_id,
            rank,
            guild_name: String::new(),
            rank_name: String::new(),
            guild_info: String::new(),
            officer_note: String::new(),
            member_count: 0,
            rank_rights: 0,
            lowest_rank: 0,
        },
        |guild| GuildMembership {
            guild_id,
            rank,
            guild_name: guild.name.clone(),
            rank_name: guild.rank_name(rank),
            guild_info: guild.info.clone(),
            officer_note: guild
                .member(player)
                .map_or_else(String::new, |slot| slot.officer_note.clone()),
            member_count: u32::try_from(guild.members.len()).unwrap_or(u32::MAX),
            rank_rights: guild.rank_rights(rank),
            lowest_rank: guild.lowest_rank(),
        },
    );
    for map in maps.values() {
        map.set_guild(player, membership.clone());
    }
}

/// Tells every map that `player` was offered `guild_id`'s invite (`declined = false`) or refused it
/// (`declined = true`), so whichever map owns them records it in the per-map bot solicitation
/// memory. Broadcast like [`set_guild_on_maps`] because the world registry does not track which map
/// a player is on; the receiving map ignores the note unless the player is resident, so exactly one
/// map keeps the entry.
///
/// upstream: no counterpart — playerbots gates only on `Player::GetGuildIdInvited`, a *pending*
/// invite, and `HandleGuildDeclineOpcode` clears that while recording nothing.
#[cfg(feature = "playerbots")]
pub(crate) fn note_guild_offer_on_maps(
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    guild_id: u32,
    declined: bool,
) {
    for map in maps.values() {
        map.note_guild_offer(player, guild_id, declined);
    }
}

/// A guild invite sent to a server-side bot reaches that bot's map task: a bot has no session, so
/// the `SMSG_GUILD_INVITE` popup is dropped for it and the invite stayed pending for good — every
/// later invite then answered "already invited to a guild". The bot answers it (accept or decline)
/// on its map. upstream: `WorldPacketHandlerStrategy`'s "guild invite" packet trigger →
/// `GuildAcceptAction`.
#[cfg(feature = "playerbots")]
fn forward_guild_invite_to_bot(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    bot: ObjectGuid,
    inviter: ObjectGuid,
) {
    let (Some(target), Some(from)) = (online.get(&bot), online.get(&inviter)) else {
        return;
    };
    if !target.is_bot {
        return;
    }
    if let Some(handle) = maps.get(&(target.map_id, target.instance_id)) {
        handle.deliver_bot_guild_invite(
            bot,
            inviter,
            from.is_gm(),
            super::chat_state::bot_chat_facts(from),
        );
    }
}

/// The class-capability guild role facts for a member of `class` (vanilla has no server spec):
/// tank/heal from [`lfg::class_roles`], ranged from the class (Hunter/Priest/Mage/Warlock, matching
/// the bot AI's `is_ranged_dps_class`). `has_bot_ai` is passed through (a real player matches any
/// role filter). upstream: the `PlayerbotAI::IsTank`/`IsHeal`/`IsRanged` reads in `MatchesPlayer`.
#[cfg(feature = "playerbots")]
pub(crate) fn class_guild_role(class: u8, has_bot_ai: bool) -> guild_share::GuildMemberRole {
    /// Ranged classes (Hunter / Priest / Mage / Warlock).
    const RANGED_CLASSES: [u8; 4] = [3, 5, 8, 9];
    let roles = lfg::class_roles(class);
    guild_share::GuildMemberRole {
        has_bot_ai,
        is_tank: roles & lfg::ROLE_TANK != 0,
        is_heal: roles & lfg::ROLE_HEALER != 0,
        is_ranged: RANGED_CLASSES.contains(&class),
    }
}

/// Recompute `guild_id`'s shared-item deficits from its published `Share:` list and the latest
/// per-map member reports, then push the result down to every map — but only when it changed since
/// the last push (`last`), so the report cadence doesn't re-broadcast an unchanged deficit. A guild
/// whose share list was cleared has its deficits dropped and an empty map pushed once. upstream:
/// `CountGuildFinishedItemDeficits` (the world loop is the cross-map `Guild::BroadcastWorker`).
#[cfg(feature = "playerbots")]
pub(crate) fn recompute_guild_deficits(
    guild_id: u32,
    share_lists: &HashMap<u32, Vec<guild_share::GuildShareEntry>>,
    reports: &HashMap<u32, HashMap<(u32, u32), Vec<guild_share::GuildMemberReport>>>,
    maps: &HashMap<(u32, u32), MapHandle>,
    last: &mut HashMap<u32, HashMap<u32, u32>>,
) {
    let Some(share_list) = share_lists.get(&guild_id) else {
        if last.remove(&guild_id).is_some() {
            for map in maps.values() {
                map.set_guild_item_deficits(guild_id, HashMap::new());
            }
        }
        return;
    };
    let members = reports
        .get(&guild_id)
        .into_iter()
        .flat_map(HashMap::values)
        .flatten()
        .cloned();
    let deficits = guild_share::compute_guild_deficits(share_list, members);
    if last.get(&guild_id) == Some(&deficits) {
        return;
    }
    last.insert(guild_id, deficits.clone());
    for map in maps.values() {
        map.set_guild_item_deficits(guild_id, deficits.clone());
    }
}

/// Which character a `.guild` leaf acts on, once the issuer's map has resolved the optional
/// `[$player]` argument.
///
/// Upstream answers both arms in one process: with no name `ExtractPlayerTarget` falls back to
/// `getSelectedPlayer()` — the selection, else the issuer themselves — and with one it searches the
/// realm-wide `ObjectAccessor`, then the character table for a name nobody online carries. Here the
/// two arms belong to two different tasks: only the issuer's map knows their selection, and only
/// the world registry sees the other maps and the database. So the map resolves the first arm
/// before it sends, and this task resolves the second.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractPlayerTarget` (:3255)
#[derive(Debug, Clone)]
pub(crate) enum GuildGmTarget {
    /// No name was typed: the issuer's selection, else the issuer, already resolved by their map.
    Selected(ObjectGuid),
    /// A named character, who may be on another map or offline entirely.
    Named(String),
}

/// A `.guild` GM command carrying its target as far as the issuer's map could resolve it.
///
/// upstream: classic/src/game/Chat/Chat.cpp `guildCommandTable` (:338)
#[derive(Debug, Clone)]
pub(crate) enum GuildGmRequest {
    /// `.guild create [$player] "guildname"`. upstream: `HandleGuildCreateCommand` (:2945)
    Create {
        /// Who becomes the new guild's master.
        target: GuildGmTarget,
        /// The name to found it under.
        guild: String,
    },
    /// `.guild invite [$player] "guildname"`. upstream: `HandleGuildInviteCommand` (:2979)
    Invite {
        /// Who joins.
        target: GuildGmTarget,
        /// The guild they join, which need not be the issuer's.
        guild: String,
    },
    /// `.guild uninvite [$player]`. upstream: `HandleGuildUninviteCommand` (:3005)
    Uninvite {
        /// Who leaves — the guild is whichever one they are in.
        target: GuildGmTarget,
    },
    /// `.guild rank [$player] <rank>`. upstream: `HandleGuildRankCommand` (:3026)
    Rank {
        /// Whose rank changes — the guild is whichever one they are in.
        target: GuildGmTarget,
        /// The new rank; `0` hands leadership over.
        rank: u32,
    },
    /// `.guild delete "guildname"`. upstream: `HandleGuildDeleteCommand` (:3070)
    Delete {
        /// The guild to disband.
        guild: String,
    },
}

/// Resolves a `.guild` target to an ONLINE character.
///
/// `.guild create` extracts its target through the `Player**` form of `ExtractPlayerTarget`, which
/// has no database fallback: an offline name is `LANG_PLAYER_NOT_FOUND` there and founds nothing.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractPlayerTarget` (:3255), the
/// `Player**`-only form
fn online_gm_target(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    target: &GuildGmTarget,
) -> Option<ObjectGuid> {
    match target {
        GuildGmTarget::Selected(guid) => online.contains_key(guid).then_some(*guid),
        GuildGmTarget::Named(name) => online
            .iter()
            .find(|(_, entry)| entry.name.eq_ignore_ascii_case(name))
            .map(|(&guid, _)| guid),
    }
}

/// Resolves a `.guild` target to a character, online or not — the guid-bearing form of
/// `ExtractPlayerTarget`, which falls back to `ObjectMgr::GetPlayerGuidByName` and so reaches
/// characters who are logged out. `.guild invite`, `uninvite` and `rank` all use it.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractPlayerTarget` (:3255)
async fn any_gm_target(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    target: &GuildGmTarget,
) -> Option<ObjectGuid> {
    match target {
        GuildGmTarget::Selected(guid) => Some(*guid),
        GuildGmTarget::Named(name) => match online_gm_target(online, target) {
            Some(guid) => Some(guid),
            None => match entities::find_character_by_name(pool, name).await {
                Ok(Some((counter, ..))) => {
                    Some(ObjectGuid::from_high_counter(HighGuid::Player, counter))
                }
                Ok(None) => None,
                Err(err) => {
                    tracing::error!(?err, name, "could not resolve a `.guild` target by name");
                    None
                }
            },
        },
    }
}

/// Handles a `.guild` GM command against the authoritative registry.
///
/// The guild each leaf works on is upstream's, not the issuer's: `create`, `invite` and `delete`
/// name one in quotes, and `uninvite`/`rank` take whichever guild their *target* already belongs
/// to. Targets may be offline, which is why this reaches the pool. Every refusal answers with the
/// string upstream sends — the three explicit ones, and `LANG_CMD_SYNTAX` for the arms that
/// `return false` (each `guildCommandTable` row carries an empty help text, so that is what
/// `ExecuteCommandInTable` prints).
///
/// upstream: classic/src/game/Chat/Level3.cpp the `guildCommandTable` handlers (:2945-3088)
pub(crate) async fn handle_guild_gm(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    pool: &PgPool,
    player: ObjectGuid,
    request: GuildGmRequest,
    strings: &MangosStrings,
) {
    let now = jiff::Timestamp::now().as_second();
    let issuer_locale = founder_locale(online, player);
    let refuse = |entry: i32| {
        let (opcode, body) = system_chat_line(strings.get(entry, issuer_locale));
        send_raw_to(online, player, opcode, body);
    };
    match request {
        GuildGmRequest::Create { target, guild } => {
            let Some(target) = online_gm_target(online, &target) else {
                return refuse(lang::PLAYER_NOT_FOUND);
            };
            // upstream: `if (target->GetGuildId()) { SendSysMessage(LANG_PLAYER_IN_GUILD); … }`.
            if registry.guild_id_of(target).is_some() {
                return refuse(lang::PLAYER_IN_GUILD);
            }
            let Some(founder) = guild_member_for(online, pool, target).await else {
                return refuse(lang::GUILD_NOT_CREATED);
            };
            let target_locale = founder_locale(online, target);
            // upstream: `Guild::Create` refuses a name another guild already carries, and the
            // handler answers LANG_GUILD_NOT_CREATED.
            let Ok(id) = registry.create(founder, guild, now, strings, target_locale) else {
                return refuse(lang::GUILD_NOT_CREATED);
            };
            set_guild_on_maps(registry, maps, target, id, guilds::GR_GUILDMASTER);
            send_guild_query(registry, online, id, target);
            send_guild_roster(registry, online, id, Some(target));
        }
        GuildGmRequest::Invite { target, guild } => {
            let Some(target) = any_gm_target(online, pool, &target).await else {
                return refuse(lang::PLAYER_NOT_FOUND);
            };
            // upstream: `sGuildMgr.GetGuildByName(glName)` — the guild is named, never the
            // issuer's, so a GM outside every guild can still staff one.
            let Some(guild_id) = registry.guild_id_by_name(&guild) else {
                return refuse(lang::CMD_SYNTAX);
            };
            // upstream: `AddMember` reads the character row when the target is offline, and
            // refuses one that does not exist.
            let Some(member) = guild_member_for(online, pool, target).await else {
                return refuse(lang::CMD_SYNTAX);
            };
            // upstream: `AddMember` refuses a character already in a guild, online or not.
            if registry.add_member(guild_id, member, now).is_err() {
                return refuse(lang::CMD_SYNTAX);
            }
            // upstream: `AddMember(target_guid, targetGuild->GetLowestRank())`.
            let rank = registry
                .guild(guild_id)
                .map_or(0, guilds::Guild::lowest_rank);
            set_guild_on_maps(registry, maps, target, guild_id, rank);
            send_guild_query(registry, online, guild_id, target);
            send_guild_roster(registry, online, guild_id, None);
        }
        GuildGmRequest::Uninvite { target } => {
            let Some(target) = any_gm_target(online, pool, &target).await else {
                return refuse(lang::PLAYER_NOT_FOUND);
            };
            // upstream: `target ? target->GetGuildId() : Player::GetGuildIdFromDB(target_guid)` —
            // the TARGET's guild. The registry holds every guild's whole roster, so the one lookup
            // answers for online and offline members alike.
            let Some(guild_id) = registry.guild_id_of(target) else {
                return refuse(lang::CMD_SYNTAX);
            };
            // upstream: `if (targetGuild->DelMember(target_guid)) targetGuild->Disband();`.
            if registry.remove_member(target) {
                disband_guild(registry, online, maps, guild_id);
            } else {
                set_guild_on_maps(registry, maps, target, 0, 0);
                send_guild_roster(registry, online, guild_id, None);
            }
        }
        GuildGmRequest::Rank { target, rank } => {
            let Some(target) = any_gm_target(online, pool, &target).await else {
                return refuse(lang::PLAYER_NOT_FOUND);
            };
            let Some(guild_id) = registry.guild_id_of(target) else {
                return refuse(lang::CMD_SYNTAX);
            };
            let Some(guild) = registry.guild(guild_id) else {
                return refuse(lang::CMD_SYNTAX);
            };
            // upstream: `if (newrank > targetGuild->GetLowestRank()) return false;`.
            if rank > guild.lowest_rank() {
                return refuse(lang::CMD_SYNTAX);
            }
            let old_leader = guild.leader;
            if rank == guilds::GR_GUILDMASTER {
                // upstream: the outgoing master drops to GR_OFFICER and the target takes the
                // guild over — `.guild rank <player> 0` is how leadership is handed across.
                registry.set_leader(guild_id, target);
                set_guild_on_maps(registry, maps, old_leader, guild_id, guilds::GR_OFFICER);
            } else {
                registry.set_member_rank(target, rank);
            }
            set_guild_on_maps(registry, maps, target, guild_id, rank);
            send_guild_roster(registry, online, guild_id, None);
        }
        GuildGmRequest::Delete { guild } => {
            // upstream: `sGuildMgr.GetGuildByName(gld)` then `Disband()` — the named guild, which
            // need not be one the issuer belongs to.
            let Some(guild_id) = registry.guild_id_by_name(&guild) else {
                return refuse(lang::CMD_SYNTAX);
            };
            disband_guild(registry, online, maps, guild_id);
        }
    }
}

/// Drives one guild request against the registry: validates rights, mutates, and fans the
/// resulting roster/event/command-result packets. upstream: the `GuildHandler` opcode family.
#[expect(clippy::too_many_lines, reason = "one arm per guild opcode")]
pub(crate) fn handle_guild_request(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    request: GuildRequest,
    config: &ServerConfig,
    strings: &MangosStrings,
) {
    use guilds::rights;
    // Convenience: the player's guild id, or send "you are not in a guild" and bail.
    let err = |command, string, result| {
        send_guild_result(online, player, command, string, result);
    };
    let now = jiff::Timestamp::now().as_second();
    match request {
        GuildRequest::Create { name } => {
            let Some(entry) = online.get(&player) else {
                return;
            };
            let locale = entry.locale;
            match registry.create(new_guild_member(player, entry), name, now, strings, locale) {
                Ok(id) => {
                    set_guild_on_maps(registry, maps, player, id, guilds::GR_GUILDMASTER);
                    send_guild_query(registry, online, id, player);
                    send_guild_roster(registry, online, id, Some(player));
                }
                Err(result) => err(GuildCommand::CREATE_S, String::new(), result),
            }
        }
        GuildRequest::Query { guild_id } => {
            if registry.guild(guild_id).is_some() {
                send_guild_query(registry, online, guild_id, player);
            } else {
                err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            }
        }
        GuildRequest::Invite { target_name } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            let target = online
                .iter()
                .find(|(_, entry)| entry.name.eq_ignore_ascii_case(&target_name))
                .map(|(&guid, _)| guid);
            let Some(target) = target else {
                return err(
                    GuildCommand::INVITE_S,
                    target_name,
                    GuildCommandResult::GUILD_PLAYER_NOT_FOUND_S,
                );
            };
            // OK result but no invite sent: the target has ignored the inviter. upstream:
            // HandleGuildInviteOpcode — `if (player->GetSocial()->HasIgnore(...)) return;`.
            if online
                .get(&target)
                .is_some_and(|entry| entry.ignores.contains(&player))
            {
                return;
            }
            // Cross-faction recruiting is refused unless `AllowTwoSide.Interaction.Guild` is set
            // (no GM exemption here, matching the oracle). upstream: HandleGuildInviteOpcode — the
            // `!ALLOW_TWO_SIDE_INTERACTION_GUILD && GetTeam()` mismatch → ERR_GUILD_NOT_ALLIED.
            let inviter_alliance = online.get(&player).map(|entry| entry.alliance);
            let target_alliance = online.get(&target).map(|entry| entry.alliance);
            if !config.allow_two_side.interaction_guild && inviter_alliance != target_alliance {
                return err(
                    GuildCommand::INVITE_S,
                    target_name,
                    GuildCommandResult::GUILD_NOT_ALLIED,
                );
            }
            if registry.guild_id_of(target).is_some() {
                return err(
                    GuildCommand::INVITE_S,
                    target_name,
                    GuildCommandResult::ALREADY_IN_GUILD_S,
                );
            }
            if registry.invite_of(target).is_some() {
                return err(
                    GuildCommand::INVITE_S,
                    target_name,
                    GuildCommandResult::ALREADY_INVITED_TO_GUILD_S,
                );
            }
            let guild = registry.guild(guild_id).expect("guild present");
            let inviter_rank = guild.rank_of(player).unwrap_or_else(|| guild.lowest_rank());
            if !guild.has_right(inviter_rank, rights::INVITE) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            let guild_name = guild.name.clone();
            let inviter_name = online
                .get(&player)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            registry.set_invite(target, guild_id, player);
            // Tell the maps someone just asked, so the bot recruit scan leaves the target alone for
            // a while. Recorded for EVERY invite, a real player's included, so a bot cannot stack a
            // popup on top of a human guild leader's pending one; only the bot scans read it, so a
            // human's own invite is never blocked.
            #[cfg(feature = "playerbots")]
            note_guild_offer_on_maps(maps, target, guild_id, false);
            let (opcode, body) = wire::server::guild::guild_invite(&inviter_name, &guild_name);
            send_raw_to(online, target, opcode, body);
            #[cfg(feature = "playerbots")]
            forward_guild_invite_to_bot(online, maps, target, player);
        }
        GuildRequest::Accept => {
            let Some((guild_id, _)) = registry.invite_of(player) else {
                return;
            };
            if registry.guild_id_of(player).is_some() {
                return;
            }
            let Some(entry) = online.get(&player) else {
                return;
            };
            // Cross-faction joins are refused even on accept (two-side guild interaction off):
            // the accepting player must share the guild leader's team, which comes from the
            // leader's stored race and so is defined even with the whole guild offline. A `None`
            // (upstream `TEAM_NONE`) matches neither team and therefore refuses. upstream:
            // HandleGuildAcceptOpcode — the `GetTeam() != GetPlayerTeamByGUID(leader)` gate.
            if guild_team(registry, guild_id) != Some(entry.alliance) {
                return;
            }
            let name = entry.name.clone();
            if registry
                .add_member(guild_id, new_guild_member(player, entry), now)
                .is_ok()
            {
                set_guild_on_maps(
                    registry,
                    maps,
                    player,
                    guild_id,
                    registry
                        .guild(guild_id)
                        .map_or(0, guilds::Guild::lowest_rank),
                );
                broadcast_guild_event(
                    registry,
                    online,
                    guild_id,
                    GuildEvent::JOINED,
                    &[name],
                    Some(player),
                );
                send_guild_roster(registry, online, guild_id, None);
            }
        }
        GuildRequest::Decline => {
            if let Some((guild_id, inviter)) = registry.invite_of(player) {
                // "Not this guild, and not right now" — tell the maps so recruiting bots stop
                // re-selecting this player. The guild id has to be read here, before the invite is
                // cleared below; `guild_id_of(player)` would be `None` (the invitee is unguilded).
                // upstream keeps no record of a refusal, which is why a crowd of officer bots
                // re-invites forever — see `docs/porting/UPSTREAM_BUGS.md` (U42).
                #[cfg(feature = "playerbots")]
                note_guild_offer_on_maps(maps, player, guild_id, true);
                #[cfg(not(feature = "playerbots"))]
                let _ = guild_id;
                let name = online
                    .get(&player)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_default();
                let (opcode, body) = wire::server::guild::guild_decline(&name);
                send_raw_to(online, inviter, opcode, body);
            }
            registry.clear_invite(player);
        }
        GuildRequest::Info => {
            let Some(guild) = registry.guild_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            let created = jiff::Timestamp::from_second(guild.created_unix)
                .unwrap_or_else(|_| jiff::Timestamp::now())
                .to_zoned(jiff::tz::TimeZone::system());
            let (opcode, body) = wire::server::guild::guild_info(
                &guild.name,
                u32::try_from(created.day()).unwrap_or(1),
                u32::try_from(created.month()).unwrap_or(1),
                u32::try_from(created.year()).unwrap_or(2004),
                u32::try_from(guild.members.len()).unwrap_or(0),
                guild.account_count(),
            );
            send_raw_to(online, player, opcode, body);
        }
        GuildRequest::Roster => {
            if let Some(guild_id) = registry.guild_id_of(player) {
                send_guild_roster(registry, online, guild_id, Some(player));
            }
        }
        GuildRequest::Promote { name } => {
            handle_guild_rank_change(registry, online, maps, player, &name, true);
        }
        GuildRequest::Demote { name } => {
            handle_guild_rank_change(registry, online, maps, player, &name, false);
        }
        GuildRequest::SetPublicNote { name, note } => {
            handle_guild_note(registry, online, maps, player, &name, note, false);
        }
        GuildRequest::SetOfficerNote { name, note } => {
            handle_guild_note(registry, online, maps, player, &name, note, true);
        }
        GuildRequest::Leave => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            let guild = registry.guild(guild_id).expect("guild present");
            let is_leader = guild.leader == player;
            if is_leader && guild.members.len() > 1 {
                // 0x08 is both PERMISSIONS and LEADER_LEAVE upstream; the typed enum folds them.
                return err(
                    GuildCommand::QUIT_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            let guild_name = guild.name.clone();
            let name = online
                .get(&player)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            if registry.remove_member(player) {
                disband_guild(registry, online, maps, guild_id);
            } else {
                set_guild_on_maps(registry, maps, player, 0, 0);
                broadcast_guild_event(
                    registry,
                    online,
                    guild_id,
                    GuildEvent::LEFT,
                    &[name],
                    Some(player),
                );
            }
            err(
                GuildCommand::QUIT_S,
                guild_name,
                GuildCommandResult::PLAYER_NO_MORE_IN_GUILD,
            );
        }
        GuildRequest::Remove { name } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            let guild = registry.guild(guild_id).expect("guild present");
            let actor_rank = guild.rank_of(player).unwrap_or_else(|| guild.lowest_rank());
            if !guild.has_right(actor_rank, rights::REMOVE) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            let Some(target) = guild.member_by_name(&name) else {
                return err(
                    GuildCommand::INVITE_S,
                    name,
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD_S,
                );
            };
            let (target_guid, target_rank) = (target.guid, target.rank);
            // The guild master cannot be kicked: this is checked before the rank comparison and
            // yields the leader-leave code (== `GuildPermissionsOrLeader`, the typed enum's fold of
            // ERR_GUILD_LEADER_LEAVE at 0x08). upstream: HandleGuildRemoveOpcode — the
            // `slot->RankId == GR_GUILDMASTER` guard sending GUILD_QUIT_S + ERR_GUILD_LEADER_LEAVE.
            if target_rank == guilds::GR_GUILDMASTER {
                return err(
                    GuildCommand::QUIT_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            if target_rank <= actor_rank {
                return err(
                    GuildCommand::QUIT_S,
                    name,
                    GuildCommandResult::GUILD_RANK_TOO_HIGH_S,
                );
            }
            let actor = online
                .get(&player)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            if registry.remove_member(target_guid) {
                disband_guild(registry, online, maps, guild_id);
            } else {
                set_guild_on_maps(registry, maps, target_guid, 0, 0);
                broadcast_guild_event(
                    registry,
                    online,
                    guild_id,
                    GuildEvent::REMOVED,
                    &[name, actor],
                    None,
                );
            }
        }
        GuildRequest::Disband => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            if registry.guild(guild_id).map(|g| g.leader) != Some(player) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            disband_guild(registry, online, maps, guild_id);
        }
        GuildRequest::SetLeader { name } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            let guild = registry.guild(guild_id).expect("guild present");
            if guild.leader != player {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            let Some(target) = guild.member_by_name(&name) else {
                return err(
                    GuildCommand::INVITE_S,
                    name,
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD_S,
                );
            };
            let new_leader = target.guid;
            let old_name = online
                .get(&player)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            registry.set_leader(guild_id, new_leader);
            set_guild_on_maps(registry, maps, player, guild_id, guilds::GR_OFFICER);
            set_guild_on_maps(registry, maps, new_leader, guild_id, guilds::GR_GUILDMASTER);
            broadcast_guild_event(
                registry,
                online,
                guild_id,
                GuildEvent::LEADER_CHANGED,
                &[old_name, name],
                None,
            );
        }
        GuildRequest::SetMotd { motd } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            if !guild_has_right(registry, guild_id, player, rights::SET_MOTD) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            registry.modify(guild_id, |g| g.motd.clone_from(&motd));
            broadcast_guild_event(registry, online, guild_id, GuildEvent::MOTD, &[motd], None);
        }
        GuildRequest::SetInfo { info } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            if guild_has_right(registry, guild_id, player, rights::MODIFY_GUILD_INFO) {
                registry.modify(guild_id, |g| g.info = info);
            } else {
                // Permission denial here reports under GUILD_CREATE_S (unlike most handlers'
                // GUILD_INVITE_S). upstream: HandleGuildChangeInfoTextOpcode —
                // SendGuildCommandResult(GUILD_CREATE_S, "", ERR_GUILD_PERMISSIONS).
                err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
        }
        GuildRequest::SetRank {
            rank_id,
            rights: rank_rights,
            name,
        } => {
            // The rank-admin opcodes report not-in-guild / not-leader with a visible toast (like
            // Disband/SetLeader), not a silent drop. upstream: HandleGuildRankOpcode's
            // SendGuildCommandResult(GUILD_CREATE_S, ERR_GUILD_PLAYER_NOT_IN_GUILD) / (GUILD_INVITE_S,
            // ERR_GUILD_PERMISSIONS).
            let Some(guild_id) = registry.guild_id_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            if registry.guild(guild_id).map(|g| g.leader) != Some(player) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            registry.set_rank(guild_id, rank_id, name, rank_rights);
            send_guild_query(registry, online, guild_id, player);
            send_guild_roster(registry, online, guild_id, None);
        }
        GuildRequest::AddRank { name } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            if registry.guild(guild_id).map(|g| g.leader) != Some(player) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            registry.add_rank(guild_id, name);
            send_guild_query(registry, online, guild_id, player);
            send_guild_roster(registry, online, guild_id, None);
        }
        GuildRequest::DelRank => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return err(
                    GuildCommand::CREATE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
                );
            };
            if registry.guild(guild_id).map(|g| g.leader) != Some(player) {
                return err(
                    GuildCommand::INVITE_S,
                    String::new(),
                    GuildCommandResult::GUILD_PERMISSIONS,
                );
            }
            registry.del_rank(guild_id);
            send_guild_query(registry, online, guild_id, player);
            send_guild_roster(registry, online, guild_id, None);
        }
        GuildRequest::Chat {
            officer,
            language,
            message,
        } => fan_guild_chat(registry, online, player, officer, language, &message),
        GuildRequest::SetEmblem {
            style,
            color,
            border_style,
            border_color,
            background,
        } => {
            let Some(guild_id) = registry.guild_id_of(player) else {
                return;
            };
            // The map already verified leader + payment + a real tabard vendor.
            registry.modify(guild_id, |g| {
                g.emblem_style = style;
                g.emblem_color = color;
                g.border_style = border_style;
                g.border_color = border_color;
                g.background_color = background;
            });
            send_guild_query(registry, online, guild_id, player);
        }
    }
}

/// Whether `player`'s rank in `guild_id` holds `right`.
pub(crate) fn guild_has_right(
    registry: &guilds::GuildRegistry,
    guild_id: u32,
    player: ObjectGuid,
    right: u32,
) -> bool {
    registry.guild(guild_id).is_some_and(|guild| {
        guild
            .rank_of(player)
            .is_some_and(|rank| guild.has_right(rank, right))
    })
}

/// Promotes (one rank up) or demotes (one rank down) a named member, with the rights and
/// rank-ordering checks. upstream: `HandleGuildPromote`/`HandleGuildDemote`.
pub(crate) fn handle_guild_rank_change(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    name: &str,
    promote: bool,
) {
    use guilds::rights;
    let Some(guild_id) = registry.guild_id_of(player) else {
        return;
    };
    let right = if promote {
        rights::PROMOTE
    } else {
        rights::DEMOTE
    };
    let guild = registry.guild(guild_id).expect("guild present");
    let actor_rank = guild.rank_of(player).unwrap_or_else(|| guild.lowest_rank());
    if !guild.has_right(actor_rank, right) {
        return send_guild_result(
            online,
            player,
            GuildCommand::INVITE_S,
            String::new(),
            GuildCommandResult::GUILD_PERMISSIONS,
        );
    }
    let Some(target) = guild.member_by_name(name) else {
        return send_guild_result(
            online,
            player,
            GuildCommand::INVITE_S,
            name.to_owned(),
            GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD_S,
        );
    };
    let (target_guid, target_rank) = (target.guid, target.rank);
    let lowest = guild.lowest_rank();
    if target_guid == player {
        return send_guild_result(
            online,
            player,
            GuildCommand::INVITE_S,
            String::new(),
            GuildCommandResult::GUILD_NAME_INVALID,
        );
    }
    let new_rank = if promote {
        // Cannot promote to your own rank or higher. upstream: `rank + 1 >= slot->RankId`.
        if actor_rank + 1 >= target_rank {
            return send_guild_result(
                online,
                player,
                GuildCommand::INVITE_S,
                name.to_owned(),
                GuildCommandResult::GUILD_RANK_TOO_HIGH_S,
            );
        }
        target_rank - 1
    } else {
        if actor_rank >= target_rank {
            return send_guild_result(
                online,
                player,
                GuildCommand::INVITE_S,
                name.to_owned(),
                GuildCommandResult::GUILD_RANK_TOO_HIGH_S,
            );
        }
        if target_rank >= lowest {
            return send_guild_result(
                online,
                player,
                GuildCommand::INVITE_S,
                name.to_owned(),
                GuildCommandResult::GUILD_RANK_TOO_LOW_S,
            );
        }
        target_rank + 1
    };
    registry.set_member_rank(target_guid, new_rank);
    set_guild_on_maps(registry, maps, target_guid, guild_id, new_rank);
    let actor = online
        .get(&player)
        .map(|entry| entry.name.clone())
        .unwrap_or_default();
    let rank_name = registry
        .guild(guild_id)
        .map_or_else(String::new, |g| g.rank_name(new_rank));
    let event = if promote {
        GuildEvent::PROMOTION
    } else {
        GuildEvent::DEMOTION
    };
    broadcast_guild_event(
        registry,
        online,
        guild_id,
        event,
        &[actor, name.to_owned(), rank_name],
        None,
    );
}

/// Sets a member's public or officer note (with the editing right), then resends the requester's
/// roster. upstream: `HandleGuildSetPublicNote`/`HandleGuildSetOfficerNote`.
pub(crate) fn handle_guild_note(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    name: &str,
    note: String,
    officer: bool,
) {
    use guilds::rights;
    let Some(guild_id) = registry.guild_id_of(player) else {
        return;
    };
    let right = if officer {
        rights::EDIT_OFFICER_NOTE
    } else {
        rights::EDIT_PUBLIC_NOTE
    };
    if !guild_has_right(registry, guild_id, player, right) {
        return send_guild_result(
            online,
            player,
            GuildCommand::INVITE_S,
            String::new(),
            GuildCommandResult::GUILD_PERMISSIONS,
        );
    }
    let target = registry
        .guild(guild_id)
        .and_then(|g| g.member_by_name(name))
        .map(|m| m.guid);
    let Some(target) = target else {
        return send_guild_result(
            online,
            player,
            GuildCommand::INVITE_S,
            name.to_owned(),
            GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD_S,
        );
    };
    registry.modify(guild_id, |g| {
        if let Some(member) = g.members.iter_mut().find(|m| m.guid == target) {
            if officer {
                member.officer_note = note;
            } else {
                member.public_note = note;
            }
        }
    });
    // The officer note is cached on the target's map for in-map bot guild-order reads; re-push it so
    // an edit while the member is online takes effect (public notes aren't read in-map).
    if officer && let Some(rank) = registry.guild(guild_id).and_then(|g| g.rank_of(target)) {
        set_guild_on_maps(registry, maps, target, guild_id, rank);
    }
    send_guild_roster(registry, online, guild_id, Some(player));
}

/// Disbands a guild: announces it, clears every member's guild fields, and drops the registry
/// entry. upstream: `Guild::Disband`.
pub(crate) fn disband_guild(
    registry: &mut guilds::GuildRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    guild_id: u32,
) {
    broadcast_guild_event(registry, online, guild_id, GuildEvent::DISBANDED, &[], None);
    if let Some(guild) = registry.disband(guild_id) {
        for member in &guild.members {
            set_guild_on_maps(registry, maps, member.guid, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use shared::HighGuid;

    use std::collections::HashMap;

    use super::{
        DEFAULT_LOCALE, GuildCommandResult, MangosStrings, ObjectGuid, OnlinePlayer,
        build_guild_query, build_guild_roster, guild_member_entry, guild_team, guilds,
    };

    /// A registry holding one guild founded by `race`, with nobody online.
    fn registry_with_leader_of_race(race: u8) -> (guilds::GuildRegistry, u32) {
        let mut registry = guilds::GuildRegistry::default();
        let id = registry
            .create(
                guilds::NewMember {
                    guid: ObjectGuid::from_high_counter(HighGuid::Player, 1),
                    name: "Lead".to_owned(),
                    level: 10,
                    class: 1,
                    race,
                    zone: 12,
                    account_id: 1,
                },
                "Knights".to_owned(),
                100,
                &MangosStrings::default(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        (registry, id)
    }

    /// Guild and officer lines go out in `LANG_UNIVERSAL` whatever language the speaker typed
    /// (addon frames keep `LANG_ADDON`): a Night Elf's Darnassian guild line is readable to the
    /// Human guildmates. upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    /// `CHAT_MSG_GUILD`/`CHAT_MSG_OFFICER` (`lang == LANG_ADDON ? LANG_ADDON : LANG_UNIVERSAL`)
    #[test]
    fn guild_and_officer_lines_are_sent_in_universal() {
        /// `LANG_DARNASSIAN`. upstream: SharedDefines.h `Language`.
        const LANG_DARNASSIAN: u32 = 2;
        let (registry, _) = registry_with_leader_of_race(4);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let (session, mut rx) = crate::session_channel::session_channel(0, "client");
        let mut online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
        online.insert(
            leader,
            OnlinePlayer {
                name: "Lead".to_owned(),
                alliance: true,
                session,
                away: None,
                gm_level: 0,
                gm_mode: false,
                taxi_cheat: false,
                gm_invisible: false,
                unkillable: false,
                auction_access_mode: 0,
                recall_point: None,
                gm_chat: false,
                accept_whispers: true,
                accept_tickets: false,
                whisper_restriction: false,
                party_stats: crate::groups::PartyStats::default(),
                race: 4,
                class: 1,
                lfg_talent_tab: 0,
                account_id: 1,
                friends: Vec::new(),
                ignores: Vec::new(),
                map_id: 0,
                instance_id: 0,
                is_bot: false,
                pos_x: 0.0,
                pos_y: 0.0,
                pos_z: 0.0,
                guild_id: 0,
                locale: DEFAULT_LOCALE,
            },
        );
        let language_of = |rx: &mut crate::session_channel::SessionReceiver| {
            let Ok(crate::world::Outgoing::Packet { body, .. }) = rx.try_recv() else {
                return None;
            };
            // u8 chat type, then the u32 language.
            Some(u32::from_le_bytes(body.get(1..5)?.try_into().ok()?))
        };
        for officer in [false, true] {
            super::fan_guild_chat(&registry, &online, leader, officer, LANG_DARNASSIAN, "hi");
            assert_eq!(
                language_of(&mut rx),
                Some(wire::server::chat::LANG_UNIVERSAL),
                "officer={officer}: the typed language is replaced by LANG_UNIVERSAL"
            );
        }
        super::fan_guild_chat(
            &registry,
            &online,
            leader,
            false,
            wire::server::chat::LANG_ADDON,
            "x\ty",
        );
        assert_eq!(
            language_of(&mut rx),
            Some(wire::server::chat::LANG_ADDON),
            "an addon frame keeps LANG_ADDON"
        );
    }

    /// A member logging in is shown the guild's message of the day (`GE_MOTD`, one string, no
    /// guid) before the guild hears they signed on (`GE_SIGNED_ON`, their name and guid).
    ///
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
    /// (:774-785)
    #[test]
    fn a_member_logging_in_is_shown_the_guild_motd() {
        let (mut registry, guild_id) = registry_with_leader_of_race(1);
        registry.modify(guild_id, |g| g.motd = "Raid at 8".to_owned());
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let (session, mut rx) = crate::session_channel::session_channel(0, "client");
        let mut online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
        online.insert(
            leader,
            OnlinePlayer {
                name: "Lead".to_owned(),
                alliance: true,
                session,
                away: None,
                gm_level: 0,
                gm_mode: false,
                taxi_cheat: false,
                gm_invisible: false,
                unkillable: false,
                auction_access_mode: 0,
                recall_point: None,
                gm_chat: false,
                accept_whispers: true,
                accept_tickets: false,
                whisper_restriction: false,
                party_stats: crate::groups::PartyStats::default(),
                race: 1,
                class: 1,
                lfg_talent_tab: 0,
                account_id: 1,
                friends: Vec::new(),
                ignores: Vec::new(),
                map_id: 0,
                instance_id: 0,
                is_bot: false,
                pos_x: 0.0,
                pos_y: 0.0,
                pos_z: 0.0,
                guild_id,
                locale: DEFAULT_LOCALE,
            },
        );

        super::announce_sign_on(&registry, &online, guild_id, leader, "Lead".to_owned());

        let mut events = Vec::new();
        while let Ok(crate::world::Outgoing::Packet { opcode, body }) = rx.try_recv() {
            if opcode == wire::opcodes::SMSG_GUILD_EVENT {
                events.push(body);
            }
        }
        let motd = wire::server::guild::event(super::GuildEvent::MOTD.get(), &["Raid at 8"], 0);
        let signed_on =
            wire::server::guild::event(super::GuildEvent::SIGNED_ON.get(), &["Lead"], leader.raw());
        assert_eq!(events, vec![motd.1, signed_on.1]);
    }

    #[test]
    fn an_offline_alliance_leader_still_reports_the_guild_team() {
        // Race 1 = Human. upstream `GetPlayerTeamByGUID` reads the stored race, so it answers
        // regardless of who is online.
        let (registry, id) = registry_with_leader_of_race(1);
        assert_eq!(
            guild_team(&registry, id),
            Some(true),
            "a human leader's guild is Alliance even with nobody online"
        );
    }

    #[test]
    fn an_offline_horde_leader_still_reports_the_guild_team() {
        // Race 2 = Orc.
        let (registry, id) = registry_with_leader_of_race(2);
        assert_eq!(
            guild_team(&registry, id),
            Some(false),
            "an orc leader's guild is Horde even with nobody online"
        );
    }

    #[test]
    fn a_leader_with_no_character_row_reports_no_team() {
        // Race 0 = no character row, upstream's `TEAM_NONE` — which matches neither team, so
        // every cross-faction gate refuses.
        let (registry, id) = registry_with_leader_of_race(0);
        assert_eq!(guild_team(&registry, id), None);
    }

    #[test]
    fn an_unknown_guild_reports_no_team() {
        let (registry, id) = registry_with_leader_of_race(1);
        assert_eq!(guild_team(&registry, id + 1), None);
    }

    /// A two-member, two-rank guild: `Knights`, MOTD "Hi", GINFO "Info".
    fn sample_guild() -> guilds::Guild {
        guilds::Guild {
            id: 7,
            name: "Knights".to_owned(),
            leader: ObjectGuid::from_raw(1),
            motd: "Hi".to_owned(),
            info: "Info".to_owned(),
            created_unix: 0,
            emblem_style: 1,
            emblem_color: 2,
            border_style: 3,
            border_color: 4,
            background_color: 5,
            ranks: vec![
                guilds::RankInfo {
                    name: "Master".to_owned(),
                    rights: 0x000F_F1FF,
                },
                guilds::RankInfo {
                    name: "Member".to_owned(),
                    rights: 0x0000_0040,
                },
            ],
            members: vec![guilds::MemberSlot {
                guid: ObjectGuid::from_raw(2),
                name: "Off".to_owned(),
                rank: 1,
                level: 5,
                class: 8,
                race: 1,
                zone: 12,
                account_id: 3,
                public_note: "p".to_owned(),
                officer_note: "o".to_owned(),
                logout_time: 0,
            }],
        }
    }

    // The exact SMSG_GUILD_ROSTER byte layout (including the online/offline member split that is
    // the whole risk in this packet) is pinned by
    // `wire::server::guild::tests::roster_pins_the_online_and_offline_member_split`, transcribed
    // directly from `Guild::Roster` (Guild.cpp). The tests below cover this module's own
    // responsibility: which fields `build_guild_roster`/`guild_member_entry` feed the wire builder.

    #[test]
    fn build_guild_roster_marks_an_absent_member_offline_and_gates_the_officer_note() {
        let guild = sample_guild();
        let online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
        // 86_400 seconds after a logout_time of 0 = exactly one day offline.
        let (opcode, hidden) = build_guild_roster(&guild, &online, false, 86_400);
        let (_, shown) = build_guild_roster(&guild, &online, true, 86_400);

        assert_eq!(opcode, wire::opcodes::SMSG_GUILD_ROSTER);
        assert!(
            hidden.windows(3).any(|w| w == b"Hi\0"),
            "motd is on the wire"
        );
        assert!(
            hidden.windows(5).any(|w| w == b"Info\0"),
            "guild info is on the wire"
        );
        // The one member's public note ("p") and officer note ("o", or blanked) are the last two
        // cstrings in the packet, so the exact suffix pins both without a substring collision
        // (`Info\0` itself ends in `o\0`).
        assert!(
            hidden.ends_with(b"p\0\0"),
            "no view-officer-note right: the officer note is blanked"
        );
        assert!(
            shown.ends_with(b"p\0o\0"),
            "with the right, the officer note is shown"
        );
    }

    #[test]
    fn guild_member_entry_of_an_offline_member_is_the_stored_snapshot() {
        let guild = sample_guild();
        let slot = guild.members.first().expect("one member");
        let entry = guild_member_entry(slot, &HashMap::new(), true, 0);
        assert_eq!(entry.level, 5);
        assert_eq!(entry.class, 8, "Mage");
        assert_eq!(entry.zone, 12, "Elwynn Forest");
        assert_eq!(entry.rank, 1);
        assert!(!entry.online);
    }

    // SMSG_GUILD_QUERY_RESPONSE's ten-rank-name padding is pinned by
    // `wire::server::guild::tests::query_response_pads_to_ten_rank_names_and_carries_the_emblem`,
    // which is the layer that now owns the byte layout. This module's own responsibility is just
    // collecting a guild's real ranks into the list the wire builder pads.
    #[test]
    fn build_guild_query_collects_every_real_rank_name() {
        let (opcode, body) = build_guild_query(&sample_guild());
        assert_eq!(opcode, wire::opcodes::SMSG_GUILD_QUERY_RESPONSE);
        assert!(body.windows(7).any(|w| w == b"Master\0"));
        assert!(body.windows(7).any(|w| w == b"Member\0"));
    }

    #[test]
    fn smsg_guild_event_pins_its_opcode() {
        // The layout is pinned by `wire::server::guild`'s golden tests; this holds the opcode
        // number the broadcast rides on. upstream: `Guild::BroadcastEvent` (Guild.cpp:885-914).
        assert_eq!(wire::opcodes::SMSG_GUILD_EVENT, 0x0092);
        let (opcode, _) = wire::server::guild::event(2, &["Welcome"], 0);
        assert_eq!(opcode, wire::opcodes::SMSG_GUILD_EVENT);
    }

    /// The three rank-editing opcodes reject a player with no guild, and the code they send must be
    /// `ERR_GUILD_PLAYER_NOT_IN_GUILD` **0x09** — not the name-substituting `_S` variant at 0x0A.
    ///
    /// Upstream only ever pairs `_S` with `GUILD_INVITE_S` and a real player name
    /// (`GuildHandler.cpp:181/313/369/497/562/599`); `HandleGuildRankOpcode:622`,
    /// `HandleGuildAddRankOpcode:659` and `HandleGuildDelRankOpcode:685` all send the plain 0x09.
    /// These three arms pass an EMPTY name, so `_S` handed the client the `%s is not in your guild`
    /// string with nothing to substitute instead of `You are not in a guild`.
    ///
    /// upstream: classic/src/game/Guilds/Guild.h (:89 `ERR_GUILD_PLAYER_NOT_IN_GUILD` = 0x09,
    /// :90 `..._S` = 0x0A) over classic/src/game/Handlers/GuildHandler.cpp (:622, :659, :685)
    #[test]
    fn the_rank_opcodes_refuse_a_guildless_player_with_the_non_substituting_code() {
        // Arrange: one online player who is in no guild.
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let (session, mut rx) = crate::session_channel::session_channel(0, "client");
        let mut online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
        online.insert(
            guid,
            OnlinePlayer {
                name: "Loner".to_owned(),
                alliance: true,
                session,
                away: None,
                gm_level: 0,
                gm_mode: false,
                taxi_cheat: false,
                gm_invisible: false,
                unkillable: false,
                auction_access_mode: 0,
                recall_point: None,
                gm_chat: false,
                accept_whispers: true,
                accept_tickets: false,
                whisper_restriction: false,
                party_stats: crate::groups::PartyStats::default(),
                race: 1,
                class: 1,
                lfg_talent_tab: 0,
                account_id: 1,
                friends: Vec::new(),
                ignores: Vec::new(),
                map_id: 0,
                instance_id: 0,
                is_bot: false,
                pos_x: 0.0,
                pos_y: 0.0,
                pos_z: 0.0,
                guild_id: 0,
                locale: crate::locales::DEFAULT_LOCALE,
            },
        );
        let mut registry = guilds::GuildRegistry::default();
        let maps: HashMap<(u32, u32), super::MapHandle> = HashMap::new();
        let config = crate::config::ServerConfig::default();

        for request in [
            super::GuildRequest::SetRank {
                rank_id: 1,
                rights: 0,
                name: "Officer".to_owned(),
            },
            super::GuildRequest::AddRank {
                name: "Officer".to_owned(),
            },
            super::GuildRequest::DelRank,
        ] {
            // Act
            super::handle_guild_request(
                &mut registry,
                &online,
                &maps,
                guid,
                request,
                &config,
                &MangosStrings::default(),
            );

            // Assert: exactly the plain 0x09 code, with the empty name upstream sends.
            let Ok(crate::world::Outgoing::Packet { opcode, body }) = rx.try_recv() else {
                panic!("the rejection must reach the client at all");
            };
            assert_eq!(opcode, wire::opcodes::SMSG_GUILD_COMMAND_RESULT);
            // command(4) + string(cstring) + result(4): the empty string is a bare null byte, so
            // `result` is the last 4 bytes.
            let result_bytes: [u8; 4] = body
                .get(body.len() - 4..)
                .expect("a result u32")
                .try_into()
                .expect("4 bytes");
            assert_eq!(
                u32::from_le_bytes(result_bytes),
                u32::from(GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD.get()),
                "0x09, not the 0x0A name-substituting variant"
            );
            assert_eq!(
                body.get(4),
                Some(&0),
                "upstream sends no name here, so the cstring is a bare null byte"
            );
        }
    }

    /// The `.guild` GM command family, driven against the authoritative registry.
    ///
    /// Every case here keeps its characters online, so nothing dials the pool — the offline arms
    /// (`ExtractPlayerTarget`'s `GetPlayerGuidByName` fallback and `AddMember`'s character-row
    /// read) are the two places that do, and they need a live database to mean anything.
    mod gm_commands {
        use std::collections::HashMap;

        use db::PgPool;
        use shared::HighGuid;

        use super::super::{
            GuildGmRequest, GuildGmTarget, MangosStrings, ObjectGuid, OnlinePlayer, guilds,
            handle_guild_gm,
        };
        use crate::lang;
        use crate::locales::{DEFAULT_LOCALE, LocaleText};
        use crate::session_channel::SessionReceiver;
        use crate::world::{MapHandle, Outgoing};

        /// A pool that is never dialled: no case in this module reaches an offline character, and
        /// a one-millisecond acquire timeout turns an accidental query into an immediate failure
        /// rather than a stall. Same trick as the map harness.
        fn unused_pool() -> PgPool {
            sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(1))
                .connect_lazy("postgres://harness:harness@127.0.0.1:1/harness")
                .expect("the harness database URL is a valid constant")
        }

        /// The five default rank names plus the refusals `.guild` sends.
        fn strings() -> MangosStrings {
            MangosStrings::from_rows(
                DEFAULT_LOCALE,
                [
                    (lang::GUILD_MASTER, "Guild Master"),
                    (lang::GUILD_OFFICER, "Officer"),
                    (lang::GUILD_VETERAN, "Veteran"),
                    (lang::GUILD_MEMBER, "Member"),
                    (lang::GUILD_INITIATE, "Initiate"),
                    (lang::CMD_SYNTAX, "Command syntax is not correct."),
                    (lang::PLAYER_NOT_FOUND, "Player not found!"),
                    (lang::PLAYER_IN_GUILD, "Player already in guild."),
                    (lang::GUILD_NOT_CREATED, "Guild not created."),
                ]
                .map(|(entry, text)| (entry, LocaleText::new(text.to_owned()))),
            )
        }

        fn player(counter: u32) -> ObjectGuid {
            ObjectGuid::from_high_counter(HighGuid::Player, counter)
        }

        /// One online character, plus the receiving half of their packet channel.
        fn online_player(
            online: &mut HashMap<ObjectGuid, OnlinePlayer>,
            counter: u32,
            name: &str,
        ) -> SessionReceiver {
            let (session, rx) = crate::session_channel::session_channel(0, "client");
            online.insert(
                player(counter),
                OnlinePlayer {
                    name: name.to_owned(),
                    alliance: true,
                    session,
                    away: None,
                    gm_level: 0,
                    gm_mode: false,
                    taxi_cheat: false,
                    gm_invisible: false,
                    unkillable: false,
                    auction_access_mode: 0,
                    recall_point: None,
                    gm_chat: false,
                    accept_whispers: true,
                    accept_tickets: false,
                    whisper_restriction: false,
                    party_stats: crate::groups::PartyStats::default(),
                    race: 1,
                    class: 1,
                    lfg_talent_tab: 0,
                    account_id: counter,
                    friends: Vec::new(),
                    ignores: Vec::new(),
                    map_id: 0,
                    instance_id: 0,
                    is_bot: false,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    pos_z: 0.0,
                    guild_id: 0,
                    locale: DEFAULT_LOCALE,
                },
            );
            rx
        }

        /// Every `CHAT_MSG_SYSTEM` line queued for a session, in order.
        fn system_lines(rx: &mut SessionReceiver) -> Vec<String> {
            let mut lines = Vec::new();
            while let Ok(outgoing) = rx.try_recv() {
                if let Outgoing::Packet { opcode, body } = outgoing
                    && opcode == wire::opcodes::SMSG_MESSAGECHAT
                    && let Ok(line) = wire::server::chat::read_chat_line(&body)
                {
                    lines.push(line.message);
                }
            }
            lines
        }

        /// The registry the cases share: `Ironforge Irregulars`, founded by `Lead` (guid 1), with
        /// `Grunt` (guid 2) at the lowest rank. The GM (guid 9) belongs to no guild at all.
        fn fixture() -> (
            guilds::GuildRegistry,
            HashMap<ObjectGuid, OnlinePlayer>,
            u32,
        ) {
            let mut online = HashMap::new();
            let _lead = online_player(&mut online, 1, "Lead");
            let _grunt = online_player(&mut online, 2, "Grunt");
            let mut registry = guilds::GuildRegistry::default();
            let id = registry
                .create(
                    guilds::NewMember {
                        guid: player(1),
                        name: "Lead".to_owned(),
                        level: 10,
                        class: 1,
                        race: 1,
                        zone: 12,
                        account_id: 1,
                    },
                    "Ironforge Irregulars".to_owned(),
                    100,
                    &strings(),
                    DEFAULT_LOCALE,
                )
                .expect("create");
            registry
                .add_member(
                    id,
                    guilds::NewMember {
                        guid: player(2),
                        name: "Grunt".to_owned(),
                        level: 10,
                        class: 1,
                        race: 1,
                        zone: 12,
                        account_id: 2,
                    },
                    100,
                )
                .expect("add");
            (registry, online, id)
        }

        /// The reported bug: `.guild invite` could not add the issuing GM, because the port looked
        /// the guild up from the ISSUER's membership and then let `AddMember`'s already-in-a-guild
        /// refusal fall on the floor. Upstream names the guild in the command, so a GM in no guild
        /// at all can put themselves — or anyone — into any guild on the realm.
        ///
        /// upstream: classic/src/game/Chat/Level3.cpp `HandleGuildInviteCommand` (:2979)
        #[tokio::test]
        async fn a_gm_can_invite_themselves_into_a_named_guild() {
            // Arrange
            let (mut registry, mut online, id) = fixture();
            let mut gm_rx = online_player(&mut online, 9, "Gm");
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

            // Act
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Invite {
                    target: GuildGmTarget::Selected(player(9)),
                    guild: "Ironforge Irregulars".to_owned(),
                },
                &strings(),
            )
            .await;

            // Assert: joined at the lowest rank, exactly as `GetLowestRank()` asks for.
            let guild = registry.guild(id).expect("guild");
            assert_eq!(registry.guild_id_of(player(9)), Some(id));
            assert_eq!(guild.rank_of(player(9)), Some(guild.lowest_rank()));
            assert!(
                !system_lines(&mut gm_rx)
                    .iter()
                    .any(|line| line == "Command syntax is not correct."),
                "a successful invite must not refuse"
            );
        }

        /// `uninvite` takes no guild name: upstream resolves it from the TARGET
        /// (`target->GetGuildId()`), so a GM who is in no guild can still throw somebody out of
        /// theirs. The port resolved the ISSUER's, which made the command a no-op for every GM
        /// outside a guild.
        ///
        /// upstream: classic/src/game/Chat/Level3.cpp `HandleGuildUninviteCommand` (:3005)
        #[tokio::test]
        async fn uninvite_works_on_the_targets_own_guild() {
            // Arrange
            let (mut registry, online, id) = fixture();
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

            // Act
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Uninvite {
                    target: GuildGmTarget::Named("Grunt".to_owned()),
                },
                &strings(),
            )
            .await;

            // Assert
            assert_eq!(registry.guild_id_of(player(2)), None);
            assert!(
                registry
                    .guild(id)
                    .is_some_and(|guild| guild.members.len() == 1),
                "only the removed member leaves"
            );
        }

        /// Rank 0 is not a rank change but a handover: upstream demotes the sitting master to
        /// officer and makes the target the leader.
        ///
        /// upstream: classic/src/game/Chat/Level3.cpp `HandleGuildRankCommand` (:3055)
        #[tokio::test]
        async fn rank_zero_hands_the_guild_over() {
            // Arrange
            let (mut registry, online, id) = fixture();
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

            // Act
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Rank {
                    target: GuildGmTarget::Named("Grunt".to_owned()),
                    rank: guilds::GR_GUILDMASTER,
                },
                &strings(),
            )
            .await;

            // Assert
            let guild = registry.guild(id).expect("guild");
            assert_eq!(guild.leader, player(2));
            assert_eq!(guild.rank_of(player(2)), Some(guilds::GR_GUILDMASTER));
            assert_eq!(guild.rank_of(player(1)), Some(guilds::GR_OFFICER));
        }

        /// A rank below the lowest one the guild defines is refused, not clamped.
        ///
        /// upstream: `if (newrank > targetGuild->GetLowestRank()) return false;`
        #[tokio::test]
        async fn a_rank_past_the_lowest_is_refused() {
            // Arrange
            let (mut registry, mut online, id) = fixture();
            let mut gm_rx = online_player(&mut online, 9, "Gm");
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
            let lowest = registry
                .guild(id)
                .map(guilds::Guild::lowest_rank)
                .expect("guild");

            // Act
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Rank {
                    target: GuildGmTarget::Named("Grunt".to_owned()),
                    rank: lowest + 1,
                },
                &strings(),
            )
            .await;

            // Assert
            assert_eq!(
                registry
                    .guild(id)
                    .and_then(|guild| guild.rank_of(player(2))),
                Some(lowest),
                "the member keeps the rank they had"
            );
            assert_eq!(
                system_lines(&mut gm_rx),
                vec!["Command syntax is not correct."],
                "upstream: the handler `return false`s and the empty help text prints LANG_CMD_SYNTAX"
            );
        }

        /// `.guild delete` names its guild, so it reaches one the issuer has nothing to do with.
        ///
        /// upstream: classic/src/game/Chat/Level3.cpp `HandleGuildDeleteCommand` (:3070)
        #[tokio::test]
        async fn delete_disbands_the_named_guild() {
            // Arrange
            let (mut registry, online, id) = fixture();
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

            // Act
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Delete {
                    guild: "Ironforge Irregulars".to_owned(),
                },
                &strings(),
            )
            .await;

            // Assert
            assert!(registry.guild(id).is_none());
            assert_eq!(registry.guild_id_of(player(1)), None);
            assert_eq!(registry.guild_id_of(player(2)), None);
        }

        /// The other half of the complaint: every failing path used to return in silence, so a GM
        /// whose command did nothing had no way to tell it apart from one that worked. Each refusal
        /// now answers with the string upstream sends.
        #[tokio::test]
        async fn a_refusal_reaches_the_gm() {
            // Arrange
            let (mut registry, mut online, _id) = fixture();
            let mut gm_rx = online_player(&mut online, 9, "Gm");
            let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

            // Act: no guild by that name exists.
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Invite {
                    target: GuildGmTarget::Selected(player(9)),
                    guild: "No Such Guild".to_owned(),
                },
                &strings(),
            )
            .await;

            // Assert
            assert_eq!(registry.guild_id_of(player(9)), None);
            assert_eq!(
                system_lines(&mut gm_rx),
                vec!["Command syntax is not correct."]
            );

            // Act: founding a guild for somebody who is already in one.
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Create {
                    target: GuildGmTarget::Named("Lead".to_owned()),
                    guild: "Second Guild".to_owned(),
                },
                &strings(),
            )
            .await;

            // Assert
            assert_eq!(registry.guild_id_by_name("Second Guild"), None);
            assert_eq!(
                system_lines(&mut gm_rx),
                vec!["Player already in guild."],
                "upstream: LANG_PLAYER_IN_GUILD"
            );

            // Act: a name nobody online carries and no character row answers.
            handle_guild_gm(
                &mut registry,
                &online,
                &maps,
                &unused_pool(),
                player(9),
                GuildGmRequest::Create {
                    target: GuildGmTarget::Named("Nobody".to_owned()),
                    guild: "Third Guild".to_owned(),
                },
                &strings(),
            )
            .await;

            // Assert
            assert_eq!(
                system_lines(&mut gm_rx),
                vec!["Player not found!"],
                "upstream: `ExtractPlayerTarget`'s LANG_PLAYER_NOT_FOUND"
            );
        }
    }

    /// The solicitation notes the decline path pushes at the maps — the record that makes a
    /// refusal stick past the moment the invite dialog closes.
    #[cfg(feature = "playerbots")]
    mod solicitation_notes {
        use std::collections::HashMap;

        use shared::HighGuid;
        use tokio::sync::mpsc;

        use super::super::{MangosStrings, MapHandle, ObjectGuid, OnlinePlayer};
        use crate::world::{MapCommand, MapTickStats};

        /// The guild whose invite is refused.
        const GUILD: u32 = 17;

        /// One online, unguilded player — the invitee.
        fn online_invitee(guid: ObjectGuid) -> HashMap<ObjectGuid, OnlinePlayer> {
            let (session, _rx) = crate::session_channel::session_channel(0, "client");
            let mut online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
            online.insert(
                guid,
                OnlinePlayer {
                    name: "Recruit".to_owned(),
                    alliance: true,
                    session,
                    away: None,
                    gm_level: 0,
                    gm_mode: false,
                    taxi_cheat: false,
                    gm_invisible: false,
                    unkillable: false,
                    auction_access_mode: 0,
                    recall_point: None,
                    gm_chat: false,
                    accept_whispers: true,
                    accept_tickets: false,
                    whisper_restriction: false,
                    party_stats: crate::groups::PartyStats::default(),
                    race: 1,
                    class: 1,
                    lfg_talent_tab: 0,
                    account_id: 1,
                    friends: Vec::new(),
                    ignores: Vec::new(),
                    map_id: 0,
                    instance_id: 0,
                    is_bot: false,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    pos_z: 0.0,
                    guild_id: 0,
                    locale: crate::locales::DEFAULT_LOCALE,
                },
            );
            online
        }

        /// A one-map registry plus the receiving end of that map's command bus, so a test can read
        /// what the world actor broadcast without running a map task.
        fn one_map() -> (
            HashMap<(u32, u32), MapHandle>,
            mpsc::UnboundedReceiver<MapCommand>,
        ) {
            let (tx, rx) = mpsc::unbounded_channel();
            let mut maps = HashMap::new();
            maps.insert(
                (0, 0),
                MapHandle {
                    tx,
                    tick_stats: MapTickStats::default(),
                },
            );
            (maps, rx)
        }

        /// Runs one decline against a fresh registry seeded by `seed`, and returns the solicitation
        /// notes the maps were handed, as `(player, guild_id, declined)`. [`MapCommand`] carries
        /// sessions and boxed players, so it is not `Debug` — project it to what this asserts on.
        fn notes_from(
            seed: impl FnOnce(&mut crate::guilds::GuildRegistry, ObjectGuid),
            player: ObjectGuid,
        ) -> Vec<(ObjectGuid, u32, bool)> {
            let (maps, mut rx) = one_map();
            let mut registry = crate::guilds::GuildRegistry::default();
            seed(&mut registry, player);
            super::super::handle_guild_request(
                &mut registry,
                &online_invitee(player),
                &maps,
                player,
                super::super::GuildRequest::Decline,
                &crate::config::ServerConfig::default(),
                &MangosStrings::default(),
            );
            let mut out = Vec::new();
            while let Ok(command) = rx.try_recv() {
                if let MapCommand::NoteGuildOffer {
                    player,
                    guild_id,
                    declined,
                } = command
                {
                    out.push((player, guild_id, declined));
                }
            }
            out
        }

        #[test]
        fn declining_a_guild_invite_notifies_the_maps() {
            let player = ObjectGuid::from_high_counter(HighGuid::Player, 7);
            let inviter = ObjectGuid::from_high_counter(HighGuid::Player, 8);
            let notes = notes_from(
                |registry, player| registry.set_invite(player, GUILD, inviter),
                player,
            );
            // The guild id has to come off the *pending invite*: the invitee is unguilded, so
            // `guild_id_of(player)` would be `None` and the note would silence nobody.
            assert_eq!(
                notes,
                vec![(player, GUILD, true)],
                "expected exactly one refusal note, for the guild that actually asked"
            );
        }

        #[test]
        fn declining_with_no_pending_invite_notifies_nothing() {
            let player = ObjectGuid::from_high_counter(HighGuid::Player, 7);
            // A stray CMSG_GUILD_DECLINE with no dialog open knows no guild, so recording one
            // would file the refusal under `Guild(0)` — a guild nobody is in, muting nothing and
            // occupying an entry forever.
            let notes = notes_from(|_, _| {}, player);
            assert!(notes.is_empty(), "expected no note, got {notes:?}");
        }

        /// Invites `invitee` (a bot when `invitee_is_bot`) from the leader of a fresh guild, and
        /// returns the `(bot, inviter)` pairs of every bot guild invite the maps were handed.
        fn bot_invites_after_inviting(invitee_is_bot: bool) -> Vec<(ObjectGuid, ObjectGuid)> {
            let leader = ObjectGuid::from_high_counter(HighGuid::Player, 8);
            let invitee = ObjectGuid::from_high_counter(HighGuid::Player, 7);
            let mut online = online_invitee(invitee);
            if let Some(entry) = online.get_mut(&invitee) {
                entry.name = "Thikinklon".to_owned();
                entry.is_bot = invitee_is_bot;
            }
            let mut leader_entry = online_invitee(leader);
            if let Some(mut entry) = leader_entry.remove(&leader) {
                entry.name = "Lead".to_owned();
                online.insert(leader, entry);
            }
            let mut registry = crate::guilds::GuildRegistry::default();
            registry
                .create(
                    crate::guilds::NewMember {
                        guid: leader,
                        name: "Lead".to_owned(),
                        level: 30,
                        class: 1,
                        race: 1,
                        zone: 12,
                        account_id: 8,
                    },
                    "Ironforge Irregulars".to_owned(),
                    100,
                    &MangosStrings::default(),
                    crate::locales::DEFAULT_LOCALE,
                )
                .expect("create");
            let (maps, mut rx) = one_map();
            super::super::handle_guild_request(
                &mut registry,
                &online,
                &maps,
                leader,
                super::super::GuildRequest::Invite {
                    target_name: "thikinklon".to_owned(),
                },
                &crate::config::ServerConfig::default(),
                &MangosStrings::default(),
            );
            let mut out = Vec::new();
            while let Ok(command) = rx.try_recv() {
                if let MapCommand::DeliverBotGuildInvite { bot, inviter, .. } = command {
                    out.push((bot, inviter));
                }
            }
            out
        }

        /// The reported bug: a bot has no session, so the invite popup went nowhere, the bot never
        /// answered, and its invite stayed pending — the next invite said "already invited to a
        /// guild". The invite now reaches the bot's map so the bot can answer it.
        #[test]
        fn a_guild_invite_to_a_bot_reaches_its_map() {
            let leader = ObjectGuid::from_high_counter(HighGuid::Player, 8);
            let bot = ObjectGuid::from_high_counter(HighGuid::Player, 7);
            assert_eq!(bot_invites_after_inviting(true), vec![(bot, leader)]);
        }

        #[test]
        fn a_guild_invite_to_a_player_stays_with_their_client() {
            assert!(bot_invites_after_inviting(false).is_empty());
        }

        #[tokio::test]
        async fn a_decline_note_for_a_non_resident_player_is_ignored() {
            use crate::world::bot_solicit::SolicitSource;
            use crate::world::harness::TestMap;

            let mut fixture = TestMap::new();
            let elsewhere = ObjectGuid::from_high_counter(HighGuid::Player, 99);
            fixture.map().note_guild_offer(elsewhere, GUILD, true);
            // The note is broadcast to every map because the world registry does not track who is
            // where; only the map the player stands on may keep it, or one refusal would cost one
            // entry per map for the rest of the uptime.
            let now = fixture.map().sim.now_ms();
            assert!(
                fixture.map().sim.bot_mirror.solicits.may_solicit(
                    elsewhere,
                    SolicitSource::Guild(GUILD),
                    now
                ),
                "a map that does not own the player must keep no entry"
            );
        }
    }
}
