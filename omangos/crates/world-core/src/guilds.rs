//! Guilds: the cross-map guild model and its registry.
//!
//! A [`Guild`] is pure bookkeeping — the roster, ranks, MOTD, emblem. Like the chat channels and
//! parties, guilds live in the world registry (the single owner spanning map tasks), which drives
//! invites, broadcasts roster/event packets to online members, fans guild chat, and persists
//! changes. This module is the model + the [`GuildRegistry`]; the wire sends and name resolution
//! live in `world.rs` (it owns the online directory). upstream: `game/Guilds/{Guild,GuildHandler}`.

// "guild"/"guid" and "invitee"/"inviter" are the domain's own names; they collide under the
// similar-names lint everywhere they meet, which is unavoidable here.
#![expect(clippy::similar_names)]

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
mod codes;
#[cfg(test)]
mod codes_tests;
pub use codes::{GuildCommand, GuildCommandResult, GuildEvent};

use crate::lang;
use crate::locales::Locale;
use crate::mangos_strings::MangosStrings;

pub use wire::opcodes::SMSG_GUILD_DECLINE;

/// A guild always keeps at least this many ranks (the client refuses fewer). upstream:
/// `GUILD_RANKS_MIN_COUNT`.
pub const GUILD_RANKS_MIN_COUNT: usize = 5;
/// The client refuses more than this many ranks. upstream: `GUILD_RANKS_MAX_COUNT`.
pub const GUILD_RANKS_MAX_COUNT: usize = 10;

/// The guild master's fixed rank id (rank 0). upstream: `GR_GUILDMASTER`.
pub const GR_GUILDMASTER: u32 = 0;
/// The officer rank id (1), used as the old leader's rank after a leadership handoff. upstream:
/// `GR_OFFICER`.
pub const GR_OFFICER: u32 = 1;

/// Guild rank rights. The `0x40` bit (`GR_RIGHT_EMPTY`) is the always-set baseline that
/// [`Guild::has_right`] masks against. upstream: `GuildRankRights`.
pub mod rights {
    /// The baseline bit present in every right; `has_right` treats it as "no right".
    pub const EMPTY: u32 = 0x0000_0040;
    /// May listen to guild chat.
    pub const GCHAT_LISTEN: u32 = 0x0000_0041;
    /// May speak in guild chat.
    pub const GCHAT_SPEAK: u32 = 0x0000_0042;
    /// May listen to officer chat.
    pub const OFFCHAT_LISTEN: u32 = 0x0000_0044;
    /// May speak in officer chat.
    pub const OFFCHAT_SPEAK: u32 = 0x0000_0048;
    /// May promote members.
    pub const PROMOTE: u32 = 0x0000_00C0;
    /// May demote members.
    pub const DEMOTE: u32 = 0x0000_0140;
    /// May invite members.
    pub const INVITE: u32 = 0x0000_0050;
    /// May remove (kick) members.
    pub const REMOVE: u32 = 0x0000_0060;
    /// May set the message of the day.
    pub const SET_MOTD: u32 = 0x0000_1040;
    /// May edit public notes.
    pub const EDIT_PUBLIC_NOTE: u32 = 0x0000_2040;
    /// May view officer notes.
    pub const VIEW_OFFICER_NOTE: u32 = 0x0000_4040;
    /// May edit officer notes.
    pub const EDIT_OFFICER_NOTE: u32 = 0x0000_8040;
    /// May modify the guild info text.
    pub const MODIFY_GUILD_INFO: u32 = 0x0001_0040;
    /// Every right (the guild master's). upstream: `GR_RIGHT_ALL`.
    pub const ALL: u32 = 0x000F_F1FF;
}

/// One rank: its display name and its rights mask. upstream: `RankInfo`.
#[derive(Debug, Clone)]
pub struct RankInfo {
    /// The rank's display name.
    pub name: String,
    /// The rank's [`rights`] bitmask.
    pub rights: u32,
}

/// One guild member's stored data. Live level/class/zone are refreshed from the online directory
/// when the member is logged in; the stored values are the last-seen snapshot for offline display.
/// upstream: `MemberSlot`.
#[derive(Debug, Clone)]
pub struct MemberSlot {
    /// The character's guid.
    pub guid: ObjectGuid,
    /// The character's name.
    pub name: String,
    /// The member's rank id (0 = guild master).
    pub rank: u32,
    /// Last-seen level.
    pub level: u8,
    /// Class id.
    pub class: u8,
    /// Race id, resolved from the character row at load and kept in memory only (the
    /// `guild_member` table has no race column). `0` = no character row, which is upstream's
    /// `TEAM_NONE`. Backs the offline team lookup the cross-faction gates need. upstream: the
    /// `SELECT race FROM characters` of `ObjectMgr::GetPlayerTeamByGUID`.
    pub race: u8,
    /// Last-seen zone (area) id.
    pub zone: u32,
    /// The owning account id (for the distinct-account count). upstream: `MemberSlot::accountId`.
    pub account_id: u32,
    /// The public note.
    pub public_note: String,
    /// The officer note (shown only to ranks with the view-officer-note right).
    pub officer_note: String,
    /// Unix second of the last logout (for the offline "days since" in the roster).
    pub logout_time: i64,
}

