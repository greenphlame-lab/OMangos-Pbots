//! Parties and raids: the cross-map group model and its wire serialization.
//!
//! A [`Group`] is pure bookkeeping — the roster, the leader, the loot rules. It lives in the world
//! registry (the single owner that spans map tasks, like the chat channels), which drives invites,
//! routes the [`SMSG_GROUP_LIST`](Self::group_list_body) roster packet to each member, and tears a
//! group down when it empties. upstream: `game/Groups/Group.*`.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;

pub use wire::opcodes::{SMSG_GROUP_LIST, SMSG_PARTY_MEMBER_STATS};

/// Which party command an [`SMSG_PARTY_COMMAND_RESULT`](crate::groups::PartyResult) answers.
///
/// This is a *world-layer* vocabulary, not a wire type: `SendPartyResult` casts it to `uint32` at
/// the `<<` and never validates it, so `wire::server::group::party_command_result` takes the raw
/// integer and this enum only exists so the call sites read like the C++ does. Note the gap —
/// `1` is not an operation in 1.12.
///
/// upstream: classic/src/game/Server/WorldSession.h:102-106 `enum PartyOperation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyOperation {
    /// `PARTY_OP_INVITE`.
    Invite,
    /// `PARTY_OP_LEAVE`.
    Leave,
}

impl PartyOperation {
    /// The `uint32` the reference writes.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Invite => 0,
            Self::Leave => 2,
        }
    }
}

/// The verdict on `SMSG_PARTY_COMMAND_RESULT` — what the client turns into "you have invited X",
/// "X is already in a group", "you are not the party leader".
///
/// Same status as [`PartyOperation`]: a world-layer vocabulary over a field the reference writes
/// as an unvalidated `uint32`.
///
/// upstream: classic/src/game/Server/WorldSession.h:108-120 `enum PartyResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyResult {
    /// `ERR_PARTY_RESULT_OK`.
    Success,
    /// `ERR_BAD_PLAYER_NAME_S`.
    BadPlayerName,
    /// `ERR_TARGET_NOT_IN_GROUP_S`.
    TargetNotInGroup,
    /// `ERR_GROUP_FULL`.
    GroupFull,
    /// `ERR_ALREADY_IN_GROUP_S`.
    AlreadyInGroup,
    /// `ERR_NOT_IN_GROUP`.
    NotInGroup,
    /// `ERR_NOT_LEADER`.
    NotLeader,
    /// `ERR_PLAYER_WRONG_FACTION`.
    PlayerWrongFaction,
    /// `ERR_IGNORING_YOU_S`.
    IgnoringYou,
}

impl PartyResult {
    /// The `uint32` the reference writes.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Success => 0,
            Self::BadPlayerName => 1,
            Self::TargetNotInGroup => 2,
            Self::GroupFull => 3,
            Self::AlreadyInGroup => 4,
            Self::NotInGroup => 5,
            Self::NotLeader => 6,
            Self::PlayerWrongFaction => 7,
            Self::IgnoringYou => 8,
        }
    }
}

/// The `GROUP_UPDATE_FLAG` bits: a player's own stats and auras, and their charm's (the pet bits).
///
/// The flag VALUES live in [`wire::server::party_stats`] beside the layout that reads them: a mask
/// bit and the field it names are one fact, and splitting them across two crates is how the two
/// drift.
///
/// upstream: `GROUP_UPDATE_FLAG_*`.
pub mod update_flag {
    pub use wire::server::party_stats::{
        FLAG_AURAS as AURAS, FLAG_AURAS_NEGATIVE as AURAS_NEGATIVE, FLAG_CUR_HP as CUR_HP,
        FLAG_CUR_POWER as CUR_POWER, FLAG_LEVEL as LEVEL, FLAG_MAX_HP as MAX_HP,
        FLAG_MAX_POWER as MAX_POWER, FLAG_PET_AURAS as PET_AURAS,
        FLAG_PET_AURAS_NEGATIVE as PET_AURAS_NEGATIVE, FLAG_PET_CUR_HP as PET_CUR_HP,
        FLAG_PET_CUR_POWER as PET_CUR_POWER, FLAG_PET_MAX_HP as PET_MAX_HP,
        FLAG_PET_MAX_POWER as PET_MAX_POWER, FLAG_PET_MODEL_ID as PET_MODEL_ID,
        FLAG_PET_NAME as PET_NAME, FLAG_PET_POWER_TYPE as PET_POWER_TYPE,
        FLAG_POSITION as POSITION, FLAG_POWER_TYPE as POWER_TYPE, FLAG_STATUS as STATUS,
        FLAG_ZONE as ZONE, GROUP_UPDATE_PET as PET,
    };

    /// Every player-vitals flag above (not the auras) — a full party-frame refresh. NOT
    /// [`wire::server::party_stats::GROUP_UPDATE_FULL`], which also names the eleven pet flags.
    pub const PLAYER_FULL: u32 =
        STATUS | CUR_HP | MAX_HP | POWER_TYPE | CUR_POWER | MAX_POWER | LEVEL | ZONE | POSITION;

    /// Both aura flags: upstream's `Unit::UpdateAuraForGroup` always sets the pair together.
    pub const PLAYER_AURAS: u32 = AURAS | AURAS_NEGATIVE;
}

/// A snapshot of a player's party-frame-relevant vitals, cached in the world registry so an
/// out-of-range member's frame can be served and kept fresh. upstream: the `Player` fields read by
/// `BuildPartyMemberStats`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyStats {
    /// The `SMSG_GROUP_LIST`/stats status byte (online | dead | ghost …).
    pub status: u8,
    /// Current / maximum health (vanilla sends these as `u16`).
    pub health: u16,
    /// Maximum health.
    pub max_health: u16,
    /// The active power type (0 mana, 1 rage, 3 energy …).
    pub power_type: u8,
    /// Current power.
    pub power: u16,
    /// Maximum power.
    pub max_power: u16,
    /// Character level.
    pub level: u16,
    /// The zone id the member is in.
    pub zone: u16,
    /// The member's map x / y (vanilla truncates to `u16` for the minimal frame position).
    pub x: u16,
    /// The member's map y.
    pub y: u16,
    /// The member's `UNIT_FIELD_AURA` slots, for the party frame's buff and debuff rows.
    pub auras: wire::server::party_stats::AuraSlots,
    /// The unit in the member's `UNIT_FIELD_CHARM` (a mind-controlled or possessed unit, not an
    /// ordinary pet), for the pet block of the full snapshot and of the incremental update.
    /// upstream: `Player::GetCharm()` in `HandleRequestPartyMemberStatsOpcode` and
    /// `BuildPartyMemberStatsChangedPacket`.
    pub charm: Option<Box<wire::server::party_stats::PartyCharmSnapshot>>,
}

/// What an `SMSG_PARTY_MEMBER_STATS` must carry to bring a groupmate up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatsUpdate {
    /// The `GROUP_UPDATE_FLAG` mask.
    pub mask: u32,
    /// The member's changed aura slots (bit `i` = slot `i`).
    pub aura_update_mask: u64,
    /// The charm's changed aura slots.
    pub charm_aura_update_mask: u64,
}

impl PartyStats {
    /// The `GROUP_UPDATE_FLAG` mask and aura update masks of an `SMSG_PARTY_MEMBER_STATS` that
    /// brings a groupmate holding `previous` up to `self`: the vitals when any of them moved, the
    /// aura blocks for the slots that changed, and the charm's fields. `None` when nothing did.
    ///
    /// The member's vitals are coarsened to "all of them" (the port polls rather than dirty-flags
    /// each field); the auras are exact, as upstream's per-slot `SetAuraUpdateMask` makes them. A
    /// charm gained, lost or swapped names every pet field; a charm that stays names the fields of
    /// it that moved, each as its own setter does.
    /// upstream: `Player::GetGroupUpdateFlag` / `Unit::GetAuraUpdateMask`, set by
    /// `Unit::UpdateAuraForGroup`; `GROUP_UPDATE_PET` on charm/possess/uncharm (Unit.cpp
    /// `Unit::TakeCharmOf`, `Unit::Uncharm`, `Player::RemovePet`'s caller); and the `HasCharmer()`
    /// arms of `SetHealth` / `SetMaxHealth` / `SetPower` / `SetMaxPower` / `SetPowerType` /
    /// `SetDisplayId` / `UpdateAuraForGroup`.
    #[must_use]
    pub fn update_masks(&self, previous: &Self) -> Option<StatsUpdate> {
        let aura_update_mask = self.auras.changed_from(&previous.auras);
        let vitals_changed = Self {
            auras: previous.auras,
            charm: previous.charm.clone(),
            ..self.clone()
        } != *previous;
        let mut mask = if vitals_changed {
            update_flag::PLAYER_FULL
        } else {
            0
        } | if aura_update_mask != 0 {
            update_flag::PLAYER_AURAS
        } else {
            0
        };
        let mut charm_aura_update_mask = 0;
        match (self.charm.as_deref(), previous.charm.as_deref()) {
            (None, None) => {}
            (Some(now), Some(was)) if now.guid == was.guid => {
                charm_aura_update_mask = now.auras.changed_from(&was.auras);
                for (changed, flag) in [
                    (now.name != was.name, update_flag::PET_NAME),
                    (now.display_id != was.display_id, update_flag::PET_MODEL_ID),
                    (now.health != was.health, update_flag::PET_CUR_HP),
                    (now.max_health != was.max_health, update_flag::PET_MAX_HP),
                    (
                        now.power_type != was.power_type,
                        update_flag::PET_POWER_TYPE,
                    ),
                    (now.power != was.power, update_flag::PET_CUR_POWER),
                    (now.max_power != was.max_power, update_flag::PET_MAX_POWER),
                    (
                        charm_aura_update_mask != 0,
                        update_flag::PET_AURAS | update_flag::PET_AURAS_NEGATIVE,
                    ),
                ] {
                    if changed {
                        mask |= flag;
                    }
                }
            }
            (now, _) => {
                mask |= update_flag::PET;
                charm_aura_update_mask = now.map_or(0, |charm| {
                    charm
                        .auras
                        .changed_from(&wire::server::party_stats::AuraSlots::default())
                });
            }
        }
        (mask != 0).then_some(StatsUpdate {
            mask,
            aura_update_mask,
            charm_aura_update_mask,
        })
    }

    /// This snapshot in the widths the wire carries. The cache holds exactly the fields the
    /// packet does, so this is a rename rather than a conversion.
    #[must_use]
    pub fn wire_snapshot(
        &self,
        member: ObjectGuid,
    ) -> wire::server::party_stats::PartyMemberSnapshot {
        wire::server::party_stats::PartyMemberSnapshot {
            guid: member.raw(),
            status: self.status,
            health: self.health,
            max_health: self.max_health,
            power_type: self.power_type,
            power: self.power,
            max_power: self.max_power,
            level: self.level,
            zone: self.zone,
            x: self.x,
            y: self.y,
            auras: self.auras,
        }
    }
}