/// A guild: identity, leader, ranks, members, MOTD/info, emblem, creation time. upstream: `Guild`.
#[derive(Debug, Clone)]
pub struct Guild {
    /// The guild id.
    pub id: u32,
    /// The guild name (unique).
    pub name: String,
    /// The guild master's guid.
    pub leader: ObjectGuid,
    /// The message of the day.
    pub motd: String,
    /// The longer info text.
    pub info: String,
    /// Unix second the guild was created (the `SMSG_GUILD_INFO` date is derived from it).
    pub created_unix: i64,
    /// Tabard: emblem style.
    pub emblem_style: u32,
    /// Tabard: emblem color.
    pub emblem_color: u32,
    /// Tabard: border style.
    pub border_style: u32,
    /// Tabard: border color.
    pub border_color: u32,
    /// Tabard: background color.
    pub background_color: u32,
    /// The rank table (index = rank id; rank 0 is the guild master).
    pub ranks: Vec<RankInfo>,
    /// The member roster.
    pub members: Vec<MemberSlot>,
}

impl Guild {
    /// The lowest rank id (the count of ranks minus one). upstream: `Guild::GetLowestRank`.
    #[must_use]
    pub fn lowest_rank(&self) -> u32 {
        u32::try_from(self.ranks.len().saturating_sub(1)).unwrap_or(0)
    }

    /// The rights of `rank` (an out-of-range rank has none). upstream: `Guild::GetRankRights`.
    #[must_use]
    pub fn rank_rights(&self, rank: u32) -> u32 {
        self.ranks
            .get(rank as usize)
            .map_or(rights::EMPTY, |info| info.rights)
    }

    /// Whether `rank` holds `right` (the `EMPTY` baseline bit does not count). upstream:
    /// `Guild::HasRankRight`.
    #[must_use]
    pub fn has_right(&self, rank: u32, right: u32) -> bool {
        (self.rank_rights(rank) & right) != rights::EMPTY
    }

    /// The display name of `rank` (empty for an out-of-range rank). upstream: `Guild::GetRankName`.
    #[must_use]
    pub fn rank_name(&self, rank: u32) -> String {
        self.ranks
            .get(rank as usize)
            .map_or_else(String::new, |info| info.name.clone())
    }

    /// A member by guid. upstream: `Guild::GetMemberSlot`.
    #[must_use]
    pub fn member(&self, guid: ObjectGuid) -> Option<&MemberSlot> {
        self.members.iter().find(|m| m.guid == guid)
    }

    fn member_mut(&mut self, guid: ObjectGuid) -> Option<&mut MemberSlot> {
        self.members.iter_mut().find(|m| m.guid == guid)
    }

    /// A member by name (exact match). upstream: `Guild::GetMemberSlot(name)`.
    #[must_use]
    pub fn member_by_name(&self, name: &str) -> Option<&MemberSlot> {
        self.members.iter().find(|m| m.name == name)
    }

    /// The rank of `guid`, if a member.
    #[must_use]
    pub fn rank_of(&self, guid: ObjectGuid) -> Option<u32> {
        self.member(guid).map(|m| m.rank)
    }

    /// Repairs any member whose stored rank is out of range (e.g. a rank deleted out of band) by
    /// demoting them to the lowest rank. Called once after a guild is loaded from the database.
    /// upstream: `Guild::LoadMembersFromDB` — `if (RankId >= m_Ranks.size()) RankId = GetLowestRank()`.
    pub fn clamp_member_ranks(&mut self) {
        let lowest = self.lowest_rank();
        let rank_count = self.ranks.len();
        for member in &mut self.members {
            if member.rank as usize >= rank_count {
                member.rank = lowest;
            }
        }
    }

    /// Repairs the leadership structure at load. If the stored leader is no longer a member, the
    /// highest-ranking remaining member (the lowest rank id) is promoted to guild master; the
    /// leader is forced to the guild-master rank; and any stray non-leader member still holding the
    /// guild-master rank is demoted to officer. Returns `false` when the guild has no members to
    /// lead — the caller should drop and delete it. Called once after [`clamp_member_ranks`] on
    /// load. upstream: `Guild::CheckGuildStructure` (+ `DelMember`'s replacement-leader pick).
    ///
    /// [`clamp_member_ranks`]: Self::clamp_member_ranks
    #[must_use]
    pub fn check_structure(&mut self) -> bool {
        // (a) The stored leader is not a member: promote the member with the lowest rank id (the
        // highest rank). With no members at all, the guild cannot stand.
        if !self.members.iter().any(|m| m.guid == self.leader) {
            let Some(new_leader) = self.members.iter().min_by_key(|m| m.rank).map(|m| m.guid)
            else {
                return false;
            };
            self.leader = new_leader;
        }
        // (b) Force the leader to the guild-master rank.
        for member in &mut self.members {
            if member.guid == self.leader {
                member.rank = GR_GUILDMASTER;
            }
        }
        // (c) Only one guild master: demote any other member still at that rank to officer.
        for member in &mut self.members {
            if member.guid != self.leader && member.rank == GR_GUILDMASTER {
                member.rank = GR_OFFICER;
            }
        }
        true
    }

    /// The number of distinct accounts in the guild (a member may hold several characters in it).
    /// upstream: `Guild::GetAccountsNumber`.
    #[must_use]
    pub fn account_count(&self) -> u32 {
        let mut accounts: Vec<u32> = self.members.iter().map(|m| m.account_id).collect();
        accounts.sort_unstable();
        accounts.dedup();
        u32::try_from(accounts.len()).unwrap_or(u32::MAX)
    }
}

/// The default five ranks a new guild is created with, named in the **founder's** language.
///
/// The names are `mangos_string` rows resolved at the founding session's locale, not literals — so
/// a `deDE` founder's guild is created with German rank names. They are then **persisted**, which
/// makes this the one locale-sensitive site in the port that leaves a permanent artifact: every
/// later member reads the founder's language, whatever their own locale is, until someone renames
/// a rank. That asymmetry is upstream's, and is the reason the locale has to be the founder's
/// rather than the reader's.
///
/// upstream: classic/src/game/Guilds/Guild.cpp `Guild::CreateDefaultGuildRanks` (:156), reached
/// from `Guild::Create` as `CreateDefaultGuildRanks(lSession->GetSessionDbLocaleIndex())` (:151).
fn default_ranks(strings: &MangosStrings, locale: Locale) -> Vec<RankInfo> {
    let chat = rights::GCHAT_LISTEN | rights::GCHAT_SPEAK;
    let named = |entry: i32, rights: u32| RankInfo {
        name: strings.get(entry, locale).to_owned(),
        rights,
    };
    // Upstream's five `CreateRank` calls in order: master and officer hold every right, the lower
    // three only guild chat.
    vec![
        named(lang::GUILD_MASTER, rights::ALL),
        named(lang::GUILD_OFFICER, rights::ALL),
        named(lang::GUILD_VETERAN, chat),
        named(lang::GUILD_MEMBER, chat),
        named(lang::GUILD_INITIATE, chat),
    ]
}

/// The server-wide guild table plus the player→guild and invitee→offer indices. upstream:
/// `GuildMgr`.
#[derive(Debug, Default)]
pub struct GuildRegistry {
    guilds: HashMap<u32, Guild>,
    member_of: HashMap<ObjectGuid, u32>,
    /// Pending invite: invitee → (guild id, inviter guid).
    invites: HashMap<ObjectGuid, (u32, ObjectGuid)>,
    next_id: u32,
    /// Guilds whose persisted state changed since the last drain.
    dirty: HashSet<u32>,
    /// Characters who entered a guild since the last drain, whose charters and signatures the
    /// persistence layer must drop. upstream: `Guild::AddMember`'s `RemovePetitionsAndSigns`.
    joined: Vec<ObjectGuid>,
}

/// Identity of a member being added (the leader at create, or an accepting invitee).
pub struct NewMember {
    /// The character's guid.
    pub guid: ObjectGuid,
    /// The character's name.
    pub name: String,
    /// Current level.
    pub level: u8,
    /// Class id.
    pub class: u8,
    /// Race id (`0` = unknown), carried so the roster can answer the team of an offline member.
    pub race: u8,
    /// Current zone (area) id.
    pub zone: u32,
    /// The owning account id.
    pub account_id: u32,
}

impl GuildRegistry {
    /// Rebuilds the registry from persisted guilds at startup.
    #[must_use]
    pub fn from_loaded(loaded: Vec<Guild>) -> Self {
        let mut registry = Self::default();
        for guild in loaded {
            registry.next_id = registry.next_id.max(guild.id + 1);
            for member in &guild.members {
                registry.member_of.insert(member.guid, guild.id);
            }
            registry.guilds.insert(guild.id, guild);
        }
        registry
    }

    /// The guild a player belongs to, if any.
    #[must_use]
    pub fn guild_of(&self, player: ObjectGuid) -> Option<&Guild> {
        self.member_of
            .get(&player)
            .and_then(|id| self.guilds.get(id))
    }

    /// The guild id a player belongs to, if any.
    #[must_use]
    pub fn guild_id_of(&self, player: ObjectGuid) -> Option<u32> {
        self.member_of.get(&player).copied()
    }

    /// A guild by id.
    #[must_use]
    pub fn guild(&self, id: u32) -> Option<&Guild> {
        self.guilds.get(&id)
    }

    /// A guild by name (case-sensitive, like the client). upstream:
    /// classic/src/game/Guilds/GuildMgr.cpp `GuildMgr::GetGuildByName` (:59)
    #[must_use]
    pub fn guild_id_by_name(&self, name: &str) -> Option<u32> {
        self.guilds
            .values()
            .find(|guild| guild.name == name)
            .map(|guild| guild.id)
    }

    /// Whether a guild by this name already exists. upstream: the `if (sGuildMgr.GetGuildByName(
    /// gname))` guard of `Guild::Create`.
    fn name_taken(&self, name: &str) -> bool {
        self.guild_id_by_name(name).is_some()
    }

    fn mark_dirty(&mut self, id: u32) {
        self.dirty.insert(id);
    }

    /// Drains the set of guilds whose persisted state changed.
    pub fn take_dirty(&mut self) -> Vec<u32> {
        self.dirty.drain().collect()
    }

    /// Drains the characters who entered a guild since the last call, oldest first: each one's
    /// signatures on other charters and their own charters must be deleted.
    ///
    /// upstream: classic/src/game/Guilds/Guild.cpp `Guild::AddMember` →
    /// `Player::RemovePetitionsAndSigns` (Player.cpp:16980)
    pub fn take_joined(&mut self) -> Vec<ObjectGuid> {
        std::mem::take(&mut self.joined)
    }