/// The `SMSG_PARTY_MEMBER_STATS` packet for `member` carrying what `update` names: the fields of
/// its mask, the member's and the charm's changed aura slots.
///
/// The layout — and the fact that the body length varies with the mask — lives in
/// [`wire::server::party_stats::party_member_stats`].
///
/// upstream: `WorldSession::BuildPartyMemberStatsChangedPacket`.
#[must_use]
pub fn party_member_stats(
    member: ObjectGuid,
    stats: &PartyStats,
    update: StatsUpdate,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::party_stats::party_member_stats(
        &stats.wire_snapshot(member),
        update.mask,
        update.aura_update_mask,
        stats.charm.as_deref(),
        update.charm_aura_update_mask,
    )
}

/// The most players a normal party holds. upstream: `MAX_GROUP_SIZE`.
pub const MAX_PARTY_SIZE: usize = 5;
/// The most players a raid holds. upstream: `MAX_RAID_SIZE`.
pub const MAX_RAID_SIZE: usize = 40;

/// `SMSG_GROUP_LIST` per-member status bits, the full `GroupMemberOnlineStatus` set. The world layer
/// folds the cached [`PartyStats::status`] into the roster byte, so `ONLINE`/`DEAD`/`GHOST` are
/// correct on the first frame. The remaining bits (`PVP` 0x02, `PVP_FFA` 0x10, `ZONE_OUT` 0x20,
/// `AFK` 0x40, `DND` 0x80) are not folded here because the port does not cache that state in
/// `PartyStats`; they self-correct on the next `SMSG_PARTY_MEMBER_STATS`. upstream:
/// `GroupMemberOnlineStatus` (Group.h:47-55) / `GetGroupMemberStatus`.
pub(crate) mod status {
    pub const OFFLINE: u8 = 0x00;
    pub const ONLINE: u8 = 0x01;
}

/// Whether a group is a 5-player party or a 40-player raid. upstream: `GroupType`
/// (`GROUP_FLAG_NORMAL` / `GROUP_FLAG_RAID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// A normal party (≤ 5). upstream: `GROUP_FLAG_NORMAL`.
    Party,
    /// A raid (≤ 40, eight subgroups). upstream: `GROUP_FLAG_RAID`.
    Raid,
}

impl GroupKind {
    /// The `SMSG_GROUP_LIST` group-type byte. upstream: `m_groupFlags`.
    #[must_use]
    pub fn flag(self) -> u8 {
        match self {
            GroupKind::Party => 0,
            GroupKind::Raid => 1,
        }
    }

    /// The roster cap for this kind.
    #[must_use]
    pub fn capacity(self) -> usize {
        match self {
            GroupKind::Party => MAX_PARTY_SIZE,
            GroupKind::Raid => MAX_RAID_SIZE,
        }
    }
}

/// How a group splits loot. upstream: the `LootMethod` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LootMethod {
    /// Everyone loots everything. upstream: `FREE_FOR_ALL`.
    FreeForAll,
    /// Loot rights pass around the roster. upstream: `ROUND_ROBIN`.
    RoundRobin,
    /// The master looter assigns threshold-or-better items. upstream: `MASTER_LOOT`.
    Master,
    /// Threshold-or-better items are rolled for. upstream: `GROUP_LOOT`.
    Group,
    /// Like group loot, with a need-over-greed roll. upstream: `NEED_BEFORE_GREED`.
    NeedBeforeGreed,
}

impl LootMethod {
    /// The wire code. upstream: the `LootMethod` value.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            LootMethod::FreeForAll => 0,
            LootMethod::RoundRobin => 1,
            LootMethod::Master => 2,
            LootMethod::Group => 3,
            LootMethod::NeedBeforeGreed => 4,
        }
    }

    /// The method for a stored code, defaulting to group loot for an unknown value.
    #[must_use]
    pub fn from_code(code: u8) -> LootMethod {
        match code {
            0 => LootMethod::FreeForAll,
            1 => LootMethod::RoundRobin,
            2 => LootMethod::Master,
            4 => LootMethod::NeedBeforeGreed,
            _ => LootMethod::Group,
        }
    }
}

/// The default loot threshold a freshly formed group uses (uncommon and better is rolled for).
/// upstream: `ITEM_QUALITY_UNCOMMON`.
pub const DEFAULT_LOOT_THRESHOLD: u8 = 2;

/// One roster entry. The online flag is *not* stored here — it is read from the registry's live
/// online set when the roster is serialized, so it never goes stale. upstream: `MemberSlot`.
#[derive(Debug, Clone)]
pub struct Member {
    /// The member's character guid. upstream: `MemberSlot::guid`.
    pub guid: ObjectGuid,
    /// The member's character name (the client shows it before it has queried the guid).
    /// upstream: `MemberSlot::name`.
    pub name: String,
    /// The raid subgroup (0 for a party). upstream: `MemberSlot::group`.
    pub subgroup: u8,
    /// Whether the member is a raid assistant. upstream: `MemberSlot::assistant`.
    pub assistant: bool,
}

/// A party or raid: its roster, leader, and loot rules. upstream: `Group`.
#[derive(Debug, Clone)]
pub struct Group {
    /// The current leader. upstream: `m_leaderGuid`.
    pub leader: ObjectGuid,
    /// Party or raid. upstream: `m_groupFlags`.
    pub kind: GroupKind,
    /// How loot is split. upstream: `m_lootMethod`.
    pub loot_method: LootMethod,
    /// The minimum item quality that loot rules apply to. upstream: `m_lootThreshold`.
    pub loot_threshold: u8,
    /// The master looter (only meaningful under [`LootMethod::Master`]). upstream:
    /// `m_masterLooterGuid`.
    pub master_looter: ObjectGuid,
    /// The roster, leader first. upstream: `m_memberSlots`.
    pub members: Vec<Member>,
}

impl Group {
    /// Forms a new party around `leader`. A real group defaults to group loot, uncommon threshold.
    /// upstream: `Group::Create`.
    #[must_use]
    pub fn new(leader: ObjectGuid, leader_name: impl Into<String>) -> Self {
        Group {
            leader,
            kind: GroupKind::Party,
            loot_method: LootMethod::Group,
            loot_threshold: DEFAULT_LOOT_THRESHOLD,
            master_looter: ObjectGuid::default(),
            members: vec![Member {
                guid: leader,
                name: leader_name.into(),
                subgroup: 0,
                assistant: false,
            }],
        }
    }

    /// The current roster size. upstream: `GetMembersCount`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.members.len()
    }

    /// Whether the roster is empty (a torn-down group). upstream: `m_memberSlots.empty()`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// Whether the roster is at its cap. upstream: `IsFull`.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.members.len() >= self.kind.capacity()
    }

    /// Whether `guid` is on the roster. upstream: `IsMember`.
    #[must_use]
    pub fn is_member(&self, guid: ObjectGuid) -> bool {
        self.members.iter().any(|m| m.guid == guid)
    }

    /// The roster entry for `guid`, if present.
    #[must_use]
    pub fn member(&self, guid: ObjectGuid) -> Option<&Member> {
        self.members.iter().find(|m| m.guid == guid)
    }

    /// Adds `guid` to the roster, returning `false` if it is full or already a member. In a raid the
    /// new member is placed in the first subgroup with a free slot (a party stays in subgroup 0).
    /// upstream: `Group::AddMember` (the `GetFirstFreeSubGroup` placement in `_addMember`).
    pub fn add_member(&mut self, guid: ObjectGuid, name: impl Into<String>) -> bool {
        if self.is_full() || self.is_member(guid) {
            return false;
        }
        let subgroup = if self.kind == GroupKind::Raid {
            self.first_free_subgroup()
        } else {
            0
        };
        self.members.push(Member {
            guid,
            name: name.into(),
            subgroup,
            assistant: false,
        });
        true
    }

    /// The first raid subgroup (0–7) that holds fewer than five members. `is_full` guarantees one
    /// exists when adding; the `0` fallback is unreachable there. upstream:
    /// `Group::GetFirstFreeSubGroup` + `HasFreeSlotSubGroup`.
    fn first_free_subgroup(&self) -> u8 {
        let subgroup_count = MAX_RAID_SIZE / MAX_PARTY_SIZE;
        (0u8..)
            .take(subgroup_count)
            .find(|&sub| self.members.iter().filter(|m| m.subgroup == sub).count() < MAX_PARTY_SIZE)
            .unwrap_or(0)
    }

    /// Removes `guid` from the roster. If the leader leaves, leadership is reassigned by
    /// [`choose_leader`](Self::choose_leader), preferring an online member (and, in a raid, an
    /// assistant) per `_chooseLeader`. `is_online` reports a member's live presence; with no live
    /// state available (`|_| false`) it falls back to the first slot, matching the C++ "still
    /// nobody online" tail. Returns whether anyone was removed. upstream: `Group::RemoveMember` +
    /// `_chooseLeader`.
    pub fn remove_member(
        &mut self,
        guid: ObjectGuid,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> bool {
        let before = self.members.len();
        self.members.retain(|m| m.guid != guid);
        if self.members.len() == before {
            return false;
        }
        if self.leader == guid
            && let Some(next) = self.choose_leader(&is_online)
        {
            self.leader = next;
        }
        true
    }

    /// Picks a successor leader the way `_chooseLeader` does: skip the current leader, prefer an
    /// online member (one with a live session in this group), and for a raid prefer an assistant —
    /// falling back to the first online non-assistant, then to the first slot when nobody online
    /// qualifies. Returns `None` only on an empty roster. upstream: `Group::_chooseLeader` (the
    /// online == false / removal path).
    #[must_use]
    fn choose_leader(&self, is_online: impl Fn(ObjectGuid) -> bool) -> Option<ObjectGuid> {
        // The online scan, then the C++ "still nobody online" tail: fall back to the first slot.
        self.online_successor(&is_online)
            .or_else(|| self.members.first().map(|m| m.guid))
    }

    /// The best online successor leader: skip the current leader, prefer an online member, and for a
    /// raid prefer an online assistant over an online plain member. Returns `None` when nobody online
    /// (other than the leader) qualifies — the `chosen.IsEmpty()` case. This is the shared core of
    /// `_chooseLeader`; the removal path ([`choose_leader`](Self::choose_leader)) adds a first-slot
    /// fallback, while the offline-leader handoff ([`offline_successor`](Self::offline_successor))
    /// does not, matching `_chooseLeader(true)`'s early return when everyone is offline.
    /// upstream: `Group::_chooseLeader` (the prioritized online scan).
    #[must_use]
    fn online_successor(&self, is_online: impl Fn(ObjectGuid) -> bool) -> Option<ObjectGuid> {
        let mut first_online = None;
        for member in &self.members {
            if member.guid == self.leader || !is_online(member.guid) {
                continue;
            }
            // For a raid, an online non-assistant is only a fallback; keep scanning for an assistant.
            if self.kind == GroupKind::Raid && !member.assistant {
                first_online.get_or_insert(member.guid);
                continue;
            }
            return Some(member.guid);
        }
        first_online
    }

    /// Picks a successor when the leader has gone offline past the delay: an online member is chosen
    /// (raid assistants first), but if *everyone* is offline no handoff happens. Refuses below the
    /// minimum member count, mirroring `_chooseLeader`'s `GetMembersCount() < GetMembersMinCount()`
    /// guard. Returns the new leader's guid, or `None` to leave the leader unchanged.
    /// upstream: `Group::_chooseLeader(true)` (the offline-inactivity path).
    #[must_use]
    fn offline_successor(&self, is_online: impl Fn(ObjectGuid) -> bool) -> Option<ObjectGuid> {
        if self.members.len() < 2 {
            return None;
        }
        self.online_successor(&is_online)
    }

    /// Promotes `guid` to leader, if it is a member. upstream: `Group::ChangeLeader`.
    pub fn set_leader(&mut self, guid: ObjectGuid) -> bool {
        if !self.is_member(guid) {
            return false;
        }
        self.leader = guid;
        true
    }

    /// The `SMSG_GROUP_LIST` packet as `recipient` sees it.
    ///
    /// The layout is [`wire::server::group::group_list`]; what happens here is the part the wire
    /// layer must not do — dropping the recipient from their own roster, resolving each member's
    /// live status, and deciding whether the loot block applies at all.
    ///
    /// `status_of` returns each member's full `GroupMemberOnlineStatus` byte (online | dead |
    /// ghost …), so a dead/ghost member is correct on the first frame rather than only after the
    /// next `SMSG_PARTY_MEMBER_STATS`; it yields [`status::OFFLINE`] (0) for a member who is not
    /// online.
    ///
    /// upstream: `Group::SendUpdateTo` / `GetGroupMemberStatus`.
    #[must_use]
    pub fn group_list_packet(
        &self,
        recipient: ObjectGuid,
        status_of: impl Fn(ObjectGuid) -> u8,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        let rows: Vec<wire::server::group::GroupListMember<'_>> = self
            .members
            .iter()
            .filter(|m| m.guid != recipient)
            .map(|member| wire::server::group::GroupListMember {
                name: &member.name,
                guid: member.guid.raw(),
                status: status_of(member.guid),
                flags: member_flags(member),
            })
            .collect();
        // `if (GetMembersCount() - 1)` — a lone member carries no loot block.
        let loot = (self.members.len() > 1).then(|| wire::server::group::GroupLootRules {
            method: self.loot_method.code(),
            // The reference substitutes the empty guid unless the method IS master loot.
            master_looter: if self.loot_method == LootMethod::Master {
                self.master_looter.raw()
            } else {
                0
            },
            threshold: self.loot_threshold,
        });
        wire::server::group::group_list(
            self.kind.flag(),
            self.member(recipient).map_or(0, member_flags),
            &rows,
            self.leader.raw(),
            loot,
        )
    }
}