    /// Creates a guild led by `founder`. upstream: `Guild::Create` + the founder `AddMember`.
    ///
    /// `founder_locale` is the **founding session's** locale, and it names the five default ranks
    /// once and for all — see [`default_ranks`] for why that is not the reader's locale.
    ///
    /// # Errors
    /// Returns the `GuildCommandResult` the client should show (name already taken, the name trips
    /// the antispam blacklist, or the founder is already in a guild).
    pub fn create(
        &mut self,
        founder: NewMember,
        name: String,
        now: i64,
        strings: &MangosStrings,
        founder_locale: Locale,
    ) -> Result<u32, GuildCommandResult> {
        if self.member_of.contains_key(&founder.guid) {
            return Err(GuildCommandResult::ALREADY_IN_GUILD);
        }
        if self.name_taken(&name) {
            return Err(GuildCommandResult::GUILD_NAME_EXISTS_S);
        }
        // upstream: `if (sAnticheatLib->ValidateGuildName(gname)) return false;` — a name holding
        // an antispam blacklist entry founds nothing.
        if crate::names::is_spam_guild_name(&name) {
            tracing::info!(name, "attempt to create a guild with a spam name");
            return Err(GuildCommandResult::GUILD_NAME_INVALID);
        }
        // Guild ids are 1-based: a client reads `PLAYER_GUILDID == 0` as "not in a guild", so a
        // guild with id 0 would be invisible (`IsInGuild()` false) despite correct server state.
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let leader = founder.guid;
        let guild = Guild {
            id,
            name,
            leader,
            motd: "No message set.".to_owned(),
            info: String::new(),
            created_unix: now,
            emblem_style: 0,
            emblem_color: 0,
            border_style: 0,
            border_color: 0,
            background_color: 0,
            ranks: default_ranks(strings, founder_locale),
            members: vec![MemberSlot {
                guid: founder.guid,
                name: founder.name,
                rank: GR_GUILDMASTER,
                level: founder.level,
                class: founder.class,
                race: founder.race,
                zone: founder.zone,
                account_id: founder.account_id,
                public_note: String::new(),
                officer_note: String::new(),
                logout_time: now,
            }],
        };
        self.guilds.insert(id, guild);
        self.member_of.insert(leader, id);
        self.joined.push(leader);
        self.mark_dirty(id);
        // upstream Eluna: GUILD_EVENT_ON_CREATE — routed to the world plugin host (guilds are a
        // world-registry subsystem; loading reconstructs directly, never through this method).
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events()
            && let Some(created) = self.guilds.get(&id)
        {
            sink.guild_create(id, leader.raw(), created.name.clone());
        }
        Ok(id)
    }

    /// Records a pending invite (invitee → guild + inviter). upstream: `Player::SetGuildIdInvited`
    /// plus the eventlog inviter record.
    pub fn set_invite(&mut self, invitee: ObjectGuid, guild_id: u32, inviter: ObjectGuid) {
        self.invites.insert(invitee, (guild_id, inviter));
    }

    /// The pending invite for `invitee`, if any.
    #[must_use]
    pub fn invite_of(&self, invitee: ObjectGuid) -> Option<(u32, ObjectGuid)> {
        self.invites.get(&invitee).copied()
    }

    /// Clears a pending invite.
    pub fn clear_invite(&mut self, invitee: ObjectGuid) {
        self.invites.remove(&invitee);
    }