/// The `SMSG_GROUP_LIST` per-member flags byte: subgroup with the assistant bit. upstream:
/// `(group | (assistant ? 0x80 : 0))`.
fn member_flags(member: &Member) -> u8 {
    member.subgroup | if member.assistant { 0x80 } else { 0 }
}

/// What an [`invite`](GroupRegistry::invite) resolved to — the world layer turns each into the
/// right wire response.
#[derive(Debug, PartialEq, Eq)]
pub enum InviteOutcome {
    /// The invitee was sent an offer to join group `group_id` (the inviter's, formed if new).
    Invited {
        /// The group the invitee may join on accept.
        group_id: u32,
    },
    /// The invitee already belongs to a group. upstream: `ERR_ALREADY_IN_GROUP_S`.
    AlreadyInGroup,
    /// The invitee already holds a pending offer. upstream: `ERR_ALREADY_IN_GROUP_S`.
    AlreadyPending,
    /// The inviter's group is full. upstream: `ERR_GROUP_FULL`.
    Full,
}

/// What a member removal ([`leave`](GroupRegistry::leave) or [`kick`](GroupRegistry::kick)) did,
/// so the world layer knows whom to notify and how.
#[derive(Debug)]
pub struct LeaveOutcome {
    /// The group that changed.
    pub group_id: u32,
    /// The player who left (or was kicked) — their own client clears its party frame.
    pub removed: ObjectGuid,
    /// Whether the group dissolved (dropped below two members) — its survivors get
    /// `SMSG_GROUP_DESTROYED` rather than a fresh roster.
    pub disbanded: bool,
    /// Who still needs notifying: the remaining roster on a plain departure, or the lone survivor
    /// on a disband (the removed player is never included).
    pub notify: Vec<ObjectGuid>,
}

/// The server-wide set of live groups and the indices that route a player to theirs. Pure
/// bookkeeping; the world registry owns one and performs the wire sends its methods imply.
/// upstream: `GroupMgr` (the global group table).
#[derive(Debug)]
pub struct GroupRegistry {
    groups: HashMap<u32, Group>,
    /// player → their group id.
    member_of: HashMap<ObjectGuid, u32>,
    /// invitee → the group id they were offered.
    invites: HashMap<ObjectGuid, u32>,
    next_id: u32,
    /// Group ids whose membership/state changed since the last [`take_dirty`](Self::take_dirty) —
    /// the world layer drains this to persist (or delete) each one. Not part of the loaded state.
    dirty: HashSet<u32>,
    /// The eight raid-target markers per group (slot → marked guid, 0 = unset). Transient.
    markers: HashMap<u32, [ObjectGuid; 8]>,
    /// Per group, the unix time the leader was last seen online — the inactivity clock the
    /// offline-leader handoff measures against. Seeded lazily the first time a group's leader is
    /// observed offline and reset whenever the leader changes (a fresh leader is online by
    /// definition). Transient, like the C++ field (initialized to "now" on create/load, never
    /// persisted). upstream: `Group::m_leaderLastOnline`.
    leader_last_online: HashMap<u32, u64>,
    /// Minimum roster size retained after a removal. Persisted player groups require two members;
    /// a battleground raid remains valid down to its final participant.
    minimum_members: usize,
}

impl Default for GroupRegistry {
    fn default() -> Self {
        Self {
            groups: HashMap::new(),
            member_of: HashMap::new(),
            invites: HashMap::new(),
            next_id: 0,
            dirty: HashSet::new(),
            markers: HashMap::new(),
            leader_last_online: HashMap::new(),
            minimum_members: 2,
        }
    }
}

impl GroupRegistry {
    /// An independent registry for transient battleground raids. Its high id range cannot collide
    /// with persisted groups in map-side group contexts, and a one-player raid remains alive.
    /// upstream: classic/src/game/Groups/Group.h `Group::GetMembersMinCount` (`IsBattleGroup() ? 1 : 2`).
    #[must_use]
    pub fn battleground() -> Self {
        Self {
            next_id: 0x8000_0000,
            minimum_members: 1,
            ..Self::default()
        }
    }