    /// Adds `member` to guild `id` at its lowest rank. upstream: `Guild::AddMember`.
    ///
    /// # Errors
    /// Returns a result code when the guild is gone or the player is already guilded.
    pub fn add_member(
        &mut self,
        id: u32,
        member: NewMember,
        now: i64,
    ) -> Result<(), GuildCommandResult> {
        if self.member_of.contains_key(&member.guid) {
            return Err(GuildCommandResult::ALREADY_IN_GUILD);
        }
        let Some(guild) = self.guilds.get_mut(&id) else {
            return Err(GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD);
        };
        let rank = guild.lowest_rank();
        guild.members.push(MemberSlot {
            guid: member.guid,
            name: member.name,
            rank,
            level: member.level,
            class: member.class,
            race: member.race,
            zone: member.zone,
            account_id: member.account_id,
            public_note: String::new(),
            officer_note: String::new(),
            logout_time: now,
        });
        let member_guid = member.guid;
        self.member_of.insert(member_guid, id);
        self.joined.push(member_guid);
        self.invites.remove(&member_guid);
        self.mark_dirty(id);
        // upstream Eluna: GUILD_EVENT_ON_ADD_MEMBER.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.guild_add_member(id, member_guid.raw());
        }
        Ok(())
    }

    /// Removes a member from their guild. Returns whether the guild should now disband (it emptied,
    /// or the guild master left). upstream: `Guild::DelMember` (the leader-handoff / cleanup core).
    pub fn remove_member(&mut self, guid: ObjectGuid) -> bool {
        let Some(&id) = self.member_of.get(&guid) else {
            return false;
        };
        let Some(guild) = self.guilds.get_mut(&id) else {
            self.member_of.remove(&guid);
            return false;
        };
        let was_leader = guild.leader == guid;
        guild.members.retain(|m| m.guid != guid);
        self.member_of.remove(&guid);
        // upstream Eluna: GUILD_EVENT_ON_REMOVE_MEMBER. A disband (emptied / master left) follows
        // via the caller's `disband`, which fires GUILD_EVENT_ON_DISBAND.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.guild_remove_member(id, guid.raw());
        }
        // Emptied, or the master left: the caller disbands. upstream promotes a new master only
        // when the GM is deleted by other means; the leave/remove handlers disband instead.
        if guild.members.is_empty() || was_leader {
            return true;
        }
        self.mark_dirty(id);
        false
    }

    /// Disbands a guild, clearing every membership. upstream: `Guild::Disband`.
    pub fn disband(&mut self, id: u32) -> Option<Guild> {
        let guild = self.guilds.remove(&id)?;
        for member in &guild.members {
            self.member_of.remove(&member.guid);
        }
        self.invites.retain(|_, (gid, _)| *gid != id);
        self.dirty.insert(id); // persistence layer deletes it
        // upstream Eluna: GUILD_EVENT_ON_DISBAND.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.guild_disband(id);
        }
        Some(guild)
    }

    /// Changes a member's rank. upstream: `MemberSlot::ChangeRank`.
    pub fn set_member_rank(&mut self, guid: ObjectGuid, rank: u32) {
        if let Some(&id) = self.member_of.get(&guid)
            && let Some(guild) = self.guilds.get_mut(&id)
            && let Some(member) = guild.member_mut(guid)
        {
            member.rank = rank;
            self.mark_dirty(id);
        }
    }

    /// Sets a guild's tabard emblem (style/colour, border style/colour, background). upstream:
    /// `Guild::SetEmblem`.
    pub fn set_emblem(
        &mut self,
        id: u32,
        style: u32,
        color: u32,
        border_style: u32,
        border_color: u32,
        background_color: u32,
    ) {
        if let Some(guild) = self.guilds.get_mut(&id) {
            guild.emblem_style = style;
            guild.emblem_color = color;
            guild.border_style = border_style;
            guild.border_color = border_color;
            guild.background_color = background_color;
            self.mark_dirty(id);
        }
    }

    /// Sets a guild's GINFO text. upstream: `Guild::SetGINFO`.
    pub fn set_info(&mut self, id: u32, info: String) {
        if let Some(guild) = self.guilds.get_mut(&id) {
            guild.info = info;
            self.mark_dirty(id);
        }
    }

    /// Hands leadership to `new_leader`, demoting the old master to officer.
    ///
    /// The order is upstream's and it matters: the outgoing master is demoted **first**, then the
    /// incoming one promoted. Handing leadership to whoever already holds it — `.guild rank
    /// <master> 0`, or a `/gleader` naming yourself — is one slot written twice, and the reverse
    /// order would leave the guild's own master sitting at officer rank.
    ///
    /// upstream: the `leaderSlot->ChangeRank(GR_OFFICER)` + `SetLeader` pair of
    /// classic/src/game/Chat/Level3.cpp `HandleGuildRankCommand` (:3055), over
    /// classic/src/game/Guilds/Guild.cpp `Guild::SetLeader` (:473)
    pub fn set_leader(&mut self, id: u32, new_leader: ObjectGuid) {
        if let Some(guild) = self.guilds.get_mut(&id) {
            let old = guild.leader;
            if let Some(member) = guild.member_mut(old) {
                member.rank = GR_OFFICER;
            }
            guild.leader = new_leader;
            if let Some(member) = guild.member_mut(new_leader) {
                member.rank = GR_GUILDMASTER;
            }
            self.mark_dirty(id);
        }
    }

    /// Mutably accesses a guild to apply a field change, marking it dirty. Returns `false` when the
    /// guild is gone.
    pub fn modify(&mut self, id: u32, edit: impl FnOnce(&mut Guild)) -> bool {
        let Some(guild) = self.guilds.get_mut(&id) else {
            return false;
        };
        edit(guild);
        self.mark_dirty(id);
        true
    }

    /// Refreshes a member's live stats (level/zone/logout) from the owning session, e.g. at login or
    /// logout, so the offline roster shows the last-seen values.
    pub fn update_member_stats(
        &mut self,
        guid: ObjectGuid,
        level: u8,
        zone: u32,
        logout_time: i64,
    ) {
        if let Some(&id) = self.member_of.get(&guid)
            && let Some(guild) = self.guilds.get_mut(&id)
            && let Some(member) = guild.member_mut(guid)
        {
            member.level = level;
            member.zone = zone;
            member.logout_time = logout_time;
            self.mark_dirty(id);
        }
    }

    /// Adds a rank with chat rights. upstream: `Guild::CreateRank` (capped at the max count).
    pub fn add_rank(&mut self, id: u32, name: String) {
        if let Some(guild) = self.guilds.get_mut(&id)
            && guild.ranks.len() < GUILD_RANKS_MAX_COUNT
        {
            guild.ranks.push(RankInfo {
                name,
                rights: rights::GCHAT_LISTEN | rights::GCHAT_SPEAK,
            });
            self.mark_dirty(id);
        }
    }

    /// Removes the lowest rank, unless that would drop below the minimum. upstream: `Guild::DelRank`.
    pub fn del_rank(&mut self, id: u32) {
        if let Some(guild) = self.guilds.get_mut(&id)
            && guild.ranks.len() > GUILD_RANKS_MIN_COUNT
        {
            guild.ranks.pop();
            self.mark_dirty(id);
        }
    }

    /// Sets a rank's name and rights (rank 0 always keeps every right). upstream:
    /// `Guild::SetRankName` + `SetRankRights`.
    pub fn set_rank(&mut self, id: u32, rank: u32, name: String, rank_rights: u32) {
        if let Some(guild) = self.guilds.get_mut(&id)
            && let Some(info) = guild.ranks.get_mut(rank as usize)
        {
            info.name = name;
            info.rights = if rank == GR_GUILDMASTER {
                rights::ALL
            } else {
                rank_rights
            };
            self.mark_dirty(id);
        }
    }

    /// Sets a rank's rights, keeping its name (rank 0 always keeps every right). upstream:
    /// `Guild::SetRankRights`.
    pub fn set_rank_rights(&mut self, id: u32, rank: u32, rank_rights: u32) {
        if let Some(guild) = self.guilds.get_mut(&id)
            && let Some(info) = guild.ranks.get_mut(rank as usize)
        {
            info.rights = if rank == GR_GUILDMASTER {
                rights::ALL
            } else {
                rank_rights
            };
            self.mark_dirty(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::HighGuid;

    use crate::locales::{DEFAULT_LOCALE, LocaleText};

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    fn new_member(counter: u32, name: &str) -> NewMember {
        NewMember {
            guid: player(counter),
            name: name.to_owned(),
            level: 10,
            class: 1,
            race: 1,
            zone: 12,
            account_id: counter,
        }
    }

    /// A `mangos_string` store carrying the five default-rank rows the shipped table holds, at
    /// `content_default` only — the same shape the live database has (entries 811-815, every
    /// `content_locN` NULL). Tests that care about the *names* rather than the *locale* use this.
    fn rank_strings() -> MangosStrings {
        MangosStrings::from_rows(
            DEFAULT_LOCALE,
            [
                (
                    lang::GUILD_MASTER,
                    LocaleText::new("Guild Master".to_owned()),
                ),
                (lang::GUILD_OFFICER, LocaleText::new("Officer".to_owned())),
                (lang::GUILD_VETERAN, LocaleText::new("Veteran".to_owned())),
                (lang::GUILD_MEMBER, LocaleText::new("Member".to_owned())),
                (lang::GUILD_INITIATE, LocaleText::new("Initiate".to_owned())),
            ],
        )
    }

    fn slot(counter: u32, name: &str, rank: u32) -> MemberSlot {
        MemberSlot {
            guid: player(counter),
            name: name.to_owned(),
            rank,
            level: 10,
            class: 1,
            race: 1,
            zone: 12,
            account_id: counter,
            public_note: String::new(),
            officer_note: String::new(),
            logout_time: 0,
        }
    }

    /// `.guild create`/`invite`/`delete` all name their guild in quotes, so the registry needs a
    /// by-name lookup — the same one `Guild::Create` already used to refuse a duplicate name. The
    /// match is case-sensitive because the client's is: two guilds differing only in case are two
    /// guilds.
    ///
    /// upstream: classic/src/game/Guilds/GuildMgr.cpp `GuildMgr::GetGuildByName` (:59)
    #[test]
    fn a_guild_is_findable_by_its_exact_name() {
        // Arrange
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");

        // Act / Assert
        assert_eq!(registry.guild_id_by_name("Knights"), Some(id));
        assert_eq!(registry.guild_id_by_name("knights"), None);
        assert_eq!(registry.guild_id_by_name("Knight"), None);
        // The duplicate-name refusal is the same lookup.
        assert_eq!(
            registry.create(
                new_member(2, "Other"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            ),
            Err(GuildCommandResult::GUILD_NAME_EXISTS_S)
        );
    }

    /// Everyone who enters a guild — the founder at create, each member added after — is queued
    /// for `Player::RemovePetitionsAndSigns`, so a signature they gave another charter stops
    /// counting toward it. upstream: classic/src/game/Guilds/Guild.cpp `Guild::AddMember`
    /// (`Player::RemovePetitionsAndSigns(plGuid)`), reached from `Guild::Create` for the leader.
    #[test]
    fn joining_a_guild_queues_the_joiners_petition_cleanup() {
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry
            .add_member(id, new_member(2, "Signer"), 100)
            .expect("add");
        assert!(
            registry
                .add_member(id, new_member(2, "Signer"), 100)
                .is_err(),
            "a refused join queues nothing"
        );

        assert_eq!(registry.take_joined(), vec![player(1), player(2)]);
        assert!(registry.take_joined().is_empty(), "the queue drains");
    }

    /// Handing leadership over demotes the outgoing master to officer — but handing it to whoever
    /// already holds it (`.guild rank <master> 0`, or a `/gleader` naming yourself) is one slot
    /// written twice, and the demotion must not be the write that lands last. Upstream orders it
    /// that way explicitly: `leaderSlot->ChangeRank(GR_OFFICER)` runs BEFORE `SetLeader`, whose own
    /// `ChangeRank(GR_GUILDMASTER)` then wins.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleGuildRankCommand` (:3055) over
    /// classic/src/game/Guilds/Guild.cpp `Guild::SetLeader` (:473)
    #[test]
    fn handing_leadership_over_demotes_only_a_different_master() {
        // Arrange
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry
            .add_member(id, new_member(2, "Heir"), 100)
            .expect("add");

        // Act: to somebody else.
        registry.set_leader(id, player(2));

        // Assert
        let guild = registry.guild(id).expect("guild");
        assert_eq!(guild.leader, player(2));
        assert_eq!(guild.rank_of(player(2)), Some(GR_GUILDMASTER));
        assert_eq!(guild.rank_of(player(1)), Some(GR_OFFICER));

        // Act: to the master who already holds it.
        registry.set_leader(id, player(2));

        // Assert: still the master, not demoted to officer by their own promotion.
        let guild = registry.guild(id).expect("guild");
        assert_eq!(guild.leader, player(2));
        assert_eq!(guild.rank_of(player(2)), Some(GR_GUILDMASTER));
    }

    #[test]
    fn create_seeds_the_leader_and_five_ranks() {
        // Arrange
        let mut registry = GuildRegistry::default();

        // Act
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");

        // Assert
        // Ids are 1-based: id 0 is the client's `PLAYER_GUILDID == 0` "no guild" sentinel, so the
        // first guild must not be 0 (or the founder reads as guild-less).
        assert_eq!(id, 1);
        let guild = registry.guild(id).expect("guild");
        assert_eq!(guild.leader, player(1));
        assert_eq!(guild.ranks.len(), GUILD_RANKS_MIN_COUNT);
        assert_eq!(guild.rank_of(player(1)), Some(GR_GUILDMASTER));
        assert!(guild.has_right(GR_GUILDMASTER, rights::INVITE));
        assert!(!guild.has_right(guild.lowest_rank(), rights::INVITE));
    }

    /// The five default rank names are `mangos_string` rows read at the **founder's** locale, and
    /// they are then frozen into the guild.
    ///
    /// The shipped `mangos_string` table carries zero locale overrides, so this seeds synthetic
    /// ones: against the live data a resolver that ignored its locale argument entirely would look
    /// perfect. Founding the *same* guild twice, once per locale, is what separates "reads the
    /// row" from "reads the row for this session".
    ///
    /// Mutation: making `default_ranks` resolve at `DEFAULT_LOCALE` instead of `founder_locale`
    /// fails this and only this test.
    ///
    /// upstream: classic/src/game/Guilds/Guild.cpp `Guild::CreateDefaultGuildRanks` (:156), fed
    /// `lSession->GetSessionDbLocaleIndex()` by `Guild::Create` (:151).
    #[test]
    fn the_default_rank_names_are_written_in_the_founders_language() {
        // Arrange: entries 811-815 with a German override each, and nothing for any other locale.
        let german = |default: &str, de: &str| {
            let mut text = LocaleText::new(default.to_owned());
            text.set(Locale::DeDe, de.to_owned());
            text
        };
        let strings = MangosStrings::from_rows(
            DEFAULT_LOCALE,
            [
                (lang::GUILD_MASTER, german("Guild Master", "Gildenmeister")),
                (lang::GUILD_OFFICER, german("Officer", "Offizier")),
                (lang::GUILD_VETERAN, german("Veteran", "Veteran")),
                (lang::GUILD_MEMBER, german("Member", "Mitglied")),
                (lang::GUILD_INITIATE, german("Initiate", "Anwärter")),
            ],
        );

        // Act: two founders, same names, different session locales.
        let mut registry = GuildRegistry::default();
        let english = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &strings,
                DEFAULT_LOCALE,
            )
            .expect("english guild");
        let deutsch = registry
            .create(
                new_member(2, "Fuehrer"),
                "Ritter".to_owned(),
                100,
                &strings,
                Locale::DeDe,
            )
            .expect("german guild");

        // Assert: each guild froze the language of the session that founded it.
        let names = |id: u32| -> Vec<String> {
            registry
                .guild(id)
                .expect("guild")
                .ranks
                .iter()
                .map(|rank| rank.name.clone())
                .collect()
        };
        assert_eq!(
            names(english),
            ["Guild Master", "Officer", "Veteran", "Member", "Initiate"],
            "an enUS founder gets the `content_default` column"
        );
        assert_eq!(
            names(deutsch),
            [
                "Gildenmeister",
                "Offizier",
                "Veteran",
                "Mitglied",
                "Anwärter"
            ],
            "a deDE founder gets `content_loc3`, and keeps it forever"
        );
        // The rights are the founder's locale's business only in name: both guilds carry upstream's
        // identical mask ladder, so a locale mix-up cannot pass by matching rights alone.
        assert_eq!(
            registry.guild(deutsch).expect("guild").rank_rights(0),
            rights::ALL
        );
    }

    #[test]
    fn duplicate_name_is_rejected() {
        // Arrange
        let mut registry = GuildRegistry::default();
        registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("first");

        // Act
        let result = registry.create(
            new_member(2, "Other"),
            "Knights".to_owned(),
            100,
            &rank_strings(),
            DEFAULT_LOCALE,
        );

        // Assert
        assert_eq!(result, Err(GuildCommandResult::GUILD_NAME_EXISTS_S));
    }

    /// A guild whose name contains an antispam blacklist entry is never founded, whichever path
    /// (charter turn-in, `.guild create`) asks.
    ///
    /// upstream: classic/src/game/Guilds/Guild.cpp `Guild::Create` (:114-118)
    #[test]
    fn a_spam_guild_name_is_not_founded() {
        // Arrange
        crate::names::install(crate::names::NameBlocklists::new(
            [],
            ["PVPBANK".to_owned()],
        ));
        let mut registry = GuildRegistry::default();

        // Act
        let result = registry.create(
            new_member(1, "Lead"),
            "PVPBANK".to_owned(),
            100,
            &rank_strings(),
            DEFAULT_LOCALE,
        );

        // Assert
        assert_eq!(result, Err(GuildCommandResult::GUILD_NAME_INVALID));
        assert_eq!(registry.guild_id_by_name("PVPBANK"), None);
    }

    #[test]
    fn leader_leaving_signals_disband() {
        // Arrange
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry
            .add_member(id, new_member(2, "Grunt"), 100)
            .expect("add");

        // Act / Assert
        assert!(registry.remove_member(player(1)), "leader leaving disbands");
    }

    #[test]
    fn promote_then_demote_round_trips_rank() {
        // Arrange
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry
            .add_member(id, new_member(2, "Grunt"), 100)
            .expect("add");
        let initiate = registry.guild(id).expect("guild").lowest_rank();

        // Act
        registry.set_member_rank(player(2), initiate - 1);
        let promoted = registry.guild(id).expect("guild").rank_of(player(2));
        registry.set_member_rank(player(2), initiate);
        let demoted = registry.guild(id).expect("guild").rank_of(player(2));

        // Assert
        assert_eq!(promoted, Some(initiate - 1));
        assert_eq!(demoted, Some(initiate));
    }

    #[test]
    fn clamp_demotes_out_of_range_member_rank_to_lowest() {
        // Arrange: a guild whose member carries a rank id past the rank table (a rank deleted
        // out of band), which would otherwise resolve to no rights.
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry
            .add_member(id, new_member(2, "Grunt"), 100)
            .expect("add");
        let guild = registry.guild(id).expect("guild");
        let mut corrupted = guild.clone();
        let stale_rank = u32::try_from(corrupted.ranks.len()).expect("fits") + 3;
        corrupted.member_mut(player(2)).expect("member").rank = stale_rank;

        // Act
        corrupted.clamp_member_ranks();

        // Assert
        assert_eq!(corrupted.rank_of(player(2)), Some(corrupted.lowest_rank()));
        // The leader's valid rank is untouched.
        assert_eq!(corrupted.rank_of(player(1)), Some(GR_GUILDMASTER));
    }

    #[test]
    fn ranks_stay_within_bounds() {
        // Arrange
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");

        // Act: add up to the cap, then one beyond; remove down to the floor, then one beyond.
        for n in 0..GUILD_RANKS_MAX_COUNT + 2 {
            registry.add_rank(id, format!("R{n}"));
        }
        let at_cap = registry.guild(id).expect("guild").ranks.len();
        for _ in 0..GUILD_RANKS_MAX_COUNT {
            registry.del_rank(id);
        }
        let at_floor = registry.guild(id).expect("guild").ranks.len();

        // Assert
        assert_eq!(at_cap, GUILD_RANKS_MAX_COUNT);
        assert_eq!(at_floor, GUILD_RANKS_MIN_COUNT);
    }

    #[test]
    fn a_dangling_leader_promotes_the_highest_ranking_member() {
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry.modify(id, |g| {
            g.members.push(slot(2, "Officer", GR_OFFICER));
            g.members.push(slot(3, "Grunt", 3));
            // The stored leader is no longer a member.
            g.members.retain(|m| m.guid != player(1));
            g.leader = player(9);

            assert!(g.check_structure());
            // The lowest rank id among the remaining members (the officer) is promoted.
            assert_eq!(g.leader, player(2));
            assert_eq!(g.rank_of(player(2)), Some(GR_GUILDMASTER));
            assert_eq!(g.rank_of(player(3)), Some(3));
        });
    }

    #[test]
    fn a_stray_guild_master_is_demoted_to_officer() {
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry.modify(id, |g| {
            // A second member wrongly stored at the guild-master rank.
            g.members.push(slot(2, "Pretender", GR_GUILDMASTER));

            assert!(g.check_structure());
            assert_eq!(g.leader, player(1), "the real leader is unchanged");
            assert_eq!(g.rank_of(player(1)), Some(GR_GUILDMASTER));
            assert_eq!(
                g.rank_of(player(2)),
                Some(GR_OFFICER),
                "the stray GM is demoted"
            );
        });
    }

    #[test]
    fn a_memberless_guild_cannot_establish_a_leader() {
        let mut registry = GuildRegistry::default();
        let id = registry
            .create(
                new_member(1, "Lead"),
                "Knights".to_owned(),
                100,
                &rank_strings(),
                DEFAULT_LOCALE,
            )
            .expect("create");
        registry.modify(id, |g| {
            g.members.clear();
            g.leader = player(9);
            assert!(!g.check_structure(), "no members → the guild cannot stand");
        });
    }
}