    /// Creates a transient raid around its first battleground participant.
    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// `BattleGround::AddOrSetPlayerToCorrectBgGroup`'s `new Group; Create` arm.
    pub fn create_battleground_raid(
        &mut self,
        leader: ObjectGuid,
        leader_name: impl Into<String>,
    ) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(0x8000_0001);
        let id = self.next_id;
        let mut group = Group::new(leader, leader_name);
        group.kind = GroupKind::Raid;
        group.master_looter = leader;
        self.member_of.insert(leader, id);
        self.groups.insert(id, group);
        id
    }
    /// Rebuilds the registry from persisted groups (each with its stored id), restoring the
    /// member index and the next-id counter. upstream: `GroupMgr::LoadGroups`.
    #[must_use]
    pub fn from_loaded(groups: Vec<(u32, Group)>) -> Self {
        let mut registry = GroupRegistry::default();
        for (id, group) in groups {
            registry.next_id = registry.next_id.max(id);
            for member in &group.members {
                registry.member_of.insert(member.guid, id);
            }
            registry.groups.insert(id, group);
        }
        registry
    }

    /// Every live group with its id, for persistence. upstream: the `GroupMgr` table iteration.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Group)> {
        self.groups.iter().map(|(&id, group)| (id, group))
    }

    /// The group `player` belongs to, if any.
    #[must_use]
    pub fn group_of(&self, player: ObjectGuid) -> Option<&Group> {
        self.member_of
            .get(&player)
            .and_then(|id| self.groups.get(id))
    }

    /// The id of the group `player` belongs to, if any.
    #[must_use]
    pub fn group_id_of(&self, player: ObjectGuid) -> Option<u32> {
        self.member_of.get(&player).copied()
    }

    /// The group with `id`, if it still exists.
    #[must_use]
    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups.get(&id)
    }

    /// `inviter` offers `invitee` (named for the offer packet) a place in their group, forming a
    /// fresh party led by `inviter` if they had none. upstream: `WorldSession::HandleGroupInviteOpcode`.
    pub fn invite(
        &mut self,
        inviter: ObjectGuid,
        inviter_name: impl Into<String>,
        target: ObjectGuid,
    ) -> InviteOutcome {
        if self.member_of.contains_key(&target) {
            return InviteOutcome::AlreadyInGroup;
        }
        // A character already holding a pending offer is not poached by a second inviter.
        // upstream: the `GetGroupInvite()` reject with `ERR_ALREADY_IN_GROUP_S`.
        if self.invites.contains_key(&target) {
            return InviteOutcome::AlreadyPending;
        }
        let group_id = if let Some(&id) = self.member_of.get(&inviter) {
            id
        } else {
            self.next_id += 1;
            let id = self.next_id;
            self.groups.insert(id, Group::new(inviter, inviter_name));
            self.member_of.insert(inviter, id);
            // upstream Eluna: GROUP_EVENT_ON_CREATE — the leader's first invite forms the group.
            // Routed to the world plugin host (groups are a world-registry subsystem; loading uses
            // `from_loaded`, never this method).
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.group_create(id, inviter.raw());
            }
            id
        };
        if self.groups.get(&group_id).is_some_and(Group::is_full) {
            return InviteOutcome::Full;
        }
        self.invites.insert(target, group_id);
        InviteOutcome::Invited { group_id }
    }

    /// Forms a new party directly from a leader and one member, with no invite handshake — the LFG
    /// matcher pairs two queued solo players into a fresh group. Returns the new group id, or `None`
    /// if either is already grouped. upstream: the `new Group; Create; AddMember` of the LFG matcher.
    pub fn create_lfg_party(
        &mut self,
        leader: ObjectGuid,
        leader_name: impl Into<String>,
        member: ObjectGuid,
        member_name: impl Into<String>,
    ) -> Option<u32> {
        if self.member_of.contains_key(&leader) || self.member_of.contains_key(&member) {
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        let mut group = Group::new(leader, leader_name);
        if !group.add_member(member, member_name) {
            return None;
        }
        self.groups.insert(id, group);
        self.member_of.insert(leader, id);
        self.member_of.insert(member, id);
        self.dirty.insert(id);
        // upstream Eluna: GROUP_EVENT_ON_CREATE + ON_MEMBER_ADD — the LFG matcher forms a fresh
        // group around the leader and adds the paired member.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.group_create(id, leader.raw());
            sink.group_member_add(id, member.raw());
        }
        Some(id)
    }

    /// Adds `member` to an existing group without an invite (the LFG matcher filling a queued
    /// group). Returns whether they joined. upstream: `Group::AddMember(GROUP_LFG)` in the matcher.
    pub fn add_to_group(
        &mut self,
        group_id: u32,
        member: ObjectGuid,
        member_name: impl Into<String>,
    ) -> bool {
        if self.member_of.contains_key(&member) {
            return false;
        }
        let Some(group) = self.groups.get_mut(&group_id) else {
            return false;
        };
        if group.add_member(member, member_name) {
            // upstream: `Group::_addMember`'s target-icon reset for a non-raid group.
            if group.kind != GroupKind::Raid {
                self.markers.remove(&group_id);
            }
            self.member_of.insert(member, group_id);
            self.dirty.insert(group_id);
            // upstream Eluna: GROUP_EVENT_ON_MEMBER_ADD.
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.group_member_add(group_id, member.raw());
            }
            true
        } else {
            false
        }
    }

    /// `invitee` (named for the roster) accepts a pending offer, joining the group. Returns the
    /// group id on success. upstream: `WorldSession::HandleGroupAcceptOpcode`.
    pub fn accept(&mut self, invitee: ObjectGuid, invitee_name: impl Into<String>) -> Option<u32> {
        let group_id = self.invites.remove(&invitee)?;
        let group = self.groups.get_mut(&group_id)?;
        if group.add_member(invitee, invitee_name) {
            // A party resets its target icons whenever someone joins; a raid keeps them.
            // upstream: classic/src/game/Groups/Group.cpp `Group::_addMember` (`if
            // (!IsRaidGroup()) // reset targetIcons for non-raid-groups`).
            if group.kind != GroupKind::Raid {
                self.markers.remove(&group_id);
            }
            self.member_of.insert(invitee, group_id);
            self.dirty.insert(group_id);
            // upstream Eluna: GROUP_EVENT_ON_MEMBER_ADD.
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.group_member_add(group_id, invitee.raw());
            }
            Some(group_id)
        } else {
            None
        }
    }

    /// Drains the set of groups whose state changed, for the world layer to persist or delete.
    pub fn take_dirty(&mut self) -> Vec<u32> {
        self.dirty.drain().collect()
    }

    /// The periodic offline-leader sweep: for every group, refresh the leader's last-seen time while
    /// they are online, and once a leader has been gone longer than `delay` seconds hand leadership
    /// to the next eligible online member (raid assistants first). `now` is the current unix time and
    /// `is_online` reports a member's live presence. Returns the ids of the groups whose leader
    /// actually changed — the world layer reads them to re-send the roster and persist the group;
    /// each is also flagged dirty here. When *everyone* is offline no handoff happens (the new leader
    /// must be reachable), matching `_chooseLeader(true)`'s early return.
    ///
    /// The world registry holds only real player parties/raids — battleground groups live in the
    /// queue/instance layer — so `UpdateOfflineLeader`'s `IsBattleGroup()` guard is satisfied for
    /// every group here. upstream: `Group::UpdateOfflineLeader` driven by `World::Update`'s
    /// `WUPDATE_GROUPS` sweep over `CONFIG_UINT32_GROUP_OFFLINE_LEADER_DELAY`.
    pub fn update_offline_leaders(
        &mut self,
        now: u64,
        delay: u64,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> Vec<u32> {
        let mut handed_off = Vec::new();
        for (&id, group) in &mut self.groups {
            // The leader is still around: reset the inactivity clock and move on.
            if is_online(group.leader) {
                self.leader_last_online.insert(id, now);
                continue;
            }
            // First time we observe this leader offline: start the clock now, so a full `delay`
            // elapses before any handoff (mirroring the C++ field's init-to-now on create/load).
            let last_online = *self.leader_last_online.entry(id).or_insert(now);
            if now.saturating_sub(last_online) < delay {
                continue;
            }
            // Past the delay — promote the best online successor, if one exists.
            if let Some(next) = group.offline_successor(&is_online) {
                group.leader = next;
                // The fresh leader is online by definition, so the clock restarts at `now`.
                self.leader_last_online.insert(id, now);
                self.dirty.insert(id);
                handed_off.push(id);
            }
        }
        handed_off
    }

    /// Sets (or clears, with a null guid) raid-target marker `index` for `player`'s group. When a
    /// non-null `target` is marked it is first cleared from every other slot it occupies — a unit
    /// carries at most one icon — and the cleared slot indices are returned alongside the group id
    /// so the world layer can broadcast each clear before the new mark. upstream: `Group::SetTargetIcon`
    /// (its `if (targetGuid) … SetTargetIcon(i, ObjectGuid())` de-dup recursion).
    pub fn set_marker(
        &mut self,
        player: ObjectGuid,
        index: u8,
        target: ObjectGuid,
    ) -> Option<(u32, Vec<u8>)> {
        let id = *self.member_of.get(&player)?;
        let slots = self.markers.entry(id).or_default();
        // Bounds-check the destination slot before mutating anything.
        if usize::from(index) >= slots.len() {
            return None;
        }
        let mut cleared = Vec::new();
        if target != ObjectGuid::default() {
            for (i, slot) in slots.iter_mut().enumerate() {
                if usize::from(index) != i && *slot == target {
                    *slot = ObjectGuid::default();
                    cleared.push(u8::try_from(i).unwrap_or(0));
                }
            }
        }
        if let Some(slot) = slots.get_mut(usize::from(index)) {
            *slot = target;
        }
        Some((id, cleared))
    }

    /// The full raid-target marker set for `player`'s group (for a query). upstream: the full
    /// raid-target reply.
    #[must_use]
    pub fn markers(&self, player: ObjectGuid) -> Option<(u32, [ObjectGuid; 8])> {
        let id = *self.member_of.get(&player)?;
        Some((id, self.markers.get(&id).copied().unwrap_or_default()))
    }

    /// The group `invitee` holds a pending offer to join, if any. upstream: `Player::GetGroupInvite`.
    #[must_use]
    pub fn pending_invite(&self, invitee: ObjectGuid) -> Option<u32> {
        self.invites.get(&invitee).copied()
    }

    /// `invitee` declines a pending offer; returns the inviter (leader) to inform. A group that
    /// never formed (only its leader, no one left to accept) is destroyed with the last decline,
    /// freeing the leader. upstream: `WorldSession::HandleGroupDeclineOpcode` →
    /// `Player::UninviteFromGroup` (`!IsCreated()` and `GetInviteesCount() <= 1`).
    pub fn decline(&mut self, invitee: ObjectGuid) -> Option<ObjectGuid> {
        let group_id = self.invites.remove(&invitee)?;
        let leader = self.groups.get(&group_id).map(|g| g.leader);
        self.destroy_if_never_formed(group_id);
        leader
    }

    /// Destroys `group_id` when it never formed: it holds only its leader and nobody still has an
    /// offer to join it. A transient battleground raid, valid down to one participant, is always
    /// formed. upstream: `Player::UninviteFromGroup`'s `RemoveAllInvites(); delete group;` arm.
    fn destroy_if_never_formed(&mut self, group_id: u32) {
        if self.minimum_members < 2 || self.invites.values().any(|&id| id == group_id) {
            return;
        }
        let Some(group) = self.groups.get(&group_id) else {
            return;
        };
        if group.len() >= 2 {
            return;
        }
        for member in &group.members {
            self.member_of.remove(&member.guid);
        }
        self.groups.remove(&group_id);
        self.markers.remove(&group_id);
        self.leader_last_online.remove(&group_id);
        // The port announces a group to plugins at its first invite, so its end is announced too.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.group_disband(group_id);
        }
    }

    /// The leader (or a raid assistant) of `requester`'s group withdraws `target`'s outstanding
    /// offer to join it. Returns whether there was such an offer. The last withdrawn offer of a
    /// group that never formed destroys it, exactly as a decline would. The caller has already run
    /// the uninvite permission and the leader/member checks, which come first upstream.
    /// upstream: `HandleGroupUninviteGuidOpcode` / `HandleGroupUninviteOpcode` — `if (Player* plr =
    /// grp->GetInvited(…)) { plr->UninviteFromGroup(); return; }`.
    pub fn withdraw_invite(&mut self, requester: ObjectGuid, target: ObjectGuid) -> bool {
        let Some(group_id) = self.group_id_of(requester) else {
            return false;
        };
        if self.invites.get(&target) != Some(&group_id) {
            return false;
        }
        self.invites.remove(&target);
        self.destroy_if_never_formed(group_id);
        true
    }

    /// `player` drops out of a group they were only invited to — the logout half of the invite
    /// handshake. An invitee's offer is withdrawn (destroying a group that never formed once nobody
    /// is left to accept). The leader of a group that never formed holds the first offer of it
    /// (`Group::AddLeaderInvite`), so their leaving cancels the creation once at most one other
    /// offer is still out, and every offer dies with the group. A formed group is untouched.
    /// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` →
    /// classic/src/game/Entities/Player.cpp `Player::UninviteFromGroup`.
    pub fn uninvite(&mut self, player: ObjectGuid) {
        if self.invites.contains_key(&player) {
            let _ = self.decline(player);
            return;
        }
        let Some(group_id) = self.group_id_of(player) else {
            return;
        };
        if self.minimum_members < 2 || self.groups.get(&group_id).is_none_or(|g| g.len() >= 2) {
            return;
        }
        let pending = self.invites.values().filter(|&&id| id == group_id).count();
        if pending <= 1 {
            self.invites.retain(|_, id| *id != group_id);
            self.destroy_if_never_formed(group_id);
        }
    }

    /// `player` leaves their group, dissolving it if fewer than two remain. `is_online` reports a
    /// member's live presence so the leader handoff can mirror `_chooseLeader`. upstream:
    /// `WorldSession::HandleGroupDisbandOpcode` → `Group::RemoveMember`.
    pub fn leave(
        &mut self,
        player: ObjectGuid,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> Option<LeaveOutcome> {
        self.remove(player, is_online)
    }

    /// Whether `requester` may remove members from their group at all: they need a group, and must
    /// lead it or assist in it. The battleground refusal is the world layer's, which knows where the
    /// requester stands. upstream: `Player::CanUninviteFromGroup` (its first two answers).
    ///
    /// # Errors
    /// `ERR_NOT_IN_GROUP` without a group, `ERR_NOT_LEADER` for a plain member.
    pub fn uninvite_permission(&self, requester: ObjectGuid) -> Result<(), PartyResult> {
        if self.group_of(requester).is_none() {
            return Err(PartyResult::NotInGroup);
        }
        if !self.is_leader_or_assistant(requester) {
            return Err(PartyResult::NotLeader);
        }
        Ok(())
    }

    /// The leader or a raid assistant kicks `target` from their group. Nobody may kick the leader.
    /// `is_online` reports a member's live presence for the leader handoff.
    /// upstream: `WorldSession::HandleGroupUninviteGuidOpcode` / `HandleGroupUninviteOpcode` —
    /// `CanUninviteFromGroup`, then "raid assistant cannot kick leader", then `IsMember`.
    ///
    /// # Errors
    /// The `SMSG_PARTY_COMMAND_RESULT` answer for a refusal: `ERR_NOT_IN_GROUP`, `ERR_NOT_LEADER`
    /// (a plain member, or the leader as target) or `ERR_TARGET_NOT_IN_GROUP_S`.
    pub fn kick(
        &mut self,
        requester: ObjectGuid,
        target: ObjectGuid,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> Result<LeaveOutcome, PartyResult> {
        self.uninvite_permission(requester)?;
        let group = self.group_of(requester).ok_or(PartyResult::NotInGroup)?;
        if group.leader == target {
            return Err(PartyResult::NotLeader);
        }
        if !group.is_member(target) {
            return Err(PartyResult::TargetNotInGroup);
        }
        self.remove(target, is_online)
            .ok_or(PartyResult::TargetNotInGroup)
    }

    /// Removes `player` from their group, dissolving it when fewer than two remain.
    fn remove(
        &mut self,
        player: ObjectGuid,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> Option<LeaveOutcome> {
        let group_id = self.member_of.remove(&player)?;
        self.dirty.insert(group_id);
        // upstream Eluna: GROUP_EVENT_ON_MEMBER_REMOVE — fires for every leave/kick; a disband (the
        // group dropping below two) additionally fires ON_DISBAND below.
        #[cfg(feature = "plugins")]
        if let Some(sink) = crate::plugins::world_events() {
            sink.group_member_remove(group_id, player.raw());
        }
        let group = self.groups.get_mut(&group_id)?;
        let leader_left = group.leader == player;
        group.remove_member(player, is_online);
        // A removal that reassigned leadership invalidates the offline clock — re-seed next sweep.
        if leader_left {
            self.leader_last_online.remove(&group_id);
        }
        if group.len() < self.minimum_members {
            // A lone survivor means the party is over: clear it out and notify them.
            let survivors: Vec<ObjectGuid> = group.members.iter().map(|m| m.guid).collect();
            for survivor in &survivors {
                self.member_of.remove(survivor);
            }
            self.groups.remove(&group_id);
            self.leader_last_online.remove(&group_id);
            self.markers.remove(&group_id);
            // A dissolved group takes its outstanding offers with it. upstream:
            // classic/src/game/Groups/Group.cpp `Group::Disband` (`RemoveAllInvites()`).
            self.invites.retain(|_, id| *id != group_id);
            // upstream Eluna: GROUP_EVENT_ON_DISBAND — the party dropped below two members.
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.group_disband(group_id);
            }
            Some(LeaveOutcome {
                group_id,
                removed: player,
                disbanded: true,
                notify: survivors,
            })
        } else {
            Some(LeaveOutcome {
                group_id,
                removed: player,
                disbanded: false,
                notify: group.members.iter().map(|m| m.guid).collect(),
            })
        }
    }

    /// The leader promotes `target` to lead the group. Refused unless the requester *is* the leader
    /// and `target` is an online member (`is_online` reports live presence); returns the group id on success. upstream:
    /// `WorldSession::HandleGroupSetLeaderOpcode` → `Group::ChangeLeader`.
    pub fn promote(
        &mut self,
        requester: ObjectGuid,
        target: ObjectGuid,
        is_online: impl Fn(ObjectGuid) -> bool,
    ) -> Option<u32> {
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        // The new leader must be online right now. upstream: `sObjectMgr.GetPlayer(guid)`.
        if !is_online(target) {
            return None;
        }
        if group.leader == requester && group.set_leader(target) {
            self.dirty.insert(id);
            // A new leader resets the offline clock — the next sweep re-seeds it from their presence.
            self.leader_last_online.remove(&id);
            Some(id)
        } else {
            None
        }
    }

    /// The leader sets the group's loot rules. Refused unless the requester is the leader; returns
    /// the group id on success. upstream: `WorldSession::HandleLootMethodOpcode`.
    pub fn set_loot_method(
        &mut self,
        requester: ObjectGuid,
        method: LootMethod,
        master: ObjectGuid,
        threshold: u8,
    ) -> Option<u32> {
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        if group.leader != requester {
            return None;
        }
        group.loot_method = method;
        group.master_looter = master;
        group.loot_threshold = threshold;
        self.dirty.insert(id);
        Some(id)
    }

    /// The leader turns their party into a raid (raising the cap to 40 and enabling subgroups).
    /// Refused unless the requester is the leader; returns the group id on success. upstream:
    /// `WorldSession::HandleGroupRaidConvertOpcode` → `Group::ConvertToRaid`.
    pub fn convert_to_raid(&mut self, requester: ObjectGuid) -> Option<u32> {
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        // The leader only, and not below the minimum member count (2) — a lone "group" cannot be
        // converted. upstream: `GetMembersCount() >= GetMembersMinCount()`.
        if group.leader != requester || group.members.len() < 2 {
            return None;
        }
        group.kind = GroupKind::Raid;
        self.dirty.insert(id);
        Some(id)
    }

    /// Whether `player` is their group's leader or a raid assistant — the permission a raid-target
    /// mark, a ready-check start, a sub-group move, and an invite from an existing group require.
    /// upstream: `Group::IsLeader(guid) || Group::IsAssistant(guid)`.
    #[must_use]
    pub fn is_leader_or_assistant(&self, player: ObjectGuid) -> bool {
        self.group_of(player).is_some_and(|group| {
            group.leader == player
                || group
                    .members
                    .iter()
                    .any(|m| m.guid == player && m.assistant)
        })
    }

    /// The leader sets or clears `target`'s raid-assistant bit. Refused unless the requester is the
    /// leader of a raid and `target` is a member; returns the group id on success.
    /// upstream: `WorldSession::HandleGroupAssistantLeaderOpcode` → `Group::SetAssistant`.
    pub fn set_assistant(
        &mut self,
        requester: ObjectGuid,
        target: ObjectGuid,
        assistant: bool,
    ) -> Option<u32> {
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        // The assistant rank exists only in a raid. upstream: classic/src/game/Groups/Group.h
        // `Group::SetAssistant` (`if (!IsRaidGroup()) return;`).
        if group.leader != requester || group.kind != GroupKind::Raid {
            return None;
        }
        let member = group.members.iter_mut().find(|m| m.guid == target)?;
        member.assistant = assistant;
        self.dirty.insert(id);
        Some(id)
    }

    /// Swaps the subgroups of two named raid members. Refused unless the requester is the raid
    /// leader or an assistant, both names resolve to members, and their subgroups differ; returns
    /// the group id on success. upstream: `WorldSession::HandleGroupSwapSubGroupOpcode`.
    pub fn swap_member_subgroups(
        &mut self,
        requester: ObjectGuid,
        name1: &str,
        name2: &str,
    ) -> Option<u32> {
        if !self.is_leader_or_assistant(requester) {
            return None;
        }
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        if group.kind != GroupKind::Raid {
            return None;
        }
        let sub1 = group
            .members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name1))
            .map(|m| m.subgroup)?;
        let sub2 = group
            .members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name2))
            .map(|m| m.subgroup)?;
        if sub1 == sub2 {
            return None;
        }
        for member in &mut group.members {
            if member.name.eq_ignore_ascii_case(name1) {
                member.subgroup = sub2;
            } else if member.name.eq_ignore_ascii_case(name2) {
                member.subgroup = sub1;
            }
        }
        self.dirty.insert(id);
        Some(id)
    }

    /// The leader or an assistant moves a raid member to subgroup `subgroup` (0–7). Refused unless
    /// the requester is the leader or an assistant of a raid, the subgroup is valid, the destination
    /// subgroup has a free slot (< 5 members), and the target is a member; returns the group id on
    /// success. upstream: `WorldSession::HandleGroupChangeSubGroupOpcode` (the leader-or-assistant
    /// gate + `Group::HasFreeSlotSubGroup`).
    pub fn set_member_subgroup(
        &mut self,
        requester: ObjectGuid,
        target: ObjectGuid,
        subgroup: u8,
    ) -> Option<u32> {
        if !self.is_leader_or_assistant(requester) {
            return None;
        }
        let id = *self.member_of.get(&requester)?;
        let group = self.groups.get_mut(&id)?;
        if group.kind != GroupKind::Raid || usize::from(subgroup) >= MAX_RAID_SIZE / MAX_PARTY_SIZE
        {
            return None;
        }
        // The destination subgroup must hold fewer than five members before the move — a raid
        // subgroup is one party. upstream: `HasFreeSlotSubGroup` (`m_subGroupsCounts[subgroup] <
        // MAX_GROUP_SIZE`).
        let occupancy = group
            .members
            .iter()
            .filter(|m| m.subgroup == subgroup)
            .count();
        if occupancy >= MAX_PARTY_SIZE {
            return None;
        }
        let member = group.members.iter_mut().find(|m| m.guid == target)?;
        member.subgroup = subgroup;
        self.dirty.insert(id);
        Some(id)
    }

    /// The name of `guid` within `player`'s group, if it is a member there — for the kick-by-name
    /// opcode, whose target is resolved against the roster. upstream: the `_uninvite` name lookup.
    #[must_use]
    pub fn member_named(&self, player: ObjectGuid, name: &str) -> Option<ObjectGuid> {
        self.group_of(player)?
            .members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
            .map(|m| m.guid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_raw(u64::from(counter))
    }

    /// A groupmate is sent the vitals when any moved and the aura blocks for exactly the slots that
    /// changed — an aura landing alone sends only the aura flags, which upstream sets as a pair.
    /// upstream: Unit.cpp `Unit::UpdateAuraForGroup`, GroupHandler.cpp
    /// `WorldSession::BuildPartyMemberStatsChangedPacket`.
    #[test]
    fn a_stats_update_names_the_vitals_and_the_changed_aura_slots() {
        let before = PartyStats {
            health: 100,
            ..PartyStats::default()
        };
        assert_eq!(
            before.update_masks(&before),
            None,
            "nothing changed, nothing is sent"
        );

        let mut buffed = before.clone();
        buffed.auras.0[3] = 1243;
        buffed.auras.0[35] = 0x1234;
        assert_eq!(
            buffed.update_masks(&before),
            Some(StatsUpdate {
                mask: update_flag::PLAYER_AURAS,
                aura_update_mask: (1 << 3) | (1 << 35),
                charm_aura_update_mask: 0,
            })
        );

        let hurt = PartyStats {
            health: 90,
            ..buffed.clone()
        };
        assert_eq!(
            hurt.update_masks(&buffed)
                .map(|u| (u.mask, u.aura_update_mask)),
            Some((update_flag::PLAYER_FULL, 0)),
            "a vitals change carries no aura block"
        );
        assert_eq!(update_flag::PLAYER_AURAS, 0x0200 | 0x0400);
    }

    /// Gaining or losing a charm names every pet field; a charm that stays names only what of it
    /// moved, and an incremental packet then carries the pet block.
    ///
    /// upstream: Unit.cpp — `SetGroupUpdateFlag(GROUP_UPDATE_PET)` on charm and uncharm, and
    /// `SetHealth`'s `HasCharmer()` arm (`GROUP_UPDATE_FLAG_PET_CUR_HP`); GroupHandler.cpp
    /// `BuildPartyMemberStatsChangedPacket`'s pet arms.
    #[test]
    fn a_charm_rides_the_incremental_stats_update() {
        let alone = PartyStats::default();
        let mut charm = wire::server::party_stats::PartyCharmSnapshot {
            guid: 0xF130_0000_0000_0042,
            name: "Thrall".to_owned(),
            health: 50,
            max_health: 100,
            ..Default::default()
        };
        charm.auras.0[1] = 7;
        let charming = PartyStats {
            charm: Some(Box::new(charm.clone())),
            ..alone.clone()
        };

        let gained = charming.update_masks(&alone).expect("a charm landed");
        assert_eq!(gained.mask, update_flag::PET);
        assert_eq!(gained.charm_aura_update_mask, 1 << 1);
        assert_eq!(
            alone.update_masks(&charming).map(|u| u.mask),
            Some(update_flag::PET),
            "losing it names every pet field too"
        );

        let mut hurt_charm = charm;
        hurt_charm.health = 40;
        let hurt = PartyStats {
            charm: Some(Box::new(hurt_charm)),
            ..alone
        };
        let update = hurt.update_masks(&charming).expect("the charm was hurt");
        assert_eq!(update.mask, update_flag::PET_CUR_HP);

        // The packet: packed guid (2 bytes for counter 1), the mask, then the pet's u16 health.
        let (_, body) = party_member_stats(ObjectGuid::from_raw(1), &hurt, update);
        assert_eq!(
            body.get(2..6),
            Some(&update_flag::PET_CUR_HP.to_le_bytes()[..])
        );
        assert_eq!(body.get(6..), Some(&40_u16.to_le_bytes()[..]));
    }

    #[test]
    fn a_new_party_holds_only_its_leader() {
        // Arrange / Act
        let group = Group::new(guid(1), "Aleader");

        // Assert
        assert_eq!(group.len(), 1);
        assert!(group.is_member(guid(1)));
        assert_eq!(group.leader, guid(1));
        assert_eq!(group.kind, GroupKind::Party);
    }

    #[test]
    fn create_lfg_party_forms_a_two_person_group_without_an_invite() {
        // Arrange
        let mut registry = GroupRegistry::default();

        // Act
        let id = registry.create_lfg_party(guid(1), "Lead", guid(2), "Mate");

        // Assert: both are members of the new party.
        let id = id.expect("party created");
        assert_eq!(registry.group_id_of(guid(1)), Some(id));
        assert_eq!(registry.group_id_of(guid(2)), Some(id));
        assert_eq!(registry.group(id).map(Group::len), Some(2));
    }

    #[test]
    fn create_lfg_party_refuses_an_already_grouped_player() {
        // Arrange: player 2 is already in a party.
        let mut registry = GroupRegistry::default();
        let _ = registry.create_lfg_party(guid(2), "Mate", guid(3), "Other");

        // Act / Assert: a new pairing that reuses player 2 is rejected.
        assert_eq!(
            registry.create_lfg_party(guid(1), "Lead", guid(2), "Mate"),
            None
        );
    }

    #[test]
    fn add_to_group_joins_an_existing_lfg_group() {
        // Arrange
        let mut registry = GroupRegistry::default();
        let id = registry
            .create_lfg_party(guid(1), "Lead", guid(2), "Mate")
            .expect("party");

        // Act
        let joined = registry.add_to_group(id, guid(3), "Third");

        // Assert
        assert!(joined);
        assert_eq!(registry.group_id_of(guid(3)), Some(id));
        assert_eq!(registry.group(id).map(Group::len), Some(3));
    }

    #[test]
    fn a_party_fills_to_five_then_rejects() {
        // Arrange
        let mut group = Group::new(guid(1), "Leader");

        // Act: four more fill it; the sixth is rejected.
        for i in 2..=5 {
            assert!(group.add_member(guid(i), format!("M{i}")));
        }

        // Assert
        assert!(group.is_full());
        assert!(!group.add_member(guid(6), "Toomany"));
        assert!(!group.add_member(guid(2), "Dup"), "a duplicate is rejected");
    }

    #[test]
    fn the_leader_leaving_hands_off_to_the_next_member() {
        // Arrange
        let mut group = Group::new(guid(1), "Leader");
        group.add_member(guid(2), "Second");

        // Act: the survivor is online, so the handoff lands on them.
        assert!(group.remove_member(guid(1), |g| g == guid(2)));

        // Assert
        assert_eq!(group.leader, guid(2), "leadership passes to the survivor");
        assert_eq!(group.len(), 1);
    }

    #[test]
    fn leader_handoff_prefers_an_online_member_over_an_offline_first_slot() {
        // Arrange: a party led by 1; member 2 is offline, member 3 online.
        let mut group = Group::new(guid(1), "Leader");
        group.add_member(guid(2), "Offline");
        group.add_member(guid(3), "Online");

        // Act
        assert!(group.remove_member(guid(1), |g| g == guid(3)));

        // Assert: 3 (online) takes over, not the first-slot 2 (offline).
        assert_eq!(group.leader, guid(3));
    }

    #[test]
    fn raid_leader_handoff_prefers_an_online_assistant() {
        // Arrange: a raid led by 1; 2 is an online plain member, 3 an online assistant.
        let mut group = Group::new(guid(1), "Leader");
        group.kind = GroupKind::Raid;
        group.add_member(guid(2), "Member");
        group.add_member(guid(3), "Assistant");
        if let Some(m) = group.members.iter_mut().find(|m| m.guid == guid(3)) {
            m.assistant = true;
        }

        // Act
        assert!(group.remove_member(guid(1), |_| true));

        // Assert: the assistant is chosen over the earlier-slot plain member.
        assert_eq!(group.leader, guid(3));
    }

    #[test]
    fn group_list_names_the_other_member_and_the_leader() {
        // Arrange: a two-player party, both online, viewed by the leader.
        let mut group = Group::new(guid(0x11), "Lead");
        group.add_member(guid(0x22), "Bob");

        // Act
        let (_, body) = group.group_list_packet(guid(0x11), |_| status::ONLINE);

        // Assert: groupType, ownFlags, count-1, then Bob's slot, then the leader + loot block.
        let expected = {
            let mut e = Vec::new();
            e.push(0u8); // party
            e.push(0u8); // leader's own flags (subgroup 0, no assistant)
            e.extend_from_slice(&1u32.to_le_bytes()); // one other member
            e.extend_from_slice(b"Bob\0");
            e.extend_from_slice(&0x22u64.to_le_bytes());
            e.push(status::ONLINE);
            e.push(0u8); // Bob's flags
            e.extend_from_slice(&0x11u64.to_le_bytes()); // leader guid
            e.push(LootMethod::Group.code());
            e.extend_from_slice(&0u64.to_le_bytes()); // no master looter
            e.push(DEFAULT_LOOT_THRESHOLD);
            e.push(0u8); // heroic, unused
            e
        };
        assert_eq!(body, expected);
    }

    /// Two serialized member rows, so a shifted row has somewhere to shift TO.
    ///
    /// The other `group_list_body` tests use a two-member group viewed by the leader, which writes
    /// a count of 1 and a single row — and a single row hides exactly the mistake this packet
    /// invites: a wrong count or a mis-sized member row shifts every LATER row, then the leader
    /// guid and the loot block. With one row there is no later row to shift. Three members viewed
    /// by the leader is the smallest case that writes two.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:683-706) —
    /// `uint32(GetMembersCount() - 1)` then a row per member that is not the recipient.
    #[test]
    fn group_list_writes_every_other_member_in_order() {
        // Arrange: a three-player party viewed by the leader, so Bob and Cat both get a row.
        let mut group = Group::new(guid(0x11), "Lead");
        group.add_member(guid(0x22), "Bob");
        group.add_member(guid(0x33), "Cat");

        // Act
        let (_, body) = group.group_list_packet(guid(0x11), |_| status::ONLINE);

        // Assert
        let expected = {
            let mut e = Vec::new();
            e.push(0u8); // party
            e.push(0u8); // the leader's own flags
            e.extend_from_slice(&2u32.to_le_bytes()); // TWO others, not three members
            e.extend_from_slice(b"Bob\0");
            e.extend_from_slice(&0x22u64.to_le_bytes());
            e.push(status::ONLINE);
            e.push(0u8);
            e.extend_from_slice(b"Cat\0");
            e.extend_from_slice(&0x33u64.to_le_bytes());
            e.push(status::ONLINE);
            e.push(0u8);
            e.extend_from_slice(&0x11u64.to_le_bytes()); // leader, after BOTH rows
            e.push(LootMethod::Group.code());
            e.extend_from_slice(&0u64.to_le_bytes());
            e.push(DEFAULT_LOOT_THRESHOLD);
            e.push(0u8); // heroic, unused
            e
        };
        assert_eq!(body, expected);
    }

    #[test]
    fn group_list_carries_the_full_member_status_byte() {
        // Arrange: a two-player party; Bob is online but dead-and-ghost (ONLINE | DEAD | GHOST).
        const DEAD_GHOST: u8 = status::ONLINE | 0x04 | 0x08;
        let mut group = Group::new(guid(0x11), "Lead");
        group.add_member(guid(0x22), "Bob");

        // Act
        let (_, body) = group.group_list_packet(guid(0x11), |g| {
            if g == guid(0x22) {
                DEAD_GHOST
            } else {
                status::OFFLINE
            }
        });

        // Assert: Bob's status byte is the full set, not bare ONLINE. The status byte sits right
        // after his packed name + 8-byte guid: 2 header bytes + 4 count + 4 name ("Bob\0") + 8 guid.
        let status_index = 2 + 4 + b"Bob\0".len() + 8;
        assert_eq!(body.get(status_index).copied(), Some(DEAD_GHOST));
    }

    #[test]
    fn marking_a_unit_clears_its_earlier_icon() {
        // Arrange: a leader marks the same unit on two different slots in turn.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        let unit = guid(0x99);

        // Act: skull on slot 0, then cross on slot 1 — slot 0 must be cleared.
        let _ = reg.set_marker(guid(1), 0, unit);
        let (_, cleared) = reg.set_marker(guid(1), 1, unit).expect("a group exists");

        // Assert: slot 0 is reported cleared, and only slot 1 still holds the unit.
        assert_eq!(cleared, vec![0]);
        let (_, slots) = reg.markers(guid(1)).expect("a group exists");
        assert_eq!(slots[0], ObjectGuid::default());
        assert_eq!(slots[1], unit);
    }

    #[test]
    fn invite_then_accept_forms_a_two_player_party() {
        // Arrange
        let mut reg = GroupRegistry::default();

        // Act
        let outcome = reg.invite(guid(1), "Lead", guid(2));
        let group_id = match outcome {
            InviteOutcome::Invited { group_id } => group_id,
            other => panic!("expected an invite, got {other:?}"),
        };
        let accepted = reg.accept(guid(2), "Bob");

        // Assert
        assert_eq!(accepted, Some(group_id));
        assert_eq!(reg.group_of(guid(2)).map(Group::len), Some(2));
        assert_eq!(reg.group_of(guid(1)).map(|g| g.leader), Some(guid(1)));
    }

    #[test]
    fn inviting_someone_already_grouped_is_refused() {
        // Arrange: 2 is already in 1's party.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");

        // Act / Assert
        assert_eq!(
            reg.invite(guid(3), "Other", guid(2)),
            InviteOutcome::AlreadyInGroup
        );
    }

    #[test]
    fn declining_clears_the_offer_and_names_the_leader() {
        // Arrange
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));

        // Act
        let inviter = reg.decline(guid(2));

        // Assert
        assert_eq!(inviter, Some(guid(1)), "the leader is told");
        assert_eq!(reg.accept(guid(2), "Bob"), None, "the offer is gone");
    }

    /// A decline that leaves nobody to accept destroys the never-formed group, so the inviter is
    /// free to be invited elsewhere; while another invite is still out, the group waits for it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UninviteFromGroup` — "group creation
    /// was cancelled due to everyone declining invitations => destroy".
    #[test]
    fn the_last_decline_destroys_a_group_that_never_formed() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.invite(guid(1), "Lead", guid(3));

        assert_eq!(reg.decline(guid(2)), Some(guid(1)));
        assert!(
            reg.group_of(guid(1)).is_some(),
            "a second invite is still pending"
        );

        assert_eq!(
            reg.decline(guid(3)),
            Some(guid(1)),
            "the leader is still told"
        );
        assert!(reg.group_of(guid(1)).is_none(), "nobody is left to accept");
        assert_eq!(
            reg.invite(guid(4), "Other", guid(1)),
            InviteOutcome::Invited { group_id: 2 },
            "the inviter may now be invited by someone else"
        );
    }

    #[test]
    fn a_pending_invitee_is_not_poached_by_a_second_inviter() {
        // Arrange: 1 has already offered 3 a place.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(3));

        // Act: a second inviter targets the same pending character.
        let outcome = reg.invite(guid(2), "Other", guid(3));

        // Assert
        assert_eq!(outcome, InviteOutcome::AlreadyPending);
    }

    #[test]
    fn the_leader_grants_assistant_and_it_unlocks_leader_or_assistant_rights() {
        // Arrange: a raid led by 1 with member 2.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.convert_to_raid(guid(1));

        // Act: the leader promotes 2 to assistant.
        let granted = reg.set_assistant(guid(1), guid(2), true);

        // Assert
        assert!(granted.is_some());
        assert!(reg.is_leader_or_assistant(guid(2)), "assistant now");
        // A non-leader, non-assistant cannot grant assistant.
        assert_eq!(reg.set_assistant(guid(2), guid(1), true), None);
    }

    #[test]
    fn an_assistant_swaps_two_raid_members_subgroups() {
        // Arrange: a raid (1 leader, 2, 3); the leader places 2 in subgroup 1.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");
        reg.convert_to_raid(guid(1));
        let target = reg.member_named(guid(1), "Bob").expect("member");
        reg.set_member_subgroup(guid(1), target, 1);

        // Act: the leader swaps Bob (subgroup 1) and Cid (subgroup 0).
        let swapped = reg.swap_member_subgroups(guid(1), "Bob", "Cid");

        // Assert
        assert!(swapped.is_some());
        let group = reg.group_of(guid(1)).expect("group");
        let bob = group.members.iter().find(|m| m.name == "Bob").expect("bob");
        let cid = group.members.iter().find(|m| m.name == "Cid").expect("cid");
        assert_eq!(bob.subgroup, 0, "Bob took Cid's subgroup");
        assert_eq!(cid.subgroup, 1, "Cid took Bob's subgroup");
    }

    #[test]
    fn a_sixth_raid_member_lands_in_the_next_subgroup() {
        // Arrange: a full five-player party (subgroup 0), converted to a raid.
        let mut reg = GroupRegistry::default();
        for n in 2..=5 {
            reg.invite(guid(1), "Lead", guid(n));
            reg.accept(guid(n), format!("M{n}"));
        }
        reg.convert_to_raid(guid(1));

        // Act: a sixth player joins the raid.
        reg.invite(guid(1), "Lead", guid(6));
        reg.accept(guid(6), "Six");

        // Assert: subgroup 0 was full, so the sixth lands in subgroup 1.
        let group = reg.group_of(guid(1)).expect("group");
        let six = group
            .members
            .iter()
            .find(|m| m.guid == guid(6))
            .expect("six");
        assert_eq!(six.subgroup, 1);
    }

    #[test]
    fn a_full_subgroup_rejects_another_member_move() {
        // Arrange: a six-player raid — guids 1–5 fill subgroup 0, the sixth auto-lands in subgroup 1.
        let mut reg = GroupRegistry::default();
        for n in 2..=5 {
            reg.invite(guid(1), "Lead", guid(n));
            reg.accept(guid(n), format!("M{n}"));
        }
        reg.convert_to_raid(guid(1));
        reg.invite(guid(1), "Lead", guid(6));
        reg.accept(guid(6), "Six");

        // Act / Assert: the sixth cannot move back into the full subgroup 0, but an empty one takes it.
        assert!(
            reg.set_member_subgroup(guid(1), guid(6), 0).is_none(),
            "subgroup 0 already holds five"
        );
        assert!(reg.set_member_subgroup(guid(1), guid(6), 2).is_some());
    }

    #[test]
    fn an_assistant_may_change_a_members_subgroup() {
        // Arrange: a raid where member 2 is an assistant.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");
        reg.convert_to_raid(guid(1));
        reg.set_assistant(guid(1), guid(2), true);

        // Act: the assistant moves Cid to subgroup 1.
        let moved = reg.set_member_subgroup(guid(2), guid(3), 1);

        // Assert
        assert!(moved.is_some(), "an assistant may change subgroups");
    }

    #[test]
    fn a_third_member_leaving_keeps_the_party_alive() {
        // Arrange: a three-player party.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");

        // Act
        let outcome = reg.leave(guid(3), |_| true).expect("a member left");

        // Assert
        assert!(!outcome.disbanded);
        assert_eq!(outcome.notify.len(), 2);
        assert!(reg.group_of(guid(3)).is_none());
    }

    #[test]
    fn dropping_to_one_member_disbands_the_party() {
        // Arrange: a two-player party.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");

        // Act: the leader leaves.
        let outcome = reg.leave(guid(1), |_| true).expect("the leader left");

        // Assert: the survivor is told the party is destroyed, and nobody is grouped.
        assert!(outcome.disbanded);
        assert_eq!(outcome.notify, vec![guid(2)]);
        assert!(reg.group_of(guid(2)).is_none());
    }

    #[test]
    fn only_the_leader_may_promote_and_only_a_member() {
        // Arrange: a three-player party led by 1.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");

        // Act / Assert: a non-leader can't promote; a non-member can't be promoted.
        assert_eq!(
            reg.promote(guid(2), guid(3), |_| true),
            None,
            "only the leader promotes"
        );
        assert_eq!(
            reg.promote(guid(1), guid(9), |_| true),
            None,
            "the target must be a member"
        );
        // The leader promotes a member.
        assert!(reg.promote(guid(1), guid(2), |_| true).is_some());
        assert_eq!(reg.group_of(guid(1)).map(|g| g.leader), Some(guid(2)));
    }

    #[test]
    fn only_the_leader_may_kick_and_not_themselves() {
        // Arrange: a three-player party led by 1.
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");

        // Act / Assert
        assert_eq!(
            reg.kick(guid(2), guid(3), |_| true).err(),
            Some(PartyResult::NotLeader),
            "a plain member can't kick"
        );
        assert_eq!(
            reg.kick(guid(1), guid(1), |_| true).err(),
            Some(PartyResult::NotLeader),
            "nobody kicks the leader, the leader included"
        );
        assert_eq!(
            reg.kick(guid(1), guid(9), |_| true).err(),
            Some(PartyResult::TargetNotInGroup)
        );
        assert_eq!(
            reg.kick(guid(9), guid(3), |_| true).err(),
            Some(PartyResult::NotInGroup)
        );
        let outcome = reg
            .kick(guid(1), guid(3), |_| true)
            .expect("the leader kicks a member");
        assert_eq!(outcome.removed, guid(3));
        assert!(!outcome.disbanded);
        assert!(reg.group_of(guid(3)).is_none());
    }

    /// A raid assistant may remove any member but the leader.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUninviteFromGroup` (`IsLeader ||
    /// IsAssistant`) and GroupHandler.cpp `HandleGroupUninviteGuidOpcode` ("raid assistant cannot
    /// kick leader" → `ERR_NOT_LEADER`).
    #[test]
    fn a_raid_assistant_may_kick_anyone_but_the_leader() {
        let mut reg = GroupRegistry::default();
        for (member, name) in [(2, "Bob"), (3, "Cid"), (4, "Dan")] {
            reg.invite(guid(1), "Lead", guid(member));
            reg.accept(guid(member), name);
        }
        reg.convert_to_raid(guid(1));
        reg.set_assistant(guid(1), guid(2), true);

        assert_eq!(
            reg.kick(guid(2), guid(1), |_| true).err(),
            Some(PartyResult::NotLeader),
            "an assistant cannot kick the leader"
        );
        let outcome = reg
            .kick(guid(2), guid(3), |_| true)
            .expect("an assistant kicks a member");
        assert_eq!(outcome.removed, guid(3));
        assert_eq!(
            reg.kick(guid(4), guid(2), |_| true).err(),
            Some(PartyResult::NotLeader),
            "a plain raid member still cannot"
        );
    }

    #[test]
    fn a_solo_group_list_omits_the_loot_block() {
        // Arrange: a lone leader (the loot tail is only sent with > 1 member).
        let group = Group::new(guid(0x11), "Lead");

        // Act
        let (_, body) = group.group_list_packet(guid(0x11), |_| status::ONLINE);

        // Assert: type, own flags, count-1 == 0, leader guid — and nothing after.
        let mut expected = vec![0u8, 0u8];
        expected.extend_from_slice(&0u32.to_le_bytes());
        expected.extend_from_slice(&0x11u64.to_le_bytes());
        assert_eq!(body, expected);
    }

    #[test]
    fn an_offline_leader_keeps_leadership_until_the_delay_passes() {
        // Arrange: a party whose leader (1) is offline; member 2 is online.
        let mut reg = GroupRegistry::default();
        let id = reg
            .create_lfg_party(guid(1), "Lead", guid(2), "Mate")
            .expect("party");

        // Act: the very first sweep seeds the clock to `now`, so no handoff happens yet.
        let handed_off = reg.update_offline_leaders(1_000, 300, |g| g == guid(2));

        // Assert
        assert!(handed_off.is_empty(), "the clock has only just started");
        assert_eq!(reg.group(id).map(|g| g.leader), Some(guid(1)));
    }

    #[test]
    fn an_offline_leader_hands_off_after_the_delay() {
        // Arrange: leader 1 offline, member 2 online; the clock starts at t=1000.
        let mut reg = GroupRegistry::default();
        let id = reg
            .create_lfg_party(guid(1), "Lead", guid(2), "Mate")
            .expect("party");
        reg.update_offline_leaders(1_000, 300, |g| g == guid(2));

        // Act: past the delay, leadership passes to the online member.
        let handed_off = reg.update_offline_leaders(1_301, 300, |g| g == guid(2));

        // Assert
        assert_eq!(handed_off, vec![id]);
        assert_eq!(reg.group(id).map(|g| g.leader), Some(guid(2)));
    }

    #[test]
    fn an_online_leader_never_loses_leadership() {
        // Arrange: the leader stays online across both sweeps.
        let mut reg = GroupRegistry::default();
        let id = reg
            .create_lfg_party(guid(1), "Lead", guid(2), "Mate")
            .expect("party");

        // Act
        reg.update_offline_leaders(1_000, 300, |_| true);
        let handed_off = reg.update_offline_leaders(9_999, 300, |_| true);

        // Assert
        assert!(handed_off.is_empty());
        assert_eq!(reg.group(id).map(|g| g.leader), Some(guid(1)));
    }

    #[test]
    fn no_handoff_when_everyone_is_offline() {
        // Arrange: both members offline past the delay.
        let mut reg = GroupRegistry::default();
        let id = reg
            .create_lfg_party(guid(1), "Lead", guid(2), "Mate")
            .expect("party");
        reg.update_offline_leaders(1_000, 300, |_| false);

        // Act
        let handed_off = reg.update_offline_leaders(2_000, 300, |_| false);

        // Assert: nobody to hand to — leadership is unchanged.
        assert!(handed_off.is_empty());
        assert_eq!(reg.group(id).map(|g| g.leader), Some(guid(1)));
    }

    #[test]
    fn an_offline_human_leader_never_hands_off_to_a_bot_member() {
        // Arrange: a human leader (1) with a bot member (2). The world layer's handoff predicate
        // reports a bot as an INELIGIBLE successor (online-and-not-a-bot), so even though the bot is
        // logged in, it is not a candidate. This is the fix for the "after a restart the human is
        // offline for a while and the party's leadership drifts onto a bot, leaving every member
        // masterless" bug.
        // The only online member is the bot (2), which the predicate rules out as a successor.
        let is_eligible_successor = |_g: ObjectGuid| false;
        let mut reg = GroupRegistry::default();
        let id = reg
            .create_lfg_party(guid(1), "Human", guid(2), "Bot")
            .expect("party");
        reg.update_offline_leaders(1_000, 300, is_eligible_successor);

        // Act: well past the delay, with the human still offline and only the bot online.
        let handed_off = reg.update_offline_leaders(9_999, 300, is_eligible_successor);

        // Assert: no handoff — the human keeps the crown, so the bots keep their master.
        assert!(handed_off.is_empty());
        assert_eq!(reg.group(id).map(|g| g.leader), Some(guid(1)));
    }

    /// The assistant bit is a raid-only rank: in a five-man party the grant is a no-op, so it can
    /// never unlock the leader-or-assistant rights (invites, ready checks, raid icons) there.
    ///
    /// upstream: classic/src/game/Groups/Group.h `Group::SetAssistant` (`if (!IsRaidGroup())
    /// return;`).
    #[test]
    fn assistant_cannot_be_granted_in_a_party() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");

        assert_eq!(reg.set_assistant(guid(1), guid(2), true), None);
        assert!(
            !reg.is_leader_or_assistant(guid(2)),
            "a party member never holds the assistant rights"
        );
    }

    /// Leadership only passes to a member who is online right now.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupSetLeaderOpcode`
    /// (`Player* player = sObjectMgr.GetPlayer(guid); if (!player || …) return;`).
    #[test]
    fn leadership_is_never_handed_to_an_offline_member() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");

        assert_eq!(reg.promote(guid(1), guid(2), |g| g != guid(2)), None);
        assert_eq!(reg.group_of(guid(1)).map(|g| g.leader), Some(guid(1)));
        assert!(reg.promote(guid(1), guid(2), |_| true).is_some());
        assert_eq!(reg.group_of(guid(1)).map(|g| g.leader), Some(guid(2)));
    }

    /// A member joining a party wipes its target icons; a raid keeps them.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::_addMember` (`if (!IsRaidGroup()) //
    /// reset targetIcons for non-raid-groups`).
    #[test]
    fn a_member_joining_a_party_clears_its_target_icons() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.set_marker(guid(1), 7, guid(0x50));

        reg.invite(guid(1), "Lead", guid(3));
        reg.accept(guid(3), "Cid");
        assert_eq!(
            reg.markers(guid(3)).map(|(_, icons)| icons),
            Some([ObjectGuid::default(); 8]),
            "the party's skull is gone"
        );

        reg.set_marker(guid(1), 7, guid(0x50));
        let id = reg.group_id_of(guid(1)).expect("group");
        assert!(reg.add_to_group(id, guid(4), "Dan"));
        assert_eq!(
            reg.markers(guid(4)).map(|(_, icons)| icons[7]),
            Some(ObjectGuid::default()),
            "the matcher's join clears them too"
        );

        reg.convert_to_raid(guid(1));
        reg.set_marker(guid(1), 7, guid(0x50));
        reg.invite(guid(1), "Lead", guid(5));
        reg.accept(guid(5), "Eve");
        assert_eq!(
            reg.markers(guid(5)).map(|(_, icons)| icons[7]),
            Some(guid(0x50)),
            "a raid keeps its icons"
        );
    }

    /// The leader withdraws an outstanding offer; the last withdrawn offer of a group that never
    /// formed destroys it, as a decline would.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleGroupUninviteGuidOpcode` (`if
    /// (Player* plr = grp->GetInvited(guid)) { plr->UninviteFromGroup(); return; }`).
    #[test]
    fn the_leader_withdraws_a_pending_invite() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.invite(guid(1), "Lead", guid(3));

        assert!(reg.withdraw_invite(guid(1), guid(2)));
        assert_eq!(reg.pending_invite(guid(2)), None);
        assert!(reg.group_of(guid(1)).is_some(), "3 may still accept");
        assert!(!reg.withdraw_invite(guid(1), guid(9)), "nobody was invited");
        assert!(
            !reg.withdraw_invite(guid(4), guid(3)),
            "not the requester's offer"
        );

        assert!(reg.withdraw_invite(guid(1), guid(3)));
        assert!(
            reg.group_of(guid(1)).is_none(),
            "the group never formed and nobody is left to accept"
        );
    }

    /// A logging-out invitee's offer is withdrawn; a logging-out leader of a group that never
    /// formed destroys it once at most one offer is left, and every offer goes with it.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` →
    /// Entities/Player.cpp `Player::UninviteFromGroup` (the leader is the group's first invitee,
    /// `Group::AddLeaderInvite`).
    #[test]
    fn logging_out_uninvites_from_a_pending_group() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.invite(guid(1), "Lead", guid(3));
        reg.uninvite(guid(2));
        assert_eq!(reg.pending_invite(guid(2)), None);
        assert!(reg.group_of(guid(1)).is_some());

        reg.uninvite(guid(1));
        assert!(
            reg.group_of(guid(1)).is_none(),
            "the leader's offer was the last but one"
        );
        assert_eq!(reg.pending_invite(guid(3)), None, "its offers die with it");

        // A formed group is untouched by the uninvite.
        reg.invite(guid(4), "Lead", guid(5));
        reg.accept(guid(5), "Eve");
        reg.uninvite(guid(4));
        assert_eq!(reg.group_of(guid(5)).map(Group::len), Some(2));
    }

    /// A group that dissolves takes its outstanding offers with it, so a late accept cannot land in
    /// a group that is gone.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::Disband` (`RemoveAllInvites()`).
    #[test]
    fn a_dissolved_group_drops_its_pending_invites() {
        let mut reg = GroupRegistry::default();
        reg.invite(guid(1), "Lead", guid(2));
        reg.accept(guid(2), "Bob");
        reg.invite(guid(1), "Lead", guid(3));

        let outcome = reg.leave(guid(2), |_| true).expect("left");
        assert!(outcome.disbanded);
        assert_eq!(reg.pending_invite(guid(3)), None);
    }
}
