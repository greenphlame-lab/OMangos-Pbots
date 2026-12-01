//! Party/group/raid orchestration free functions, relocated verbatim from [`super`](super).
//!
//! The `WorldHandle`/`run_world`-layer group handlers: party/raid invite/promote/remove, the
//! fan-out helpers (rolls, minimap pings, ready checks, raid targets, group chat, rosters), the
//! LFG/meeting-stone request routing, and group persistence. Byte-identical moves — bodies, doc
//! comments, and `upstream:` provenance tags are carried unchanged.

use std::collections::HashMap;

use db::PgPool;
use rand::Rng;
use shared::ObjectGuid;
use wire::server::group as group_wire;
use wire::server::lfg as lfg_wire;

use super::chat_state::online_chat_tag;
use super::loot_state::GroupLootCfg;
use super::{MapHandle, OnlinePlayer, Outgoing, chat_wire, send_raw_to};
use crate::bg;
use crate::config::ServerConfig;
use crate::entities::Player;
use crate::groups;
use crate::lfg;

/// Which current/original group chat channel a client selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupChatKind {
    /// Original party, subgroup-local while the original group is a raid.
    Party,
    /// Original raid.
    Raid,
    /// Original raid, leader-only, rendered as `[Raid Leader]`.
    RaidLeader,
    /// Current-group raid warning; inside a battleground this is the faction raid.
    RaidWarning,
    /// Current battleground faction raid.
    Battleground,
    /// Current battleground faction raid, leader-only.
    BattlegroundLeader,
}

impl GroupChatKind {
    /// The `CHAT_MSG_*` type this kind is sent (and was received) as.
    pub(crate) const fn chat_type(self) -> u32 {
        match self {
            Self::BattlegroundLeader => wire::server::chat::CHAT_MSG_BATTLEGROUND_LEADER,
            Self::Battleground => wire::server::chat::CHAT_MSG_BATTLEGROUND,
            Self::RaidWarning => wire::server::chat::CHAT_MSG_RAID_WARNING,
            Self::Raid => wire::server::chat::CHAT_MSG_RAID,
            Self::RaidLeader => wire::server::chat::CHAT_MSG_RAID_LEADER,
            Self::Party => wire::server::chat::CHAT_MSG_PARTY,
        }
    }

    fn uses_battleground_group(self) -> bool {
        matches!(
            self,
            Self::RaidWarning | Self::Battleground | Self::BattlegroundLeader
        )
    }

    #[cfg(feature = "playerbots")]
    pub(crate) fn is_raid(self) -> bool {
        !matches!(self, Self::Party)
    }
}

/// One party/raid client request. The world registry resolves names and drives the
/// [`groups::GroupRegistry`], then sends the roster/notice packets each implies.
pub enum GroupRequest {
    /// `CMSG_GROUP_INVITE` — offer the named character a place in the inviter's party.
    Invite {
        /// The target character's name.
        target_name: String,
    },
    /// `CMSG_GROUP_ACCEPT` — join the offered group.
    Accept,
    /// `CMSG_GROUP_DECLINE` — refuse the offer.
    Decline,
    /// `CMSG_GROUP_DISBAND` — leave the current group (dissolving it if too few remain).
    Leave,
    /// `CMSG_GROUP_SET_LEADER` — the leader hands leadership to the member with this guid.
    SetLeader {
        /// The new leader's character guid.
        target: ObjectGuid,
    },
    /// `CMSG_GROUP_UNINVITE_GUID` — the leader kicks the member with this guid.
    Kick {
        /// The kicked member's character guid.
        target: ObjectGuid,
    },
    /// `CMSG_GROUP_UNINVITE` — the leader kicks the member named here (resolved against the roster).
    KickByName {
        /// The kicked member's character name.
        name: String,
    },
    /// `CMSG_GROUP_RAID_CONVERT` — the leader turns the party into a raid.
    ConvertToRaid,
    /// `CMSG_GROUP_CHANGE_SUB_GROUP` — the leader moves the named raid member to a subgroup.
    ChangeSubgroup {
        /// The member's character name.
        name: String,
        /// The destination subgroup (0–7).
        subgroup: u8,
    },
    /// `MSG_RAID_READY_CHECK` — the leader starts a ready check (`answer` = `None`) or a member
    /// responds (`answer` = `Some(state)`); either way it fans to the group.
    ReadyCheck {
        /// `None` to start a check, `Some(state)` to answer one.
        answer: Option<u8>,
    },
    /// `MSG_RAID_TARGET_UPDATE` — set/clear a raid target marker (`index` 0–7, guid 0 clears), or
    /// query the current set (`index` 0xFF).
    RaidTarget {
        /// The marker slot (0–7), or 0xFF to request the full set.
        index: u8,
        /// The marked unit (0 to clear).
        target: ObjectGuid,
    },
    /// A raid target marker set by the server itself on a member's behalf — a playerbot's mark.
    /// Upstream's playerbot calls `Group::SetTargetIcon` directly, beneath the opcode handler, so
    /// the handler's leader/assistant gate does not apply: a bot in a human-led party marks the
    /// kill order like any upstream bot does. upstream:
    /// classic/src/modules/PlayerBots/playerbot/strategy/actions/RtiAction.cpp
    /// `MarkRtiAction::Execute` (`group->SetTargetIcon(index, guid)`).
    ServerRaidTarget {
        /// The marker slot (0–7).
        index: u8,
        /// The marked unit (0 to clear).
        target: ObjectGuid,
    },
    /// `CMSG_LOOT_METHOD` — the leader sets how the group splits loot.
    SetLootMethod {
        /// The loot-method code (0 FFA … 4 need-before-greed), as the raw `uint32` the wire
        /// carries. The reference reads a plain `uint32` and only casts it in
        /// `Group::SetLootMethod`, so the narrowing happens here, in the world layer.
        method: u32,
        /// The master looter (only meaningful under master loot).
        master: ObjectGuid,
        /// The minimum item quality the rules apply to. Raw `uint32`, same reasoning as `method`.
        threshold: u32,
    },
    /// `CMSG_MESSAGECHAT` with `CHAT_MSG_PARTY`/`_RAID` — a line to every group member.
    Chat {
        /// The selected chat channel and therefore which retained/current group receives it.
        kind: GroupChatKind,
        /// The spoken language id.
        language: u32,
        /// The chat line.
        message: String,
    },
    /// `CMSG_GROUP_ASSISTANT_LEADER` — the leader sets/clears a member's raid-assistant bit.
    SetAssistant {
        /// The member whose assistant bit changes.
        target: ObjectGuid,
        /// `true` to grant assistant, `false` to revoke.
        assistant: bool,
    },
    /// `CMSG_GROUP_SWAP_SUB_GROUP` — the leader/assistant swaps two raid members' subgroups.
    SwapSubgroup {
        /// The first member's name.
        name1: String,
        /// The second member's name.
        name2: String,
    },
    /// `MSG_RANDOM_ROLL` — a `/roll` broadcast to the group (or back to self when ungrouped).
    RandomRoll {
        /// The roll's lower bound.
        minimum: u32,
        /// The roll's upper bound.
        maximum: u32,
    },
    /// `MSG_MINIMAP_PING` — a minimap ping relayed to the rest of the group.
    MinimapPing {
        /// The ping's world x.
        x: f32,
        /// The ping's world y.
        y: f32,
    },
}

impl GroupRequest {
    /// Whether CMaNGOS resolves this opcode through the player's current battleground raid instead
    /// of the separately retained original party/raid.
    pub(crate) fn uses_battleground_group(&self) -> bool {
        match self {
            Self::Invite { .. } | Self::Accept | Self::Decline | Self::ConvertToRaid => false,
            Self::Chat { kind, .. } => kind.uses_battleground_group(),
            _ => true,
        }
    }

    /// Whether this request is battleground chat, which upstream resolves against the
    /// battleground raid ALONE: outside one it is dropped, never sent to the ordinary group.
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    /// `CHAT_MSG_BATTLEGROUND`/`_LEADER` (`if (!group || !group->IsBattleGroup()) return;`)
    pub(crate) fn needs_battleground_group(&self) -> bool {
        matches!(
            self,
            Self::Chat {
                kind: GroupChatKind::Battleground | GroupChatKind::BattlegroundLeader,
                ..
            }
        )
    }
}

/// One meeting-stone LFG request, routed to the world registry's [`lfg::LfgQueue`] (cross-map, like
/// groups). The map task validates the stone GO and resolves its area before forwarding.
/// upstream: the `LFGHandler` meeting-stone opcodes.
#[derive(Clone, Copy)]
pub enum MeetingStoneRequest {
    /// `CMSG_MEETINGSTONE_JOIN` — queue for the stone's `area_id`.
    Join {
        /// The `meetingstone.areaID` of the clicked stone.
        area_id: u32,
        /// The joiner's dominant talent tab when `LFG.Matchmaking` is on, so the queue can offer
        /// them the one role their spec plays instead of every role their class can fill; `None`
        /// with the option off. Resolved map-side, which is where the talents and the DBC are.
        /// upstream: `LFGMgr::AddToQueue`'s `CalculateTalentRoles` / `CalculateRoles` split
        talent_tab: Option<u32>,
    },
    /// `CMSG_MEETINGSTONE_LEAVE` — leave the queue.
    Leave,
    /// `CMSG_MEETINGSTONE_INFO` — report the current queue status.
    Info,
}

/// One player waiting in the meeting-stone LFG queue, as the population manager's `CheckLfgQueue`
/// reads it: every solo-queued player, and every member of a queued group.
/// upstream: the per-player `LFGPlayerQueueInfo` / `LFGGroupQueueInfo` reads of
/// `RandomPlayerbotMgr::CheckLfgQueue` (`MANGOSBOT_ZERO`).
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LfgQueueSnapshotRow {
    /// The queued player's raw guid.
    pub guid: u64,
    /// `true` Alliance, `false` Horde.
    pub alliance: bool,
    /// Whether the player is a server-side bot (a filler) rather than a human (whose wait is what
    /// tells the bots which dungeon needs them).
    pub is_bot: bool,
    /// The meeting stone's `areaID` the player (or their group) is queued for.
    pub area_id: u32,
    /// Whether the player is queued as a member of a group rather than solo.
    pub grouped: bool,
    /// The LFG roles the player may fill (solo), or the roles the queued group still lacks.
    pub roles: u8,
    /// How long the player has waited solo, ms (`0` for a group member — upstream keeps no wait
    /// time on a group). upstream: `LFGPlayerQueueInfo::timeInLFG`.
    pub time_in_lfg_ms: u32,
    /// The continent map of the player's closest graveyard: the map they stand on, or for a
    /// player inside an instance the continent its entrance is on (`instance_template.parent`) —
    /// where upstream's `GetClosestGraveYard` finds the graveyard linked to that dungeon.
    /// upstream: `CheckLfgQueue`'s `ClosestGrave` (packed as `zoneId << 16` into `LfgDungeons`,
    /// whose `map_id` `LfgJoinAction::JoinLFG` compares to the bot's map).
    pub grave_map_id: u32,
}

/// Every player waiting in `lfg_queue`, solo or in a queued group, for the population manager.
/// upstream: the queue reads of `RandomPlayerbotMgr::CheckLfgQueue` (`MANGOSBOT_ZERO`).
#[cfg(feature = "playerbots")]
pub(crate) fn lfg_queue_snapshot(
    lfg_queue: &lfg::LfgQueue,
    group_registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    instance_templates: &HashMap<u32, crate::entities::InstanceTemplate>,
) -> Vec<LfgQueueSnapshotRow> {
    let grave_map = |map_id: u32| instance_templates.get(&map_id).map_or(map_id, |t| t.parent);
    let mut rows: Vec<LfgQueueSnapshotRow> = lfg_queue
        .players()
        .filter_map(|queued| {
            let info = online.get(&queued.guid)?;
            Some(LfgQueueSnapshotRow {
                guid: queued.guid.raw(),
                alliance: info.alliance,
                is_bot: info.is_bot,
                area_id: queued.area_id,
                grouped: false,
                roles: queued.role_mask,
                time_in_lfg_ms: queued.time_in_lfg_ms,
                grave_map_id: grave_map(info.map_id),
            })
        })
        .collect();
    for queued in lfg_queue.groups() {
        let Some(group) = group_registry.group(queued.group_id) else {
            continue;
        };
        for member in &group.members {
            let Some(info) = online.get(&member.guid) else {
                continue;
            };
            rows.push(LfgQueueSnapshotRow {
                guid: member.guid.raw(),
                alliance: info.alliance,
                is_bot: info.is_bot,
                area_id: queued.area_id,
                grouped: true,
                roles: queued.available_roles,
                time_in_lfg_ms: 0,
                grave_map_id: grave_map(info.map_id),
            });
        }
    }
    rows
}

/// Loads the persisted parties/raids, reconstructing each [`groups::Group`] with its stored id so
/// a restart keeps groups intact (degenerate <2-member rows are dropped). upstream:
/// `GroupMgr::LoadGroups`.
pub(crate) async fn load_player_groups(pool: &PgPool) -> Vec<(u32, groups::Group)> {
    let group_rows = match sqlx::query!(
        "SELECT id, leader_guid, is_raid, loot_method, loot_threshold, master_looter \
         FROM vanilla.player_group ORDER BY id"
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(?err, "could not load persisted groups");
            return Vec::new();
        }
    };
    let member_rows = match sqlx::query!(
        "SELECT group_id, player_guid, player_name, subgroup, assistant \
         FROM vanilla.player_group_member"
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(?err, "could not load persisted group members");
            return Vec::new();
        }
    };
    let mut members_by_group: HashMap<i32, Vec<groups::Member>> = HashMap::new();
    for row in member_rows {
        members_by_group
            .entry(row.group_id)
            .or_default()
            .push(groups::Member {
                guid: ObjectGuid::from_raw(u64::from_ne_bytes(row.player_guid.to_ne_bytes())),
                name: row.player_name,
                subgroup: u8::try_from(row.subgroup).unwrap_or(0),
                assistant: row.assistant,
            });
    }
    let mut out = Vec::new();
    for row in group_rows {
        let members = members_by_group.remove(&row.id).unwrap_or_default();
        if members.len() < 2 {
            continue;
        }
        out.push((
            u32::try_from(row.id).unwrap_or(0),
            groups::Group {
                leader: ObjectGuid::from_raw(u64::from_ne_bytes(row.leader_guid.to_ne_bytes())),
                kind: if row.is_raid {
                    groups::GroupKind::Raid
                } else {
                    groups::GroupKind::Party
                },
                loot_method: groups::LootMethod::from_code(
                    u8::try_from(row.loot_method).unwrap_or(3),
                ),
                loot_threshold: u8::try_from(row.loot_threshold).unwrap_or(2),
                master_looter: ObjectGuid::from_raw(u64::from_ne_bytes(
                    row.master_looter.to_ne_bytes(),
                )),
                members,
            },
        ));
    }
    out
}

/// The class of every member of the persisted groups, keyed by character guid — the offline half
/// of the meeting-stone role calculation, which counts members who are not logged in by their
/// class. Logins keep the map current from then on.
/// upstream: `ObjectMgr::GetPlayerClassByGUID` (the character-cache lookup
/// `Group::CalculateLFGRoles` / `FillPremadeLFG` make for every member slot).
pub(crate) async fn load_group_member_classes(
    pool: &PgPool,
    registry: &groups::GroupRegistry,
) -> HashMap<ObjectGuid, u8> {
    let guids: Vec<i32> = registry
        .iter()
        .flat_map(|(_, group)| group.members.iter())
        .filter_map(|member| i32::try_from(member.guid.counter()).ok())
        .collect();
    if guids.is_empty() {
        return HashMap::new();
    }
    match sqlx::query_as::<_, (i32, i16)>(
        "SELECT guid, class FROM vanilla.character WHERE guid = ANY($1)",
    )
    .bind(&guids)
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|(guid, class)| {
                Some((
                    ObjectGuid::from_high_counter(
                        shared::HighGuid::Player,
                        u32::try_from(guid).ok()?,
                    ),
                    u8::try_from(class).ok()?,
                ))
            })
            .collect(),
        Err(err) => {
            tracing::error!(?err, "could not load the group members' classes");
            HashMap::new()
        }
    }
}

/// Every roster member of `group` as the meeting-stone role calculation judges them: an online
/// member by their class — or, under `LFG.Matchmaking`, by the talent tab they lean on — and an
/// offline one by the class `classes` remembers for them (`0`, filling nothing, when unknown).
/// upstream: classic/src/game/Groups/Group.cpp `Group::CalculateLFGRoles`.
fn queue_member_roles(
    group: &groups::Group,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    classes: &HashMap<ObjectGuid, u8>,
    matchmaking: bool,
) -> Vec<lfg::MemberRoles> {
    group
        .members
        .iter()
        .map(|member| match online.get(&member.guid) {
            Some(info) => {
                lfg::MemberRoles::of(info.class, matchmaking.then_some(info.lfg_talent_tab))
            }
            None => lfg::MemberRoles::of(classes.get(&member.guid).copied().unwrap_or(0), None),
        })
        .collect()
}

/// Every group persist still in flight, by group id — see [`settle_group_persist`].
pub(crate) type GroupPersists = HashMap<u32, tokio::task::JoinHandle<()>>;

/// The transient faction raids for all live battleground instances. The world actor owns this
/// alongside the persisted registry; membership in one never overwrites the other.
/// upstream: classic/src/game/BattleGround/BattleGround.h `BattleGround::m_bgRaids` and
/// classic/src/game/Entities/Player.h `Player::m_group` / `m_originalGroup`.
pub(crate) struct BattlegroundGroups {
    registry: groups::GroupRegistry,
    by_side: HashMap<(u32, bool), u32>,
}

impl Default for BattlegroundGroups {
    fn default() -> Self {
        Self {
            registry: groups::GroupRegistry::battleground(),
            by_side: HashMap::new(),
        }
    }
}

impl BattlegroundGroups {
    /// Adds or reattaches a participant to their instance's faction raid. A newly arriving leader
    /// of an original party/raid takes leadership of the battleground raid, matching CMaNGOS.
    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// `BattleGround::AddOrSetPlayerToCorrectBgGroup`.
    pub(crate) fn join(
        &mut self,
        instance_id: u32,
        alliance: bool,
        player: ObjectGuid,
        name: &str,
        original_leader: bool,
    ) -> u32 {
        let key = (instance_id, alliance);
        if let Some(group_id) = self.registry.group_id_of(player) {
            return group_id;
        }
        let group_id = if let Some(&group_id) = self.by_side.get(&key) {
            let _ = self
                .registry
                .add_to_group(group_id, player, name.to_owned());
            if original_leader
                && let Some(current) = self.registry.group(group_id).map(|group| group.leader)
            {
                let _ = self.registry.promote(current, player, |_| true);
            }
            group_id
        } else {
            let group_id = self
                .registry
                .create_battleground_raid(player, name.to_owned());
            self.by_side.insert(key, group_id);
            group_id
        };
        let _ = self.registry.take_dirty();
        group_id
    }

    /// Removes a participant for good. Logout does not call this; the member remains attached for
    /// the offline hold and is reattached on relog.
    /// upstream: `BattleGround::RemovePlayerAtLeave`'s `GetBgRaid(team)->RemoveMember` arm.
    pub(crate) fn leave(&mut self, player: ObjectGuid) -> Option<groups::LeaveOutcome> {
        let outcome = self.registry.leave(player, |_| false)?;
        if self.registry.group(outcome.group_id).is_none() {
            self.by_side.retain(|_, id| *id != outcome.group_id);
        }
        let _ = self.registry.take_dirty();
        Some(outcome)
    }

    pub(crate) fn contains(&self, player: ObjectGuid) -> bool {
        self.registry.group_id_of(player).is_some()
    }

    pub(crate) fn registry(&self) -> &groups::GroupRegistry {
        &self.registry
    }

    pub(crate) fn registry_mut(&mut self) -> &mut groups::GroupRegistry {
        &mut self.registry
    }

    /// Drops stale side keys after a client-driven leave/kick disbands a transient raid.
    pub(crate) fn reconcile(&mut self) {
        self.by_side
            .retain(|_, id| self.registry.group(*id).is_some());
        let _ = self.registry.take_dirty();
    }
}

/// Waits for `group_id`'s in-flight persist, if any, so its `player_group` row is committed.
///
/// `group_instance.group_id` is `REFERENCES vanilla.player_group (id)`, and [`persist_group`] writes
/// that row from a spawned task. A party that forms and zones straight into a dungeon could
/// therefore reach the instance bind before the row it points at exists: the FK rejects the insert,
/// the entry still succeeds, and the party silently splits across two copies of the same dungeon
/// because neither member's bind was recorded.
///
/// Upstream has no such window — `Group::Create` (`Group.cpp:123`) writes the `groups` row
/// synchronously before the group is usable at all, so `Group::BindToInstance` (:1458) always finds
/// it. This restores that ordering at the one point that needs it, rather than making the bind path
/// a second writer of a row `persist_group` already owns.
///
/// Cheap: the common case is an absent or already-finished handle.
pub(crate) async fn settle_group_persist(pending: &mut GroupPersists, group_id: u32) {
    if let Some(handle) = pending.remove(&group_id)
        && let Err(err) = handle.await
    {
        tracing::error!(?err, group_id, "a group persist task failed");
    }
}

/// Drops the handles of every persist that has already finished, so the map cannot grow without
/// bound on a server whose parties never enter an instance.
pub(crate) fn prune_group_persists(pending: &mut GroupPersists) {
    pending.retain(|_, handle| !handle.is_finished());
}

/// Persists a single group after a change: upserts it and replaces its member rows when it still
/// holds a party, or deletes it (cascade taking its members) when it dissolved or went degenerate.
///
/// Returns the spawned task's handle so the caller can track it — the instance-bind path has to
/// wait for the `player_group` row this writes. See [`settle_group_persist`].
///
/// upstream: `Group::SaveToDB` / `Group::RemoveFromDB`.
pub(crate) fn persist_group(
    pool: PgPool,
    registry: &groups::GroupRegistry,
    group_id: u32,
) -> tokio::task::JoinHandle<()> {
    let id = i32::try_from(group_id).unwrap_or(0);
    let snapshot = registry.group(group_id).filter(|g| g.len() >= 2).map(|g| {
        let members: Vec<(i64, String, i16, bool)> = g
            .members
            .iter()
            .map(|m| {
                (
                    i64::from_ne_bytes(m.guid.raw().to_ne_bytes()),
                    m.name.clone(),
                    i16::from(m.subgroup),
                    m.assistant,
                )
            })
            .collect();
        (
            i64::from_ne_bytes(g.leader.raw().to_ne_bytes()),
            g.kind == groups::GroupKind::Raid,
            i16::from(g.loot_method.code()),
            i16::from(g.loot_threshold),
            i64::from_ne_bytes(g.master_looter.raw().to_ne_bytes()),
            members,
        )
    });
    tokio::spawn(async move {
        // Whatever `player_group.leader_guid` holds right now, read before the upsert overwrites it.
        // A group's identity in `group_instance` is its id, so a leadership change is visible only
        // as this value changing; a group with no row yet reads `None`, which is `Group::Create`.
        let stored_leader: Option<i64> =
            sqlx::query_scalar("SELECT leader_guid FROM vanilla.player_group WHERE id = $1")
                .bind(id)
                .fetch_optional(&pool)
                .await
                .unwrap_or_else(|err| {
                    tracing::error!(?err, group_id, "could not read the stored group leader");
                    None
                })
                .flatten();
        let result = if let Some((leader, is_raid, loot_method, loot_threshold, master, members)) =
            snapshot
        {
            {
                // Forming a group, and changing its leader, both make the (incoming) leader's own
                // instance binds the GROUP's binds. upstream: `Player::ConvertInstancesToGroup`,
                // called from `Group::Create` (:123) and `Group::ChangeLeader` (:1082).
                if stored_leader != Some(leader) {
                    let leader_guid =
                        ObjectGuid::from_raw(u64::from_ne_bytes(leader.to_ne_bytes())).counter();
                    if let Err(err) =
                        crate::entities::adopt_leader_binds_into_group(&pool, group_id, leader_guid)
                            .await
                    {
                        tracing::error!(
                            ?err,
                            group_id,
                            "could not adopt the leader's instance binds into the group"
                        );
                    }
                }
                save_group(
                    &pool,
                    id,
                    leader,
                    is_raid,
                    loot_method,
                    loot_threshold,
                    master,
                    members,
                )
                .await
            }
        } else {
            {
                // A disbanding group resets the copies it held: every one that can still be reset
                // (nobody holds a permanent lock on it) is deleted outright, and a locked one keeps
                // its copy and loses only the group's rows — which the `player_group` FK cascade
                // takes with the group row below. Must run BEFORE that delete, or the group's binds
                // are already cascaded away and there is nothing to read the copy ids from.
                // upstream: `Group::Disband` (:605) → `ResetInstances(INSTANCE_RESET_GROUP_DISBAND)`.
                match crate::entities::reset_instances_on_group_disband(&pool, group_id).await {
                    Ok(0) => {}
                    Ok(reset) => {
                        tracing::info!(group_id, reset, "a disbanding group reset its instances");
                    }
                    Err(err) => tracing::error!(
                        ?err,
                        group_id,
                        "could not reset a disbanding group's instances"
                    ),
                }
                sqlx::query!("DELETE FROM vanilla.player_group WHERE id = $1", id)
                    .execute(&pool)
                    .await
                    .map(|_| ())
            }
        };
        if let Err(err) = result {
            tracing::error!(?err, group_id, "could not persist group");
        }
    })
}

/// Upserts a group row and rewrites its member rows in one transaction.
#[expect(clippy::too_many_arguments, reason = "a flat group row + its members")]
pub(crate) async fn save_group(
    pool: &PgPool,
    id: i32,
    leader: i64,
    is_raid: bool,
    loot_method: i16,
    loot_threshold: i16,
    master: i64,
    members: Vec<(i64, String, i16, bool)>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO vanilla.player_group \
             (id, leader_guid, is_raid, loot_method, loot_threshold, master_looter) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (id) DO UPDATE SET \
             leader_guid = $2, is_raid = $3, loot_method = $4, loot_threshold = $5, master_looter = $6",
        id,
        leader,
        is_raid,
        loot_method,
        loot_threshold,
        master,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM vanilla.player_group_member WHERE group_id = $1",
        id
    )
    .execute(&mut *tx)
    .await?;
    for (guid, name, subgroup, assistant) in members {
        sqlx::query!(
            "INSERT INTO vanilla.player_group_member \
                 (group_id, player_guid, player_name, subgroup, assistant) \
             VALUES ($1, $2, $3, $4, $5)",
            id,
            guid,
            name,
            subgroup,
            assistant,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The spell in each visible `UNIT_FIELD_AURA` slot of a unit holding `auras`; a passive holder
/// (`PASSIVE_SLOT`) has no visible slot and falls outside the array.
/// upstream: `GetUInt32Value(UNIT_FIELD_AURA + i)`
pub(crate) fn aura_slots_of(
    auras: &[crate::auras::ActiveAura],
) -> wire::server::party_stats::AuraSlots {
    let mut slots = wire::server::party_stats::AuraSlots::default();
    for aura in auras {
        if let Some(slot) = slots.0.get_mut(usize::from(aura.slot)) {
            *slot = aura.spell;
        }
    }
    slots
}

/// Snapshots a player's party-frame-relevant vitals, the spell in each of `auras`' visible
/// slots, and the `charm` it holds. upstream: `BuildPartyMemberStats`'s reads
/// (`GetUInt32Value(UNIT_FIELD_AURA + i)`, `GetCharm()`).
pub(crate) fn party_stats_of(
    player: &Player,
    auras: &[crate::auras::ActiveAura],
    charm: Option<Box<wire::server::party_stats::PartyCharmSnapshot>>,
) -> groups::PartyStats {
    /// `MEMBER_STATUS_*` (dead / ghost — online comes from [`groups::status::ONLINE`]).
    const DEAD: u8 = 0x04;
    const GHOST: u8 = 0x08;
    let slots = aura_slots_of(auras);
    let status = groups::status::ONLINE
        | if player.is_dead() { DEAD } else { 0 }
        | if player.is_ghost() { GHOST } else { 0 };
    // Vanilla power type follows class: warrior = rage, rogue = energy, everyone else mana.
    let power_type = match player.class {
        1 => 1, // POWER_RAGE
        4 => 3, // POWER_ENERGY
        _ => 0, // POWER_MANA
    };
    groups::PartyStats {
        status,
        health: u16::try_from(player.health).unwrap_or(u16::MAX),
        max_health: u16::try_from(player.max_health).unwrap_or(u16::MAX),
        power_type,
        power: u16::try_from(player.power).unwrap_or(u16::MAX),
        max_power: u16::try_from(player.max_power).unwrap_or(u16::MAX),
        level: u16::from(player.level),
        zone: u16::try_from(player.position.zone).unwrap_or(0),
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "vanilla truncates the frame position to u16, lossy by design"
        )]
        x: player.position.x as i32 as u16,
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "vanilla truncates the frame position to u16, lossy by design"
        )]
        y: player.position.y as i32 as u16,
        auras: slots,
        charm,
    }
}

/// Routes a whisper by character name: the receiver gets the whisper, the sender the inform
/// echo; misses get the not-found notice and cross-faction attempts the wrong-faction notice.
/// Drives a party/raid request against the world-scoped [`groups::GroupRegistry`] and sends the
/// roster/notice packets each outcome implies. Names are resolved against the live whisper
/// directory, so an invite reaches a member on any continent. upstream: the `GroupHandler` opcode
/// handlers + `Group::SendUpdate`.
// A flat one-arm-per-opcode dispatch table, not branching logic.
#[expect(clippy::too_many_lines)]
pub(crate) fn handle_group_request(
    registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    request: GroupRequest,
    config: &ServerConfig,
) {
    match request {
        GroupRequest::Invite { target_name } => {
            apply_invite(registry, online, player, &target_name, config);
        }
        GroupRequest::Accept => {
            let Some(me) = online.get(&player) else {
                return;
            };
            if let Some(group_id) = registry.accept(player, me.name.clone()) {
                send_group_list(registry, online, group_id);
                fan_group_rosters(registry, maps, group_id);
            }
        }
        GroupRequest::Decline => {
            let Some(me) = online.get(&player) else {
                return;
            };
            if let Some(inviter_guid) = registry.decline(player) {
                let (opcode, body) = group_wire::group_decline(&me.name);
                send_raw_to(online, inviter_guid, opcode, body);
            }
        }
        GroupRequest::Leave => {
            // Nobody quits their group from inside a battleground ("error message is not so
            // appropriated but no other option for classic"). upstream: `HandleGroupDisbandOpcode`.
            let grouped = registry.group_of(player).is_some();
            if !grouped && registry.pending_invite(player).is_none() {
                return;
            }
            if in_battleground(online, player) {
                party_reply(
                    online,
                    player,
                    groups::PartyOperation::Invite,
                    "",
                    groups::PartyResult::NotLeader,
                );
                return;
            }
            // Only a group member (the leader of a group still forming included — the port seats
            // them at the first invite) leaves; a plain invitee's leave does nothing.
            if !grouped {
                return;
            }
            // upstream: `SendPartyResult(PARTY_OP_LEAVE, player->GetName(), ERR_PARTY_RESULT_OK)`
            // ahead of `RemoveFromGroup` (and of the pending-creation `Disband`).
            let name = online
                .get(&player)
                .map(|me| me.name.clone())
                .unwrap_or_default();
            party_reply(
                online,
                player,
                groups::PartyOperation::Leave,
                &name,
                groups::PartyResult::Success,
            );
            // The leaver is mid-removal, so they no longer count as an online successor.
            if let Some(outcome) =
                registry.leave(player, |g| g != player && online.contains_key(&g))
            {
                apply_removal(registry, online, maps, &outcome, Removal::Left);
            }
        }
        GroupRequest::Kick { target } => {
            // upstream: `HandleGroupUninviteGuidOpcode` — "can't uninvite yourself" is dropped
            // before anything is answered.
            if target == player {
                return;
            }
            apply_kick(registry, online, maps, player, target, "");
        }
        GroupRequest::KickByName { name } => {
            // upstream: `HandleGroupUninviteOpcode` — the same self-check, by name.
            if online
                .get(&player)
                .is_some_and(|me| me.name.eq_ignore_ascii_case(&name))
            {
                return;
            }
            match registry.member_named(player, &name) {
                Some(target) => apply_kick(registry, online, maps, player, target, &name),
                // No such member: the permission answers still come first, then an outstanding
                // offer to that name is withdrawn. upstream: `grp->GetInvited(membername)` →
                // `plr->UninviteFromGroup()`.
                None => match uninvite_permission(registry, online, player) {
                    Err(refusal) => {
                        party_reply(online, player, groups::PartyOperation::Leave, "", refusal);
                    }
                    Ok(())
                        if online.iter().any(|(&guid, entry)| {
                            entry.name.eq_ignore_ascii_case(&name)
                                && registry.withdraw_invite(player, guid)
                        }) => {}
                    Ok(()) => party_reply(
                        online,
                        player,
                        groups::PartyOperation::Leave,
                        &name,
                        groups::PartyResult::TargetNotInGroup,
                    ),
                },
            }
        }
        GroupRequest::ConvertToRaid => {
            // A leader standing INSIDE a battleground cannot convert their party to a raid —
            // upstream's second reject, ahead of the leader/member-count one. It reads
            // `_player->InBattleGround()` (`m_bgData.bgInstanceID != 0`), the player's own
            // placement, not the group's kind: `GroupRegistry` stays deliberately BG-unaware, so
            // the gate lives here where the online directory knows where the requester is
            // standing. upstream: classic/src/game/Groups/GroupHandler.cpp
            // `WorldSession::HandleGroupRaidConvertOpcode` (`if (_player->InBattleGround()) return;`)
            if online.get(&player).is_some_and(|me| {
                me.instance_id != 0 && bg::BattlegroundType::from_map_id(me.map_id).is_some()
            }) {
                return;
            }
            // upstream: `SendPartyResult(PARTY_OP_INVITE, "", ERR_PARTY_RESULT_OK)` ahead of
            // `ConvertToRaid`, once every refusal has passed.
            if registry
                .group_of(player)
                .is_some_and(|g| g.leader == player && g.len() >= 2)
            {
                party_reply(
                    online,
                    player,
                    groups::PartyOperation::Invite,
                    "",
                    groups::PartyResult::Success,
                );
            }
            if let Some(group_id) = registry.convert_to_raid(player) {
                send_group_list(registry, online, group_id);
                // The maps hold a per-task copy of each member's `GroupLootCfg` (carrying
                // `is_raid`); without re-fanning it, the map's view stays a party even after the
                // registry flips to raid — so raid-gated logic (raid-instance entry, loot/XP
                // rules) keeps refusing. Both sibling arms fan for the same reason.
                fan_group_rosters(registry, maps, group_id);
            }
        }
        GroupRequest::SetLootMethod {
            method,
            master,
            threshold,
        } => {
            // Both fields ride the wire as `uint32` and are narrowed here, where an id neither
            // set names can be shrugged off — `Group::SendUpdate` writes them back as `uint8`s.
            if let Some(group_id) = registry.set_loot_method(
                player,
                groups::LootMethod::from_code(u8::try_from(method).unwrap_or(u8::MAX)),
                master,
                u8::try_from(threshold).unwrap_or(u8::MAX),
            ) {
                send_group_list(registry, online, group_id);
                // The maps need the new method/threshold to run (or stop running) loot rolls.
                fan_group_rosters(registry, maps, group_id);
            }
        }
        GroupRequest::Chat {
            kind,
            language,
            message,
        } => fan_group_chat(
            registry, online, maps, config, player, kind, language, &message,
        ),
        GroupRequest::SetLeader { target } => apply_promotion(registry, online, player, target),
        GroupRequest::ChangeSubgroup { name, subgroup } => {
            if let Some(target) = registry.member_named(player, &name)
                && let Some(group_id) = registry.set_member_subgroup(player, target, subgroup)
            {
                send_group_list(registry, online, group_id);
            }
        }
        GroupRequest::ReadyCheck { answer } => {
            fan_ready_check(registry, online, player, answer);
            #[cfg(feature = "playerbots")]
            forward_ready_answer_to_bot_leader(registry, online, maps, player, answer);
            #[cfg(feature = "playerbots")]
            forward_ready_prompt_to_bot_members(registry, online, maps, player, answer);
        }
        GroupRequest::RaidTarget { index, target } => {
            fan_raid_target(registry, online, maps, player, index, target, false);
        }
        GroupRequest::ServerRaidTarget { index, target } => {
            if index != group_wire::RAID_TARGET_REQUEST_ICONS {
                fan_raid_target(registry, online, maps, player, index, target, true);
            }
        }
        GroupRequest::SetAssistant { target, assistant } => {
            if let Some(group_id) = registry.set_assistant(player, target, assistant) {
                send_group_list(registry, online, group_id);
            }
        }
        GroupRequest::SwapSubgroup { name1, name2 } => {
            if let Some(group_id) = registry.swap_member_subgroups(player, &name1, &name2) {
                send_group_list(registry, online, group_id);
            }
        }
        GroupRequest::RandomRoll { minimum, maximum } => {
            fan_random_roll(registry, online, player, minimum, maximum);
        }
        GroupRequest::MinimapPing { x, y } => fan_minimap_ping(registry, online, player, x, y),
    }
}

/// Broadcasts a `/roll` result to the player's group (or back to the player when ungrouped).
/// upstream: `WorldSession::HandleRandomRollOpcode`.
pub(crate) fn fan_random_roll(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    minimum: u32,
    maximum: u32,
) {
    // The client caps the range at 10000; reject the impossible/oversized roll like the C++.
    if minimum > maximum || maximum > 10000 {
        return;
    }
    let actual_roll = rand::rng().random_range(minimum..=maximum);
    let (opcode, body) = group_wire::random_roll(minimum, maximum, actual_roll, player.raw());
    let recipients: Vec<ObjectGuid> = match registry.group_of(player) {
        Some(group) => group.members.iter().map(|m| m.guid).collect(),
        None => vec![player],
    };
    for member in recipients {
        send_raw_to(online, member, opcode, body.clone());
    }
}

/// Relays a minimap ping to the rest of the player's group (the sender is excluded).
/// upstream: `WorldSession::HandleMinimapPingOpcode`.
pub(crate) fn fan_minimap_ping(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    x: f32,
    y: f32,
) {
    let Some(group) = registry.group_of(player) else {
        return;
    };
    let (opcode, body) = group_wire::minimap_ping(player.raw(), x, y);
    let recipients: Vec<ObjectGuid> = group
        .members
        .iter()
        .map(|m| m.guid)
        .filter(|&guid| guid != player)
        .collect();
    for member in recipients {
        send_raw_to(online, member, opcode, body.clone());
    }
}

/// Fans a raid ready-check: a leader's start (`answer` = `None`) prompts everyone, while a
/// member's response carries their guid and state to the LEADER alone — the two branches have
/// different recipient sets upstream, not just different bodies. upstream:
/// `WorldSession::HandleRaidReadyCheckOpcode`.
pub(crate) fn fan_ready_check(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    answer: Option<u8>,
) {
    let Some(group) = registry.group_of(player) else {
        return;
    };
    // Starting a ready check (no answer) is a leader/assistant action; answering it is open to all.
    // upstream: HandleRaidReadyCheckOpcode's `IsLeader || IsAssistant` gate on the request branch.
    if answer.is_none() && !registry.is_leader_or_assistant(player) {
        return;
    }
    // An ANSWER is a private report to the leader — upstream's answer branch is a single
    // `gleader->GetSession()->SendPacket(data)` (silently dropped when the leader is offline,
    // as its `if (Player* gleader = …)` does), and only the START branch broadcasts.
    // upstream: HandleRaidReadyCheckOpcode's two branches — `BroadcastPacket(data, true, -1)`
    // versus the lone leader send.
    if let Some(state) = answer {
        let leader = group.leader;
        let (opcode, body) = group_wire::ready_check_answer(player.raw(), state);
        send_raw_to(online, leader, opcode, body);
        return;
    }
    let (opcode, body) = group_wire::ready_check_prompt();
    let recipients: Vec<ObjectGuid> = group.members.iter().map(|m| m.guid).collect();
    for member in recipients {
        send_raw_to(online, member, opcode, body.clone());
    }
}

/// A ready check a leader (or assistant) starts reaches every bot member's map task: a bot has no
/// session, so the `MSG_RAID_READY_CHECK` prompt `fan_ready_check` sends is dropped for it, and the
/// bot could never answer. upstream: `WorldPacketHandlerStrategy`'s "ready check" packet trigger.
#[cfg(feature = "playerbots")]
fn forward_ready_prompt_to_bot_members(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    answer: Option<u8>,
) {
    // Only the start, and only one the server lets through (`fan_ready_check`'s gate).
    if answer.is_some() || !registry.is_leader_or_assistant(player) {
        return;
    }
    let Some(group) = registry.group_of(player) else {
        return;
    };
    for member in group.members.iter().map(|m| m.guid) {
        if member == player {
            continue;
        }
        if let Some(p) = online.get(&member)
            && p.is_bot
            && let Some(handle) = maps.get(&(p.map_id, p.instance_id))
        {
            handle.deliver_bot_ready_prompt(member, player);
        }
    }
}

/// A ready-check answer whose leader is a bot reaches that bot's map task: a bot has no session,
/// so the leader's private copy (`fan_ready_check`) is dropped, and the bot coordinator pacing the
/// group's pulls needs to know who said ready (design D14: pull only once the humans are ready).
#[cfg(feature = "playerbots")]
fn forward_ready_answer_to_bot_leader(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    answer: Option<u8>,
) {
    let Some(state) = answer else {
        return;
    };
    let Some(group) = registry.group_of(player) else {
        return;
    };
    let leader = group.leader;
    if let Some(p) = online.get(&leader)
        && p.is_bot
        && let Some(handle) = maps.get(&(p.map_id, p.instance_id))
    {
        handle.deliver_bot_ready_check(leader, player, state != 0);
    }
}

/// Fans a raid-target marker change to the group (or replies with the full set on a query).
/// upstream: `WorldSession::HandleRaidTargetUpdateOpcode`.
pub(crate) fn fan_raid_target(
    registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    index: u8,
    target: ObjectGuid,
    server_side: bool,
) {
    // 0xFF asks for the whole set; the rest set or clear one slot.
    if index == group_wire::RAID_TARGET_REQUEST_ICONS {
        if let Some((_, markers)) = registry.markers(player) {
            // The reply names only the SET slots — `SendTargetIconList` skips the empty ones — so
            // this is a variable-length list, not a fixed eight rows. See `wire::server::group`.
            let raw: [u64; group_wire::TARGET_ICON_COUNT] =
                std::array::from_fn(|i| markers.get(i).copied().unwrap_or_default().raw());
            let (opcode, body) = group_wire::raid_target_list(&raw);
            send_raw_to(online, player, opcode, body);
        }
        return;
    }
    // Placing or clearing a marker is a leader/assistant action; the 0xFF query above is open to all.
    // upstream: HandleRaidTargetUpdateOpcode's `IsLeader || IsAssistant` gate on the set branch.
    // A server-side mark (a playerbot's `Group::SetTargetIcon`) sits beneath that gate.
    if !server_side && !registry.is_leader_or_assistant(player) {
        return;
    }
    let Some((group_id, cleared)) = registry.set_marker(player, index, target) else {
        return;
    };
    let Some(group) = registry.group(group_id) else {
        return;
    };
    // De-dup broadcasts first: each slot the unit was cleared from is announced with a null guid,
    // mirroring the recursive `SetTargetIcon(i, ObjectGuid())` clears. Then the new mark itself.
    let recipients: Vec<ObjectGuid> = group.members.iter().map(|m| m.guid).collect();
    let updates = cleared
        .into_iter()
        .map(|slot| (slot, ObjectGuid::default()))
        .chain(std::iter::once((index, target)));
    for (slot, guid) in updates {
        let (opcode, body) = group_wire::raid_target_set(slot, guid.raw());
        for &member in &recipients {
            send_raw_to(online, member, opcode, body.clone());
        }
    }
    // Push the group's full marker set to the maps so in-map bots can read it.
    if let Some((group_id, markers)) = registry.markers(player) {
        for map in maps.values() {
            map.set_raid_markers(group_id, markers);
        }
    }
}

/// Offers the named (online) character a place in `player`'s party, sending them `SMSG_GROUP_INVITE`,
/// and answers the inviter with the `SMSG_PARTY_COMMAND_RESULT` their client turns into the "you have
/// invited X" / "X is already in a group" line. upstream: `WorldSession::HandleGroupInviteOpcode`.
pub(crate) fn apply_invite(
    registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    target_name: &str,
    config: &ServerConfig,
) {
    let Some(inviter) = online.get(&player) else {
        return;
    };
    // Every branch answers the inviter with a PARTY_OP_INVITE result, exactly as upstream's
    // `SendPartyResult` does. `member` carries the target name except on the leaderless/full rejects,
    // which upstream sends with an empty name.
    let reply = |member: &str, result: groups::PartyResult| {
        let (opcode, body) = group_wire::party_command_result(
            groups::PartyOperation::Invite.as_u32(),
            member,
            result.as_u32(),
        );
        let _ = inviter.session.send(Outgoing::Packet { opcode, body });
    };

    // Unknown character, or the inviter naming themselves → bad name. upstream: the
    // `!recipient || recipient == initiator` reject.
    let Some((&target_guid, target)) = online
        .iter()
        .find(|(guid, p)| **guid != player && p.name.eq_ignore_ascii_case(target_name))
    else {
        reply(target_name, groups::PartyResult::BadPlayerName);
        return;
    };
    // Cross-faction grouping is blocked unless `AllowTwoSide.Interaction.Group` is set or the inviter
    // is in GM mode (`.gm on`, the session toggle — not merely a GM account). upstream:
    // `WorldSession::HandleGroupInviteOpcode`'s
    // `!IsGameMaster() && !ALLOW_TWO_SIDE_INTERACTION_GROUP && initiator->GetTeam() != recipient->GetTeam()`.
    let cross_faction_blocked = !config.allow_two_side.interaction_group && !inviter.gm_mode;
    if cross_faction_blocked && target.alliance != inviter.alliance {
        reply(target_name, groups::PartyResult::PlayerWrongFaction);
        return;
    }
    // Two players standing in DIFFERENT copies of the SAME map cannot group — the group would try
    // to bind both to one instance. Only a mismatching instance id on the same map rejects: an
    // open-world player (instance 0) on either side, or two different maps, still invites.
    // upstream: `HandleGroupInviteOpcode` — `initiator->GetInstanceId() != 0 &&
    // recipient->GetInstanceId() != 0 && initiator->GetInstanceId() != recipient->GetInstanceId()
    // && initiator->GetMapId() == recipient->GetMapId()` → `ERR_ALREADY_IN_GROUP_S` (upstream's own
    // comment: "error message is not so appropriated but no other option for classic").
    if inviter.instance_id != 0
        && target.instance_id != 0
        && inviter.instance_id != target.instance_id
        && inviter.map_id == target.map_id
    {
        reply(target_name, groups::PartyResult::AlreadyInGroup);
        return;
    }
    // The target has ignored the inviter. upstream: the `HasIgnore` → `ERR_IGNORING_YOU_S`.
    if target.ignores.contains(&player) {
        reply(target_name, groups::PartyResult::IgnoringYou);
        return;
    }
    // The target already belongs to a group — checked ahead of the leader gate, as upstream does.
    // upstream: the recipient `GetGroup()` → `ERR_ALREADY_IN_GROUP_S`.
    if registry.group_id_of(target_guid).is_some() {
        reply(target_name, groups::PartyResult::AlreadyInGroup);
        return;
    }
    // From an existing group only the leader or an assistant may pull in new members.
    // upstream: the `IsLeader || IsAssistant` else `ERR_NOT_LEADER` gate (sent with an empty name).
    if registry.group_of(player).is_some() && !registry.is_leader_or_assistant(player) {
        reply("", groups::PartyResult::NotLeader);
        return;
    }
    let inviter_name = inviter.name.clone();
    match registry.invite(player, inviter_name, target_guid) {
        groups::InviteOutcome::Invited { .. } => {
            let (opcode, body) = group_wire::group_invite(&inviter.name);
            let _ = target.session.send(Outgoing::Packet { opcode, body });
            reply(target_name, groups::PartyResult::Success);
        }
        // The target is already grouped or holds another pending offer. upstream: `ERR_ALREADY_IN_GROUP_S`.
        groups::InviteOutcome::AlreadyInGroup | groups::InviteOutcome::AlreadyPending => {
            reply(target_name, groups::PartyResult::AlreadyInGroup);
        }
        // The inviter's group is full. upstream: `ERR_GROUP_FULL` (sent with an empty name).
        groups::InviteOutcome::Full => reply("", groups::PartyResult::GroupFull),
    }
}

/// Promotes `target` to lead `player`'s group (if `player` may), announces the new leader to every
/// member, and refreshes the roster. upstream: `Group::ChangeLeader` + `SendUpdate`.
pub(crate) fn apply_promotion(
    registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    target: ObjectGuid,
) {
    let Some(group_id) = registry.promote(player, target, |g| online.contains_key(&g)) else {
        return;
    };
    if let Some(group) = registry.group(group_id) {
        let name = group
            .member(target)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let recipients: Vec<ObjectGuid> = group.members.iter().map(|m| m.guid).collect();
        let (opcode, body) = group_wire::group_set_leader(&name);
        for member in recipients {
            send_raw_to(online, member, opcode, body.clone());
        }
    }
    send_group_list(registry, online, group_id);
}

/// Fans a party/raid chat line to every online member of the speaker's group (the speaker's own
/// client echoes it too). upstream: `WorldSession::HandleMessagechatOpcode` (`CHAT_MSG_PARTY`/`_RAID`).
#[expect(
    clippy::too_many_arguments,
    reason = "the world-registry chat fan-out: its inputs are the registry, the directory, the map \
              table, the config and the line itself — none is derivable from the others"
)]
pub(crate) fn fan_group_chat(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    // Used (under `playerbots`) to route a party/raid line addressed to a bot member onto its map.
    #[cfg_attr(not(feature = "playerbots"), expect(unused_variables))] maps: &HashMap<
        (u32, u32),
        MapHandle,
    >,
    config: &ServerConfig,
    player: ObjectGuid,
    kind: GroupChatKind,
    language: u32,
    message: &str,
) {
    let Some(group) = registry.group_of(player) else {
        return;
    };
    // Raid-leader and battleground-leader lines are the leader's alone; raid and raid-leader
    // lines need a raid group (the original one — a battleground raid never reaches here for
    // them, see `GroupChatKind::uses_battleground_group`).
    // upstream: `HandleMessagechatOpcode` `CHAT_MSG_RAID` (`!group->IsRaidGroup()`),
    // `CHAT_MSG_RAID_LEADER` (`|| !group->IsLeader(..)`), `CHAT_MSG_BATTLEGROUND_LEADER`
    if matches!(
        kind,
        GroupChatKind::BattlegroundLeader | GroupChatKind::RaidLeader
    ) && group.leader != player
    {
        return;
    }
    if matches!(kind, GroupChatKind::Raid | GroupChatKind::RaidLeader)
        && group.kind != groups::GroupKind::Raid
    {
        return;
    }
    // A raid warning is not ordinary group chat: in a raid only the leader or an assistant may send
    // one, and in a plain party `Chat.RestrictedRaidWarnings` decides whether anyone may. Refused
    // silently, as upstream returns without answering.
    // upstream: the `CHAT_MSG_RAID_WARNING` case of `WorldSession::HandleMessagechatOpcode` (:512-529)
    if kind == GroupChatKind::RaidWarning {
        if group.kind == groups::GroupKind::Raid {
            let privileged = group.leader == player
                || group
                    .members
                    .iter()
                    .any(|member| member.guid == player && member.assistant);
            if !privileged {
                return;
            }
        } else if config.chat.restricted_raid_warnings {
            return;
        }
    }
    // Only a real player's party/raid line is treated as a possible bot command — a bot's own line
    // is never routed back to other bots (no bot-commands-bot loop). The sender's GM tier is an
    // operator override on the per-bot trust check. upstream: `PlayerbotAI::HandleCommand` only runs
    // for messages from a real `Player`.
    #[cfg(feature = "playerbots")]
    let (sender_is_real, sender_is_gm) = online
        .get(&player)
        .map_or((false, false), |s| (!s.is_bot, s.is_gm()));
    // `0x02` = `CHAT_MSG_PARTY`, `0x03` = `CHAT_MSG_RAID` — the channel a bot reply goes back on.
    #[cfg(feature = "playerbots")]
    let chat_channel: u32 = if kind.is_raid() { 0x03 } else { 0x02 };
    // upstream: Player::Say-style GetChatTag() stamp on the speaker's party/raid line.
    let tag = online
        .get(&player)
        .map_or(chat_wire::CHAT_TAG_NONE, online_chat_tag);
    // The language is the `uint32` the reference writes. It used to be clamped through the typed
    // `Language` enum and then handed on to the bot path as `language.as_int()` — so a
    // `LANG_ADDON` line reached a HUMAN member as a visible universal one while a bot member saw
    // it as addon traffic. The two audiences disagreed about the same line.
    let chat_type = kind.chat_type();
    let speaker = chat_wire::ChatSpeaker::from_unit(chat_type, player);
    // Party chat reaches only the speaker's own subgroup (in a plain party everyone is in
    // subgroup 0, so it is the whole party); every other kind goes to the whole group.
    // upstream: ChatHandler.cpp `CHAT_MSG_PARTY` — `group->BroadcastPacket(data, false,
    // group->GetMemberGroup(guid))`; Group.cpp `Group::BroadcastPacket` (`itr->getSubGroup() == group`)
    let subgroup = if kind == GroupChatKind::Party {
        group.member(player).map(|m| m.subgroup)
    } else {
        None
    };
    for member in &group.members {
        if subgroup.is_some_and(|sub| member.subgroup != sub) {
            continue;
        }
        if let Some(p) = online.get(&member.guid) {
            // A bot member has no client: route the line to its map task as a possible command
            // (parsed + trust-checked there; non-commands are dropped) instead of a session send.
            #[cfg(feature = "playerbots")]
            if p.is_bot {
                if sender_is_real && let Some(handle) = maps.get(&(p.map_id, p.instance_id)) {
                    handle.deliver_bot_chat(
                        member.guid,
                        player,
                        sender_is_gm,
                        // The wire language — `LANG_ADDON` (0xFFFFFFFF) for `SendAddonMessage("BOT",…)`
                        // party/raid traffic — so the bot routes its reply back on the addon channel.
                        (chat_channel, language),
                        message.to_owned(),
                        None,
                    );
                }
                continue;
            }
            let (opcode, body) = speaker.line(language, message, tag);
            let _ = p.session.send(Outgoing::Packet { opcode, body });
        }
    }
}

/// [`handle_group_request`] on the player-group registry, keeping the meeting-stone queue in step
/// with the roster change it makes.
///
/// upstream: the `IsInLFG()` arms of classic/src/game/Groups/Group.cpp `Group::AddMember`,
/// `Group::RemoveMember` and `Group::Disband`.
#[expect(
    clippy::too_many_arguments,
    reason = "the group request's world state: registry, queue, directory, maps, the class cache \
              the queue's role calculation reads, and the request itself"
)]
pub(crate) fn handle_group_request_with_lfg(
    registry: &mut groups::GroupRegistry,
    lfg_queue: &mut lfg::LfgQueue,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    classes: &HashMap<ObjectGuid, u8>,
    player: ObjectGuid,
    request: GroupRequest,
    config: &ServerConfig,
) {
    // Only a join, a leave or a kick changes a roster.
    let group_id = match &request {
        GroupRequest::Accept => registry.pending_invite(player),
        GroupRequest::Leave | GroupRequest::Kick { .. } | GroupRequest::KickByName { .. } => {
            registry.group_id_of(player)
        }
        _ => None,
    };
    let kicked = matches!(
        request,
        GroupRequest::Kick { .. } | GroupRequest::KickByName { .. }
    );
    let before = group_id.and_then(|id| {
        registry.group(id).map(|group| {
            (
                id,
                group.leader,
                group.members.iter().map(|m| m.guid).collect::<Vec<_>>(),
            )
        })
    });
    handle_group_request(registry, online, maps, player, request, config);
    if let Some((group_id, leader, members)) = before {
        sync_lfg_roster(
            lfg_queue,
            registry,
            online,
            maps,
            (classes, config.lfg.matchmaking),
            group_id,
            leader,
            &members,
            kicked,
        );
    }
}

/// Brings the meeting-stone queue in line with one roster change of `group_id`, whose leader and
/// members before the change were `leader_before` / `members_before`.
///
/// upstream: classic/src/game/Groups/Group.cpp — `AddMember` (a joiner leaves their own solo queue;
/// `sLFGMgr.UpdateGroup(this, true)`), `RemoveMember` (the `GROUP_KICK` / `GROUP_LEAVE` /
/// `leaderChanged` arms, else `UpdateGroup(this, false)`), and `Disband`.
#[expect(
    clippy::too_many_arguments,
    reason = "the queue, the registry, the directory, the maps, and the before-snapshot"
)]
fn sync_lfg_roster(
    lfg_queue: &mut lfg::LfgQueue,
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    roles: (&HashMap<ObjectGuid, u8>, bool),
    group_id: u32,
    leader_before: ObjectGuid,
    members_before: &[ObjectGuid],
    kicked: bool,
) {
    let area = lfg_queue.group_area(group_id);
    let after = registry.group(group_id);
    let members_after: Vec<ObjectGuid> = after
        .map(|group| group.members.iter().map(|m| m.guid).collect())
        .unwrap_or_default();
    let broadcast = |packet: (wire::ServerOpcode, Vec<u8>)| {
        for &member in &members_after {
            send_packet_to(online, member, packet.clone());
        }
    };

    // A member joined (an accepted invite).
    let joined: Vec<ObjectGuid> = members_after
        .iter()
        .copied()
        .filter(|guid| !members_before.contains(guid))
        .collect();
    if !joined.is_empty() {
        for &joiner in &joined {
            // A joiner queued on their own leaves that queue, told so unless they were queued for
            // the party's own area. upstream: `AddMember`'s `RemovePlayerFromQueue(guid,
            // notifyPlayer ? PLAYER_CLIENT_LEAVE : PLAYER_SYSTEM_LEAVE)`.
            if let Some(player_area) = lfg_queue.player_area(joiner) {
                lfg_queue.remove_player(joiner);
                if area != Some(player_area) {
                    send_packet_to(
                        online,
                        joiner,
                        lfg_wire::setqueue(0, lfg_wire::STATUS_LEAVE_QUEUE),
                    );
                }
            }
        }
        if area.is_some() {
            update_queued_group(lfg_queue, registry, online, roles, group_id);
        }
        return;
    }

    let Some(area) = area else {
        return; // not queued: nothing to keep in step
    };
    let Some(group) = after else {
        // The group dissolved: it leaves the queue and every former member's UI is reset.
        // upstream: `Group::Disband` — `SendMeetingstoneSetqueue(0, NONE)` + `RemoveGroupFromQueue`.
        lfg_queue.remove_group(group_id);
        for &member in members_before {
            if registry.group_of(member).is_none() {
                send_packet_to(online, member, lfg_wire::setqueue(0, lfg_wire::STATUS_NONE));
            }
        }
        return;
    };
    let Some(&removed) = members_before
        .iter()
        .find(|guid| !members_after.contains(guid))
    else {
        return;
    };
    let leader_changed = group.leader != leader_before;
    let mut left_queue = false;
    if kicked {
        // The party is told, leaves the queue, and the kicked member is queued on their own.
        broadcast(lfg_wire::setqueue(0, lfg_wire::STATUS_PARTY_MEMBER_REMOVED));
        remove_queued_group(lfg_queue, online, &members_after, group_id);
        left_queue = true;
        if let Some(info) = online.get(&removed) {
            send_packet_to(
                online,
                removed,
                lfg_wire::setqueue(area, lfg_wire::STATUS_LOOKING_FOR_NEW_PARTY),
            );
            // Queued through their own map, which knows their talents for the role match.
            // upstream: `sLFGMgr.AddToQueue(player, m_LFGAreaId)`.
            if let Some(handle) = maps.get(&(info.map_id, info.instance_id)) {
                handle.lfg_requeue(removed, area);
            }
        }
    } else {
        // upstream: `if (method == GROUP_LEAVE && IsInLFG())`.
        send_packet_to(
            online,
            removed,
            lfg_wire::setqueue(0, lfg_wire::STATUS_NONE),
        );
        if !leader_changed {
            broadcast(lfg_wire::setqueue(
                area,
                lfg_wire::STATUS_PARTY_MEMBER_LEFT_LFG,
            ));
        }
    }
    if leader_changed {
        // A new leader did not queue this party. upstream: `if (leaderChanged)
        // RemoveGroupFromQueue(groupId)`.
        remove_queued_group(lfg_queue, online, &members_after, group_id);
        left_queue = true;
    }
    if !left_queue {
        update_queued_group(lfg_queue, registry, online, roles, group_id);
    }
}

/// Takes `group_id` out of the queue as a client leave, telling its members. A group already out
/// of the queue is told nothing. upstream: `LFGQueue::RemoveGroupFromQueue(groupId,
/// GROUP_CLIENT_LEAVE)`.
fn remove_queued_group(
    lfg_queue: &mut lfg::LfgQueue,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    members: &[ObjectGuid],
    group_id: u32,
) {
    if lfg_queue.remove_group(group_id) {
        for &member in members {
            send_packet_to(
                online,
                member,
                lfg_wire::setqueue(0, lfg_wire::STATUS_LEAVE_QUEUE),
            );
        }
    }
}

/// Re-reads a queued group's roles and size from its roster; a group that reached five leaves the
/// queue complete. upstream: `LFGMgr::UpdateGroup` → `LFGQueue::UpdateGroup`, and
/// `RemoveGroupFromQueue(groupId, GROUP_SYSTEM_LEAVE)` at five.
fn update_queued_group(
    lfg_queue: &mut lfg::LfgQueue,
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    (classes, matchmaking): (&HashMap<ObjectGuid, u8>, bool),
    group_id: u32,
) {
    let Some(group) = registry.group(group_id) else {
        return;
    };
    let members = queue_member_roles(group, online, classes, matchmaking);
    let (available_roles, dps_count) = lfg::calculate_group_roles(&members);
    let player_count = u32::try_from(group.members.len()).unwrap_or(u32::MAX);
    if lfg_queue.update_group(group_id, available_roles, dps_count, player_count) {
        for member in &group.members {
            send_packet_to(online, member.guid, lfg_wire::complete());
            send_packet_to(
                online,
                member.guid,
                lfg_wire::setqueue(0, lfg_wire::STATUS_NONE),
            );
        }
    }
}

/// Whether `player` stands inside a live battleground instance. upstream: `Player::InBattleGround`
/// (`m_bgData.bgInstanceID != 0`), which no one outside a battleground instance carries.
fn in_battleground(online: &HashMap<ObjectGuid, OnlinePlayer>, player: ObjectGuid) -> bool {
    online.get(&player).is_some_and(|me| {
        me.instance_id != 0 && bg::BattlegroundType::from_map_id(me.map_id).is_some()
    })
}

/// Sends `player` one `SMSG_PARTY_COMMAND_RESULT`. upstream: `WorldSession::SendPartyResult`.
fn party_reply(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    operation: groups::PartyOperation,
    member: &str,
    result: groups::PartyResult,
) {
    let (opcode, body) =
        group_wire::party_command_result(operation.as_u32(), member, result.as_u32());
    send_raw_to(online, player, opcode, body);
}

/// `Player::CanUninviteFromGroup` in full: a group, the lead or an assistant's bit, and not standing
/// in a battleground.
fn uninvite_permission(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
) -> Result<(), groups::PartyResult> {
    registry.uninvite_permission(player)?;
    if in_battleground(online, player) {
        return Err(groups::PartyResult::NotInGroup);
    }
    Ok(())
}

/// The uninvite opcodes' common tail: the permission gate, then the registry's leader and
/// membership checks, each refusal answered under `PARTY_OP_LEAVE`. `name` is what a
/// target-not-in-group answer names (empty for the guid opcode).
/// upstream: `HandleGroupUninviteGuidOpcode` / `HandleGroupUninviteOpcode`.
fn apply_kick(
    registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    player: ObjectGuid,
    target: ObjectGuid,
    name: &str,
) {
    let refusal = match uninvite_permission(registry, online, player) {
        Err(refusal) => refusal,
        Ok(()) => match registry.kick(player, target, |g| g != target && online.contains_key(&g)) {
            Ok(outcome) => {
                apply_removal(registry, online, maps, &outcome, Removal::Kicked);
                return;
            }
            // Not a member, but holding an outstanding offer: withdraw it, unanswered.
            // upstream: `if (Player* plr = grp->GetInvited(guid)) { plr->UninviteFromGroup(); }`.
            Err(groups::PartyResult::TargetNotInGroup)
                if registry.withdraw_invite(player, target) =>
            {
                return;
            }
            Err(refusal) => refusal,
        },
    };
    let member = if refusal == groups::PartyResult::TargetNotInGroup {
        name
    } else {
        ""
    };
    party_reply(
        online,
        player,
        groups::PartyOperation::Leave,
        member,
        refusal,
    );
}

/// How a member left their group, which decides what their own client is told.
///
/// upstream: classic/src/game/Groups/Group.h:154 — `RemoveMember`'s `method` argument
/// (`0 = GROUP_LEAVE`, `1 = GROUP_KICK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removal {
    /// The member left on their own (`GROUP_LEAVE`).
    Left,
    /// The leader or an assistant removed them (`GROUP_KICK`) — they get `SMSG_GROUP_UNINVITE`.
    Kicked,
}

/// Sends the packets a member removal (leave or kick) implies: the departed player's client clears
/// its frame, and the rest either learn the party dissolved or get a fresh roster. Also keeps the
/// maps' party rosters in step (the departed player — and on a disband, the survivor — go solo).
pub(crate) fn apply_removal(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    outcome: &groups::LeaveOutcome,
    removal: Removal,
) {
    if let Some(gone) = online.get(&outcome.removed) {
        send_cleared_group_list(gone);
        // A KICKED member is told "you were removed from the group"; a member who left of their
        // own accord is told nothing beyond the cleared roster above. The port used to send
        // `SMSG_GROUP_DESTROYED` on both arms, which is a third, different statement — "the group
        // no longer exists" — and which `RemoveMember` never reaches (see the disband arm below).
        //
        // `SMSG_GROUP_UNINVITE` (`0x077`) is not the inbound `CMSG_GROUP_UNINVITE` (`0x075`); the
        // number comes from `wire::opcodes` for exactly that reason.
        //
        // upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:413-416) — the
        // `if (method == GROUP_KICK)` arm; the `else` (GROUP_LEAVE) arm sends only the empty
        // `SMSG_GROUP_LIST` [`send_cleared_group_list`] already sent above.
        if removal == Removal::Kicked {
            let (opcode, body) = group_wire::group_uninvite();
            let _ = gone.session.send(Outgoing::Packet { opcode, body });
        }
    }
    clear_group_roster(maps, outcome.removed);
    if outcome.disbanded {
        // A removal that collapses the group is `Disband(HIDE_DESTROY)`, and `hideDestroy` is
        // exactly the flag that SUPPRESSES `SMSG_GROUP_DESTROYED` — survivors get the empty
        // `SMSG_GROUP_LIST` and nothing else. `RemoveMember` is the only caller that passes it,
        // and it is the only route a live party can take to a disband (the leader's
        // `CMSG_GROUP_DISBAND` goes through `Player::RemoveFromGroup` → `RemoveMember` too), so
        // in 1.12 `SMSG_GROUP_DESTROYED` never reaches a player whose party dissolves.
        //
        // upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:483-485) —
        // `// if group before remove <= 2 disband it` / `else Disband(true);` — against
        // `Group::Disband` (:533-537) `if (!hideDestroy) { … SMSG_GROUP_DESTROYED … }`.
        for &guid in &outcome.notify {
            if let Some(survivor) = online.get(&guid) {
                send_cleared_group_list(survivor);
            }
            clear_group_roster(maps, guid);
        }
    } else {
        send_group_list(registry, online, outcome.group_id);
        fan_group_rosters(registry, maps, outcome.group_id);
    }
}

/// Pushes each member of `group_id` its party roster (the *other* members' guids) to every map, so
/// a member's owning map can share kill XP and quest credit with nearby groupmates.
pub(crate) fn fan_group_rosters(
    registry: &groups::GroupRegistry,
    maps: &HashMap<(u32, u32), MapHandle>,
    group_id: u32,
) {
    let Some(group) = registry.group(group_id) else {
        return;
    };
    for member in &group.members {
        fan_group_roster_to(maps, group_id, group, member);
    }
}

/// Pushes one member's effective group context to the maps. Used when final battleground leave
/// restores only that player's original persisted party/raid while both groups otherwise continue.
pub(crate) fn fan_group_roster_to(
    maps: &HashMap<(u32, u32), MapHandle>,
    group_id: u32,
    group: &groups::Group,
    member: &groups::Member,
) {
    let loot = GroupLootCfg {
        method: group.loot_method.code(),
        threshold: group.loot_threshold,
        master: group.master_looter,
        group_id,
        is_raid: group.kind == groups::GroupKind::Raid,
        leader: group.leader,
        subgroup: 0,
        member_slot: 0,
    };
    let roster: Vec<ObjectGuid> = group
        .members
        .iter()
        .filter(|m| m.guid != member.guid)
        .map(|m| m.guid)
        .collect();
    // The leader is group-wide; the subgroup and the member slot are this member's.
    let member_loot = GroupLootCfg {
        subgroup: member.subgroup,
        member_slot: group
            .members
            .iter()
            .position(|m| m.guid == member.guid)
            .and_then(|index| u8::try_from(index).ok())
            .unwrap_or_default(),
        ..loot
    };
    let mut members: Vec<u64> = group
        .members
        .iter()
        .map(|member| member.guid.raw())
        .collect();
    members.sort_unstable();
    let context = crate::bot_host::BotGroupContext {
        group_id,
        leader: group.leader.raw(),
        members,
        is_raid: group.kind == groups::GroupKind::Raid,
        subgroup: member.subgroup,
    };
    for map in maps.values() {
        map.set_group_roster(
            member.guid,
            roster.clone(),
            Some(context.clone()),
            member_loot,
        );
    }
}

/// Clears `player`'s party roster on every map (they are no longer grouped).
pub(crate) fn clear_group_roster(maps: &HashMap<(u32, u32), MapHandle>, player: ObjectGuid) {
    for map in maps.values() {
        map.set_group_roster(player, Vec::new(), None, GroupLootCfg::default());
    }
}

/// The group-size experience multiplier: the total kill XP grows a little with each member before
/// the per-member level-weighted split. upstream: `MaNGOS::XP::xp_in_group_rate` (vanilla, raid
/// ignored).
pub(crate) fn group_xp_rate(count: u32) -> f64 {
    match count {
        0..=2 => 1.0,
        3 => 1.166,
        4 => 1.3,
        5 => 1.4,
        n => (1.0 - f64::from(n) * 0.05).max(0.01),
    }
}

/// Sends `player` a cleared `SMSG_GROUP_LIST` (group type 0, no members, leader 0). This is the
/// *only* packet a leaving member or a disband survivor gets in 1.12 — `SMSG_GROUP_DESTROYED` is
/// suppressed on both (see [`apply_removal`]) — and it is what a client's party AND raid frames
/// need to drop their roster (`GetNumRaidMembers`/`UnitInRaid` read the list, not the destroy).
/// upstream: the `data.Initialize(SMSG_GROUP_LIST, 24); data << uint64(0) << uint64(0) <<
/// uint64(0);` block shared by `Group::RemoveMember` (:456-458) and `Group::Disband` (:546-548).
pub(crate) fn send_cleared_group_list(player: &OnlinePlayer) {
    let (opcode, body) = wire::server::group::group_list_cleared();
    let _ = player.session.send(Outgoing::Packet { opcode, body });
}

/// Sends each online member of `group_id` its `SMSG_GROUP_LIST` roster (the packet differs per
/// recipient — it lists the *other* members), with live online status from the whisper directory.
/// upstream: `Group::SendUpdate`.
pub(crate) fn send_group_list(
    registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    group_id: u32,
) {
    let Some(group) = registry.group(group_id) else {
        return;
    };
    for member in &group.members {
        send_group_list_to(group, online, member.guid);
    }
}

/// Sends one online member their view of `group`.
pub(crate) fn send_group_list_to(
    group: &groups::Group,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    recipient: ObjectGuid,
) {
    let Some(player) = online.get(&recipient) else {
        return;
    };
    let (opcode, body) = group.group_list_packet(recipient, |guid| {
        online
            .get(&guid)
            .map_or(groups::status::OFFLINE, |p| p.party_stats.status)
    });
    let _ = player.session.send(Outgoing::Packet { opcode, body });
}

/// Sends a packet the `wire` layer built to one online player. The `(opcode, body)` pair the
/// builders return travels as a unit so the two can never be mismatched at a call site.
fn send_packet_to(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    packet: (wire::ServerOpcode, Vec<u8>),
) {
    let (opcode, body) = packet;
    send_raw_to(online, player, opcode, body);
}

/// Carries out a matcher tick's [`lfg::LfgAction`]s: forms / fills the real groups in the registry,
/// fans out the roster + meeting-stone packets, tells the maps the new roster (as an accepted
/// invite does: party auras, shared kill credit and the bots' group view all read the map's copy),
/// re-queues newly-formed groups (their roles judged by talent tab when `matchmaking` is on), and
/// persists.
/// upstream: the `sWorld.GetMessager()` callbacks of `LFGQueue::Update` / `FindRoleToGroup`
/// (`Group::Create` / `Group::AddMember`, whose one shared `Group` every map reads directly).
#[expect(
    clippy::too_many_arguments,
    reason = "the world loop's LFG tick hands over its registries; a bundle would be single-use"
)]
pub(crate) fn execute_lfg_actions(
    lfg_queue: &mut lfg::LfgQueue,
    group_registry: &mut groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    pool: &PgPool,
    matchmaking: bool,
    actions: Vec<lfg::LfgAction>,
    pending_persists: &mut GroupPersists,
) {
    for action in actions {
        match action {
            lfg::LfgAction::FormGroup {
                leader,
                member,
                area_id,
            } => {
                let (Some(leader_info), Some(member_info)) =
                    (online.get(&leader), online.get(&member))
                else {
                    continue;
                };
                let team = u32::from(leader_info.alliance);
                // The pair re-enters the queue through `LFGMgr::AddToQueue`, so its roles are
                // `Group::CalculateLFGRoles`'s: under `LFG.Matchmaking` each (online) member by
                // the talent tab they lean on, otherwise by class.
                let leader_roles = lfg::MemberRoles::of(
                    leader_info.class,
                    matchmaking.then_some(leader_info.lfg_talent_tab),
                );
                let member_roles = lfg::MemberRoles::of(
                    member_info.class,
                    matchmaking.then_some(member_info.lfg_talent_tab),
                );
                let Some(group_id) = group_registry.create_lfg_party(
                    leader,
                    leader_info.name.clone(),
                    member,
                    member_info.name.clone(),
                ) else {
                    continue;
                };
                send_group_list(group_registry, online, group_id);
                fan_group_rosters(group_registry, maps, group_id);
                send_packet_to(online, leader, lfg_wire::member_added(member.raw()));
                let (available_roles, dps_count) =
                    lfg::calculate_group_roles(&[leader_roles, member_roles]);
                lfg_queue.add_group(lfg::QueuedGroup {
                    group_id,
                    available_roles,
                    dps_count,
                    team,
                    area_id,
                    player_count: 2,
                    group_timer_ms: 5 * 60 * 1000,
                });
                pending_persists.insert(
                    group_id,
                    persist_group(pool.clone(), group_registry, group_id),
                );
            }
            lfg::LfgAction::FillGroup { group_id, player } => {
                let Some(info) = online.get(&player) else {
                    continue;
                };
                if group_registry.add_to_group(group_id, player, info.name.clone()) {
                    send_group_list(group_registry, online, group_id);
                    fan_group_rosters(group_registry, maps, group_id);
                    if let Some(group) = group_registry.group(group_id) {
                        let (opcode, body) = lfg_wire::member_added(player.raw());
                        for member in &group.members {
                            send_raw_to(online, member.guid, opcode, body.clone());
                        }
                    }
                    pending_persists.insert(
                        group_id,
                        persist_group(pool.clone(), group_registry, group_id),
                    );
                }
            }
            lfg::LfgAction::GroupStillWaiting { group_id } => {
                if let Some(group) = group_registry.group(group_id) {
                    for member in &group.members {
                        send_packet_to(online, member.guid, lfg_wire::in_progress());
                    }
                }
            }
            lfg::LfgAction::GroupComplete { group_id } => {
                if let Some(group) = group_registry.group(group_id) {
                    for member in &group.members {
                        send_packet_to(online, member.guid, lfg_wire::complete());
                        send_packet_to(
                            online,
                            member.guid,
                            lfg_wire::setqueue(0, lfg_wire::STATUS_NONE),
                        );
                    }
                }
            }
        }
    }
}

/// Drives one meeting-stone LFG request against the cross-map queue: validates the (group) join,
/// queues / dequeues the player or party, and sends the `SMSG_MEETINGSTONE_*` status packets.
/// upstream: `WorldSession::HandleMeetingStone{Join,Leave,Info}Opcode` + the `LFGQueue` ops.
#[expect(clippy::too_many_lines, reason = "one arm per meeting-stone opcode")]
pub(crate) fn handle_meetingstone_request(
    lfg_queue: &mut lfg::LfgQueue,
    group_registry: &groups::GroupRegistry,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    (classes, matchmaking): (&HashMap<ObjectGuid, u8>, bool),
    player: ObjectGuid,
    request: MeetingStoneRequest,
) {
    match request {
        MeetingStoneRequest::Join {
            area_id,
            talent_tab,
        } => {
            if let Some(group) = group_registry.group_of(player) {
                // Only a non-raid, non-full party's leader may queue the group. upstream: the
                // PARTYLEADER / RAID_GROUP / FULL_GROUP gates of HandleMeetingStoneJoin.
                let fail = if group.leader != player {
                    Some(lfg_wire::FAIL_PARTYLEADER)
                } else if group.kind == groups::GroupKind::Raid {
                    Some(lfg_wire::FAIL_RAID_GROUP)
                } else if group.is_full() {
                    Some(lfg_wire::FAIL_FULL_GROUP)
                } else {
                    None
                };
                if let Some(code) = fail {
                    send_packet_to(online, player, lfg_wire::join_failed(code));
                    return;
                }
                let (Some(group_id), Some(team)) = (
                    group_registry.group_id_of(player),
                    online.get(&player).map(|info| u32::from(info.alliance)),
                ) else {
                    return;
                };
                // Seed the group's open roles from every member, offline ones by class.
                let members = queue_member_roles(group, online, classes, matchmaking);
                let (available_roles, dps_count) = lfg::calculate_group_roles(&members);
                lfg_queue.add_group(lfg::QueuedGroup {
                    group_id,
                    available_roles,
                    dps_count,
                    team,
                    area_id,
                    player_count: u32::try_from(group.members.len()).unwrap_or(0),
                    group_timer_ms: 5 * 60 * 1000,
                });
                // The whole party's UI shows "queued".
                let (opcode, body) = lfg_wire::setqueue(area_id, lfg_wire::STATUS_JOINED_QUEUE);
                for member in &group.members {
                    send_raw_to(online, member.guid, opcode, body.clone());
                }
            } else {
                let Some(info) = online.get(&player) else {
                    return;
                };
                let mut queued = lfg::QueuedPlayer::new(
                    player,
                    u32::from(info.alliance),
                    area_id,
                    info.class,
                    talent_tab,
                );
                // A human starts with queue priority, a bot without: the bots that fill a human's
                // queue never win a role slot from the human they came to help. Without bots
                // nobody starts with it (upstream's `#else` arm).
                // upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::AddToQueue` —
                // `#ifdef ENABLE_PLAYERBOTS playerInfo.hasQueuePriority = !leader->GetPlayerbotAI()
                // #else playerInfo.hasQueuePriority = false`
                queued.has_priority = cfg!(feature = "playerbots") && !info.is_bot;
                lfg_queue.add_player(queued);
                send_packet_to(
                    online,
                    player,
                    lfg_wire::setqueue(area_id, lfg_wire::STATUS_JOINED_QUEUE),
                );
            }
        }
        MeetingStoneRequest::Leave => match group_registry.group_of(player) {
            // Only the leader of a queued group leaves it (broadcasting LEAVE to the party);
            // otherwise the requester's own UI is reset. upstream: HandleMeetingStoneLeave.
            Some(group) if group.leader == player => {
                let queued = group_registry
                    .group_id_of(player)
                    .filter(|id| lfg_queue.is_group_queued(*id));
                if let Some(group_id) = queued {
                    lfg_queue.remove_group(group_id);
                    let (opcode, body) = lfg_wire::setqueue(0, lfg_wire::STATUS_LEAVE_QUEUE);
                    for member in &group.members {
                        send_raw_to(online, member.guid, opcode, body.clone());
                    }
                } else {
                    send_packet_to(online, player, lfg_wire::setqueue(0, lfg_wire::STATUS_NONE));
                }
            }
            Some(_) => {
                send_packet_to(online, player, lfg_wire::setqueue(0, lfg_wire::STATUS_NONE));
            }
            None => {
                if lfg_queue.remove_player(player) {
                    send_packet_to(
                        online,
                        player,
                        lfg_wire::setqueue(0, lfg_wire::STATUS_LEAVE_QUEUE),
                    );
                }
            }
        },
        MeetingStoneRequest::Info => {
            // A queued group reports its area; everyone else (incl. solo players, which upstream
            // serves from the offline list we do not model) reports NONE. upstream:
            // HandleMeetingStoneInfo.
            let area = group_registry
                .group_id_of(player)
                .filter(|_| group_registry.group_of(player).is_some())
                .and_then(|id| lfg_queue.group_area(id));
            match area {
                Some(area) => send_packet_to(
                    online,
                    player,
                    lfg_wire::setqueue(area, lfg_wire::STATUS_JOINED_QUEUE),
                ),
                None => {
                    send_packet_to(online, player, lfg_wire::setqueue(0, lfg_wire::STATUS_NONE));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BattlegroundGroups, GroupRequest, MapHandle, OnlinePlayer, Outgoing, apply_invite,
        fan_ready_check, handle_group_request,
    };
    use crate::config::ServerConfig;
    use crate::groups::{GroupKind, GroupRegistry, PartyResult, PartyStats};
    use shared::{HighGuid, ObjectGuid};
    use std::collections::HashMap;

    /// An online directory entry on `map_id`/`instance_id`.
    fn online_player(
        name: &str,
        map_id: u32,
        instance_id: u32,
        session: crate::session_channel::SessionSender,
    ) -> OnlinePlayer {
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
            party_stats: PartyStats::default(),
            race: 1,
            class: 1,
            lfg_talent_tab: 0,
            account_id: 1,
            friends: Vec::new(),
            ignores: Vec::new(),
            map_id,
            instance_id,
            is_bot: false,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        }
    }

    /// Invites `Target` from `Inviter` across the two given `(map, instance)` placements and
    /// returns the **raw** `SMSG_PARTY_COMMAND_RESULT` result word the inviter got back, read off
    /// the serialized body (`u32 operation`, cstring member, `u32 result`) rather than out of a
    /// typed struct. The operation word is asserted here too: every branch of `apply_invite`
    /// answers with `PARTY_OP_INVITE`, as `HandleGroupInviteOpcode` does.
    fn invite_result(inviter_at: (u32, u32), target_at: (u32, u32)) -> Option<u32> {
        let (inviter_tx, mut inviter_rx) = crate::session_channel::session_channel(0, "client");
        let (target_tx, _target_rx) = crate::session_channel::session_channel(0, "client");
        let inviter_guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let target_guid = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let mut online = HashMap::new();
        online.insert(
            inviter_guid,
            online_player("Inviter", inviter_at.0, inviter_at.1, inviter_tx),
        );
        online.insert(
            target_guid,
            online_player("Target", target_at.0, target_at.1, target_tx),
        );
        let mut registry = GroupRegistry::default();
        apply_invite(
            &mut registry,
            &online,
            inviter_guid,
            "Target",
            &ServerConfig::default(),
        );
        loop {
            let Outgoing::Packet { opcode, body } = inviter_rx.try_recv().ok()? else {
                continue;
            };
            if opcode != wire::opcodes::SMSG_PARTY_COMMAND_RESULT {
                continue;
            }
            let operation = u32::from_le_bytes(
                body.get(0..4)
                    .and_then(|s| s.try_into().ok())
                    .expect("the result always carries its operation word"),
            );
            assert_eq!(operation, 0, "every invite answer is PARTY_OP_INVITE");
            // The member cstring sits between the two words, so the result is the LAST four bytes.
            let at = body.len() - 4;
            return Some(u32::from_le_bytes(
                body.get(at..)
                    .and_then(|s| s.try_into().ok())
                    .expect("the result always carries its result word"),
            ));
        }
    }

    /// Two players inside DIFFERENT copies of the SAME map cannot group: the invite is refused
    /// with `ERR_ALREADY_IN_GROUP_S` ("error message is not so appropriated but no other option
    /// for classic", says the reference).
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupInviteOpcode`
    #[test]
    fn an_invite_across_two_copies_of_one_instance_map_is_refused() {
        assert_eq!(
            invite_result((389, 7), (389, 9)),
            Some(PartyResult::AlreadyInGroup.as_u32())
        );
    }

    /// The gate needs BOTH sides instanced, a mismatching instance id, and the same map — anything
    /// else still invites.
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupInviteOpcode`
    #[test]
    fn the_cross_instance_gate_leaves_every_other_placement_alone() {
        assert_eq!(
            invite_result((0, 0), (0, 0)),
            Some(PartyResult::Success.as_u32()),
            "both in the open world"
        );
        assert_eq!(
            invite_result((0, 0), (389, 9)),
            Some(PartyResult::Success.as_u32()),
            "one in the open world, one inside an instance"
        );
        assert_eq!(
            invite_result((389, 7), (389, 7)),
            Some(PartyResult::Success.as_u32()),
            "the same instance copy"
        );
        assert_eq!(
            invite_result((389, 7), (33, 9)),
            Some(PartyResult::Success.as_u32()),
            "different instance maps"
        );
    }

    /// A three-player party on `(map, instance)`, with the leader first. Returns the registry, the
    /// online directory, and the three guids in roster order.
    fn party_at(
        placements: [(u32, u32); 3],
    ) -> (
        GroupRegistry,
        HashMap<ObjectGuid, OnlinePlayer>,
        [ObjectGuid; 3],
        [crate::session_channel::SessionReceiver; 3],
    ) {
        let names = ["Leader", "Second", "Third"];
        let mut registry = GroupRegistry::default();
        let mut online = HashMap::new();
        let mut guids = [ObjectGuid::default(); 3];
        let mut receivers = Vec::new();
        for (i, name) in names.into_iter().enumerate() {
            let guid =
                ObjectGuid::from_high_counter(HighGuid::Player, u32::try_from(i).unwrap_or(0) + 1);
            let (tx, rx) = crate::session_channel::session_channel(0, "client");
            let at = placements.get(i).copied().unwrap_or((0, 0));
            online.insert(guid, online_player(name, at.0, at.1, tx));
            if let Some(slot) = guids.get_mut(i) {
                *slot = guid;
            }
            receivers.push(rx);
            if i > 0
                && let Some(&leader) = guids.first()
            {
                registry.invite(leader, "Leader", guid);
                registry.accept(guid, name);
            }
        }
        let mut iter = receivers.into_iter();
        let rx = [
            iter.next().expect("three receivers"),
            iter.next().expect("three receivers"),
            iter.next().expect("three receivers"),
        ];
        (registry, online, guids, rx)
    }

    /// A KICKED member is told they were removed; a member who LEFT is not told the same thing.
    ///
    /// The port sent `SMSG_GROUP_DESTROYED` on both arms. That packet is a third, different
    /// statement — "the group no longer exists" — which `Group::RemoveMember` never sends on
    /// either arm; a kicked member gets `SMSG_GROUP_UNINVITE`, and nothing else does. So the client
    /// of a kicked player was being told the party had dissolved when it was still running without
    /// them. (The leaver's arm kept the destroy packet for a while longer; see
    /// `a_dissolving_party_is_never_told_the_group_was_destroyed` for why it is gone too.)
    ///
    /// `SMSG_GROUP_UNINVITE` is also the same-name/different-value trap that `wire::opcodes`
    /// exists to close: the INBOUND `CMSG_GROUP_UNINVITE` is `0x075`, two below this `0x077`.
    ///
    /// Mutation-checked: sending the destroy packet on the kick arm, sending uninvite on both
    /// arms, or writing `0x075` instead of `0x077` each fail this test and only this test.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:413-416) — the
    /// `if (method == GROUP_KICK)` arm.
    #[test]
    fn a_kicked_member_is_uninvited_where_a_leaver_is_not() {
        /// Every raw opcode a session was sent, oldest first.
        fn raw_opcodes(
            rx: &mut crate::session_channel::SessionReceiver,
        ) -> Vec<wire::ServerOpcode> {
            let mut seen = Vec::new();
            while let Ok(packet) = rx.try_recv() {
                if let Outgoing::Packet { opcode, .. } = packet {
                    seen.push(opcode);
                }
            }
            seen
        }
        /// Whether a session was sent `SMSG_GROUP_DESTROYED` (`0x007C`, `Opcodes.h:210`).
        fn saw_destroyed(rx: &mut crate::session_channel::SessionReceiver) -> bool {
            let mut seen = false;
            while let Ok(packet) = rx.try_recv() {
                if let Outgoing::Packet { opcode, .. } = packet {
                    seen |= u16::from(opcode) == 0x007C;
                }
            }
            seen
        }

        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();

        // The kick arm: the leader removes the third member from a party that survives.
        let (mut registry, online, [leader, _second, third], [_lrx, _srx, mut third_rx]) =
            party_at([(0, 0); 3]);
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::Kick { target: third },
            &ServerConfig::default(),
        );
        let kicked = raw_opcodes(&mut third_rx);
        assert!(
            kicked.contains(&wire::opcodes::SMSG_GROUP_UNINVITE),
            "a kicked member is told they were removed from the group"
        );
        // `wire::ServerOpcode` now makes this structurally impossible — a client opcode cannot be
        // put in `Outgoing::Packet` at all — but the runtime check stays: it documents the trap,
        // and it still catches a number typed in by hand.
        assert!(
            !kicked.iter().any(|opcode| opcode.get() == 0x0075),
            "0x075 is the INBOUND CMSG twin — sending it would be a silently wrong packet"
        );

        // The leave arm: a member who walks out is NOT sent the uninvite. Without this the test
        // would pass on an implementation that sent uninvite unconditionally.
        let (mut registry, online, [_leader, _second, walker], [_lrx, _srx, mut walker_rx]) =
            party_at([(0, 0); 3]);
        let walker_guid = walker;
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            walker_guid,
            GroupRequest::Leave,
            &ServerConfig::default(),
        );
        assert!(
            !raw_opcodes(&mut walker_rx).contains(&wire::opcodes::SMSG_GROUP_UNINVITE),
            "leaving of your own accord is not being uninvited"
        );

        // And the packet the kick arm REPLACED is genuinely gone from it: a kicked member must not
        // also be told the group was destroyed, because it was not.
        let (mut registry, online, [leader, _second, third], [_lrx, _srx, mut third_rx]) =
            party_at([(0, 0); 3]);
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::Kick { target: third },
            &ServerConfig::default(),
        );
        assert!(
            !saw_destroyed(&mut third_rx),
            "the party is still running; only the kicked member left it"
        );
    }

    /// When the last removal collapses a party, NOBODY is told the group was destroyed — not the
    /// member who walked out, not the survivor left behind. Both get the empty `SMSG_GROUP_LIST`
    /// and nothing else.
    ///
    /// `Group::RemoveMember`'s collapse arm is `Disband(true)`, and that argument is `hideDestroy`
    /// — the flag whose whole purpose is to skip the `SMSG_GROUP_DESTROYED` write. Every route a
    /// live 1.12 party can take to dissolution goes through `RemoveMember` (the leader's
    /// `CMSG_GROUP_DISBAND` included, via `Player::RemoveFromGroup`), so the packet is unreachable
    /// in classic and the port has no producer for it left. The port sent it to the survivor AND
    /// to the leaver.
    ///
    /// Mutation-checked: restoring the destroy packet on either the disband arm or the leave arm
    /// fails this test and only this test; dropping `send_cleared_group_list` from the disband arm
    /// fails it too (so it cannot be satisfied by sending nothing at all).
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:483-485) `else
    /// Disband(true);` + `Group::Disband` (:533-537) `if (!hideDestroy)`.
    #[test]
    fn a_dissolving_party_is_never_told_the_group_was_destroyed() {
        /// Whether a session was sent `SMSG_GROUP_DESTROYED`, and whether it was sent a cleared
        /// (14-zero-byte) `SMSG_GROUP_LIST`.
        fn drain(rx: &mut crate::session_channel::SessionReceiver) -> (bool, bool) {
            let (mut destroyed, mut cleared) = (false, false);
            while let Ok(packet) = rx.try_recv() {
                match packet {
                    Outgoing::Packet { opcode, body } => {
                        // `SMSG_GROUP_DESTROYED` is `0x007C` (`Opcodes.h:210`).
                        destroyed |= u16::from(opcode) == 0x007C;
                        cleared |= opcode == crate::groups::SMSG_GROUP_LIST
                            && body.iter().all(|&byte| byte == 0);
                    }
                    Outgoing::TransferToMap { .. }
                    | Outgoing::Disconnect
                    | Outgoing::SetMute { .. } => {}
                }
            }
            (destroyed, cleared)
        }

        // Arrange: a two-member party — the minimum, so one leave collapses it.
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let mut registry = GroupRegistry::default();
        let mut online = HashMap::new();
        let mut guids = Vec::new();
        let mut receivers = Vec::new();
        for (i, name) in ["Leader", "Second"].into_iter().enumerate() {
            let guid =
                ObjectGuid::from_high_counter(HighGuid::Player, u32::try_from(i).unwrap_or(0) + 1);
            let (tx, rx) = crate::session_channel::session_channel(0, "client");
            online.insert(guid, online_player(name, 0, 0, tx));
            if i > 0 {
                let leader = *guids.first().expect("the leader was pushed first");
                registry.invite(leader, "Leader", guid);
                registry.accept(guid, name);
            }
            guids.push(guid);
            receivers.push(rx);
        }
        let mut iter = receivers.into_iter();
        let mut leader_rx = iter.next().expect("two receivers");
        let mut walker_rx = iter.next().expect("two receivers");
        let walker = *guids.get(1).expect("two members");

        // Act: the second member walks out, which drops the party below two.
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            walker,
            GroupRequest::Leave,
            &ServerConfig::default(),
        );

        // Assert: neither side heard the destroy, and both heard the cleared roster.
        let (walker_destroyed, walker_cleared) = drain(&mut walker_rx);
        let (leader_destroyed, leader_cleared) = drain(&mut leader_rx);
        assert!(
            !walker_destroyed,
            "a member who leaves is told nothing beyond the cleared roster"
        );
        assert!(
            !leader_destroyed,
            "Disband(true) hides the destroy from the survivor too"
        );
        assert!(
            walker_cleared && leader_cleared,
            "both sides still get the empty SMSG_GROUP_LIST that clears their frames"
        );
    }

    /// Drains a session receiver and returns the body of every `MSG_RAID_READY_CHECK` in it.
    ///
    /// The bodies, not just a count: the packet's two forms are told apart by SIZE alone — the
    /// prompt is empty and an answer is `u64` guid + `u8` state — so a helper that counted frames
    /// would pass on a builder that sent the wrong one of the two.
    fn ready_checks(rx: &mut crate::session_channel::SessionReceiver) -> Vec<Vec<u8>> {
        let mut seen = Vec::new();
        while let Ok(out) = rx.try_recv() {
            if let Outgoing::Packet { opcode, body } = out
                && opcode == wire::opcodes::MSG_RAID_READY_CHECK
            {
                seen.push(body);
            }
        }
        seen
    }

    /// A ready-check ANSWER goes to the raid LEADER and to nobody else. Upstream's answer branch
    /// is a single `gleader->GetSession()->SendPacket(data)` — only the *start* branch calls
    /// `BroadcastPacket`. The port fanned both, so every member saw every other member's reply
    /// and a 40-man check cost N² packets instead of N.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::HandleRaidReadyCheckOpcode` (:558-591)
    #[test]
    fn a_ready_check_answer_reaches_only_the_leader() {
        let (
            registry,
            online,
            [leader, second, third],
            [mut leader_rx, mut second_rx, mut third_rx],
        ) = party_at([(0, 0); 3]);

        // Act: the leader starts the check, then the third member answers "ready".
        fan_ready_check(&registry, &online, leader, None);
        for (who, rx) in [
            ("the leader", &mut leader_rx),
            ("the second member", &mut second_rx),
            ("the third member", &mut third_rx),
        ] {
            let prompts = ready_checks(rx);
            assert_eq!(
                prompts.len(),
                1,
                "the start prompts everyone, {who} included"
            );
            assert_eq!(
                prompts.first().map(Vec::len),
                Some(0),
                "the prompt's body is EMPTY — that is what makes it a question"
            );
        }

        fan_ready_check(&registry, &online, third, Some(1));

        // Assert: the answer is a private report to the leader, and it carries the answerer's
        // guid and state (9 bytes), not the prompt's empty body.
        let mut expected = third.raw().to_le_bytes().to_vec();
        expected.push(1);
        assert_eq!(
            ready_checks(&mut leader_rx),
            vec![expected],
            "the leader is told who answered and what they said"
        );
        assert!(
            ready_checks(&mut second_rx).is_empty(),
            "an uninvolved member hears nothing about someone else's answer"
        );
        assert!(
            ready_checks(&mut third_rx).is_empty(),
            "and the answerer is not echoed their own reply either"
        );
        let _ = second;
    }

    /// A member who neither leads nor assists cannot place a marker through the opcode
    /// (upstream's `IsLeader || IsAssistant` gate), but a playerbot's server-side mark — upstream's
    /// direct `Group::SetTargetIcon` — lands for that same member.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleRaidTargetUpdateOpcode` (:444-471)
    /// and classic/src/modules/PlayerBots/playerbot/strategy/actions/RtiAction.cpp
    /// `MarkRtiAction::Execute`.
    #[test]
    fn a_server_side_mark_skips_the_leader_gate() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let (mut registry, online, [_leader, second, _third], _rx) = party_at([(0, 0); 3]);
        let mob = ObjectGuid::from_raw(0xF130_0000_0000_0042);
        let skull = 7;
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            second,
            GroupRequest::RaidTarget {
                index: skull,
                target: mob,
            },
            &ServerConfig::default(),
        );
        let marked = |registry: &GroupRegistry| {
            registry
                .markers(second)
                .and_then(|(_, markers)| markers.get(usize::from(skull)).copied())
        };
        assert_ne!(
            marked(&registry),
            Some(mob),
            "the opcode path refuses a plain member"
        );
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            second,
            GroupRequest::ServerRaidTarget {
                index: skull,
                target: mob,
            },
            &ServerConfig::default(),
        );
        assert_eq!(marked(&registry), Some(mob), "the bot's own mark lands");
    }

    /// The `SMSG_MESSAGECHAT` chat-type bytes a receiver drained.
    fn chat_types(rx: &mut crate::session_channel::SessionReceiver) -> Vec<u32> {
        let mut seen = Vec::new();
        while let Ok(out) = rx.try_recv() {
            if let Outgoing::Packet { opcode, body } = out
                && opcode == wire::opcodes::SMSG_MESSAGECHAT
                && let Some(&kind) = body.first()
            {
                seen.push(u32::from(kind));
            }
        }
        seen
    }

    /// `/p` inside a raid reaches only the speaker's SUBGROUP; `/raid` reaches everyone.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode` `CHAT_MSG_PARTY`
    /// — `group->BroadcastPacket(data, false, group->GetMemberGroup(guid))`, and
    /// Groups/Group.cpp `Group::BroadcastPacket` sends only when `itr->getSubGroup() == group`.
    #[test]
    fn party_chat_in_a_raid_reaches_only_the_speakers_subgroup() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, online, [leader, second, third], [_lrx, mut second_rx, mut third_rx]) =
            party_at([(0, 0); 3]);
        registry
            .convert_to_raid(leader)
            .expect("the leader converts");
        registry
            .set_member_subgroup(leader, third, 1)
            .expect("the third member moves to subgroup 1");

        super::fan_group_chat(
            &registry,
            &online,
            &maps,
            &config,
            leader,
            super::GroupChatKind::Party,
            0,
            "need heals",
        );
        assert_eq!(
            chat_types(&mut second_rx),
            vec![wire::server::chat::CHAT_MSG_PARTY],
            "a subgroup-mate hears the party line"
        );
        assert!(
            chat_types(&mut third_rx).is_empty(),
            "a member of another subgroup does not"
        );

        super::fan_group_chat(
            &registry,
            &online,
            &maps,
            &config,
            leader,
            super::GroupChatKind::Raid,
            0,
            "pull",
        );
        assert_eq!(chat_types(&mut second_rx).len(), 1);
        assert_eq!(
            chat_types(&mut third_rx),
            vec![wire::server::chat::CHAT_MSG_RAID],
            "raid chat still reaches every subgroup"
        );
        let _ = second;
    }

    /// `/raid` needs a raid group, and `/rl` (raid-leader) is the leader's alone and goes out as
    /// `CHAT_MSG_RAID_LEADER`, not as plain raid chat; battleground chat outside a battleground
    /// raid goes nowhere rather than to the ordinary party.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    /// `CHAT_MSG_RAID` (`!group->IsRaidGroup()`), `CHAT_MSG_RAID_LEADER` (`!IsRaidGroup() ||
    /// !IsLeader`), `CHAT_MSG_BATTLEGROUND` (`!group->IsBattleGroup()`)
    #[test]
    fn raid_chat_is_raid_only_and_raid_leader_is_the_leaders_own_type() {
        use wire::server::chat::{CHAT_MSG_RAID, CHAT_MSG_RAID_LEADER};
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, online, [leader, second, _third], [_lrx, mut second_rx, _trx]) =
            party_at([(0, 0); 3]);
        let say = |registry: &crate::groups::GroupRegistry, who, kind| {
            super::fan_group_chat(registry, &online, &maps, &config, who, kind, 0, "go");
        };

        // A plain party: neither raid kind is delivered.
        say(&registry, leader, super::GroupChatKind::Raid);
        say(&registry, leader, super::GroupChatKind::RaidLeader);
        assert!(
            chat_types(&mut second_rx).is_empty(),
            "a 5-man party hears no raid or raid-leader line"
        );

        // A raid: the leader's raid-leader line keeps its type; a member's is dropped.
        registry
            .convert_to_raid(leader)
            .expect("the leader converts");
        say(&registry, leader, super::GroupChatKind::RaidLeader);
        assert_eq!(chat_types(&mut second_rx), vec![CHAT_MSG_RAID_LEADER]);
        say(&registry, second, super::GroupChatKind::RaidLeader);
        say(&registry, leader, super::GroupChatKind::Raid);
        assert_eq!(
            chat_types(&mut second_rx),
            vec![CHAT_MSG_RAID],
            "only the leader may send CHAT_MSG_RAID_LEADER; plain raid chat still flows"
        );

        // Battleground chat is resolved against the battleground raid alone.
        assert!(
            GroupRequest::Chat {
                kind: super::GroupChatKind::Battleground,
                language: 0,
                message: String::new(),
            }
            .needs_battleground_group()
        );
        assert!(
            GroupRequest::Chat {
                kind: super::GroupChatKind::BattlegroundLeader,
                language: 0,
                message: String::new(),
            }
            .needs_battleground_group()
        );
        assert!(
            !GroupRequest::Chat {
                kind: super::GroupChatKind::RaidWarning,
                language: 0,
                message: String::new(),
            }
            .needs_battleground_group(),
            "a raid warning outside a battleground goes to the ordinary group"
        );
        assert!(
            !GroupRequest::Chat {
                kind: super::GroupChatKind::RaidLeader,
                language: 0,
                message: String::new(),
            }
            .uses_battleground_group(),
            "raid-leader chat inside a battleground goes to the ORIGINAL group"
        );
    }

    /// `HandleGroupRaidConvertOpcode` has THREE rejects, and the middle one is
    /// `if (_player->InBattleGround()) return;` — a party leader standing inside a battleground
    /// cannot convert their party to a raid. The port's `GroupRegistry` is deliberately
    /// BG-unaware, so the gate belongs here in the world layer, keyed on the requester's own
    /// placement.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::HandleGroupRaidConvertOpcode` (:482-499)
    #[test]
    fn a_party_leader_inside_a_battleground_cannot_convert_to_raid() {
        /// Warsong Gulch. upstream: `BattlegroundType::from_map_id`.
        const WSG_MAP: u32 = 489;
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();

        // Arrange / Act: the leader is inside a WSG instance.
        let (mut registry, online, [leader, ..], _rx) =
            party_at([(WSG_MAP, 4), (WSG_MAP, 4), (0, 0)]);
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::ConvertToRaid,
            &config,
        );
        assert_eq!(
            registry.group_of(leader).map(|group| group.kind),
            Some(GroupKind::Party),
            "a leader standing in a battleground is refused the conversion"
        );

        // …and the same party outside one converts, so the gate above is the battleground and
        // not the leader/member-count arm.
        let (mut registry, online, [leader, ..], _rx) = party_at([(0, 0); 3]);
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::ConvertToRaid,
            &config,
        );
        assert_eq!(
            registry.group_of(leader).map(|group| group.kind),
            Some(GroupKind::Raid),
            "the same party in the open world still converts"
        );

        // The BG *map* alone is not the predicate: upstream reads `m_bgData.bgInstanceID != 0`,
        // which no one outside a live instance carries.
        let (mut registry, online, [leader, ..], _rx) =
            party_at([(WSG_MAP, 0), (WSG_MAP, 0), (0, 0)]);
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::ConvertToRaid,
            &config,
        );
        assert_eq!(
            registry.group_of(leader).map(|group| group.kind),
            Some(GroupKind::Raid),
            "instance id 0 is not a battleground instance"
        );
    }

    /// The `(operation, result)` words of every `SMSG_PARTY_COMMAND_RESULT` a receiver drained.
    fn party_results(rx: &mut crate::session_channel::SessionReceiver) -> Vec<(u32, u32)> {
        let mut seen = Vec::new();
        while let Ok(out) = rx.try_recv() {
            if let Outgoing::Packet { opcode, body } = out
                && opcode == wire::opcodes::SMSG_PARTY_COMMAND_RESULT
                && let (Some(op), Some(res)) = (
                    body.get(0..4).and_then(|w| w.try_into().ok()),
                    body.get(body.len().saturating_sub(4)..)
                        .and_then(|w| w.try_into().ok()),
                )
            {
                seen.push((u32::from_le_bytes(op), u32::from_le_bytes(res)));
            }
        }
        seen
    }

    /// Inside a battleground nobody leaves or kicks: the leave is answered `PARTY_OP_INVITE` /
    /// `ERR_NOT_LEADER`, the kick `PARTY_OP_LEAVE` / `ERR_NOT_IN_GROUP`, and the roster stands.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleGroupDisbandOpcode` (`if
    /// (player->InBattleGround())`) and Player.cpp `Player::CanUninviteFromGroup` (`if
    /// (InBattleGround()) return ERR_NOT_IN_GROUP;`).
    #[test]
    fn leave_and_kick_are_refused_inside_a_battleground() {
        const WSG_MAP: u32 = 489;
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, online, [leader, second, third], [mut leader_rx, mut second_rx, _]) =
            party_at([(WSG_MAP, 4), (WSG_MAP, 4), (0, 0)]);

        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::Kick { target: third },
            &config,
        );
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            second,
            GroupRequest::Leave,
            &config,
        );

        assert_eq!(
            registry.group_of(leader).map(crate::groups::Group::len),
            Some(3)
        );
        assert_eq!(
            party_results(&mut leader_rx),
            vec![(
                crate::groups::PartyOperation::Leave.as_u32(),
                PartyResult::NotInGroup.as_u32()
            )]
        );
        assert_eq!(
            party_results(&mut second_rx),
            vec![(
                crate::groups::PartyOperation::Invite.as_u32(),
                PartyResult::NotLeader.as_u32()
            )]
        );
    }

    /// Leaving answers `PARTY_OP_LEAVE` / OK and a raid convert `PARTY_OP_INVITE` / OK.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleGroupDisbandOpcode`
    /// (`SendPartyResult(PARTY_OP_LEAVE, player->GetName(), ERR_PARTY_RESULT_OK)`) and
    /// `HandleGroupRaidConvertOpcode` (`SendPartyResult(PARTY_OP_INVITE, "", ERR_PARTY_RESULT_OK)`).
    #[test]
    fn leaving_and_converting_answer_ok() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, online, [leader, _, third], [mut leader_rx, _, mut third_rx]) =
            party_at([(0, 0), (0, 0), (0, 0)]);

        handle_group_request(
            &mut registry,
            &online,
            &maps,
            third,
            GroupRequest::Leave,
            &config,
        );
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::ConvertToRaid,
            &config,
        );

        assert_eq!(
            party_results(&mut third_rx),
            vec![(
                crate::groups::PartyOperation::Leave.as_u32(),
                PartyResult::Success.as_u32()
            )]
        );
        assert_eq!(
            party_results(&mut leader_rx),
            vec![(
                crate::groups::PartyOperation::Invite.as_u32(),
                PartyResult::Success.as_u32()
            )]
        );
    }

    /// The uninvite opcodes withdraw an outstanding offer, by guid or by name, with no error.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleGroupUninviteGuidOpcode` /
    /// `HandleGroupUninviteOpcode` (`grp->GetInvited(…)` → `plr->UninviteFromGroup()`).
    #[test]
    fn uninvite_withdraws_a_pending_invite() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, mut online, [leader, ..], [mut leader_rx, ..]) =
            party_at([(0, 0), (0, 0), (0, 0)]);
        let fourth = ObjectGuid::from_high_counter(HighGuid::Player, 4);
        let fifth = ObjectGuid::from_high_counter(HighGuid::Player, 5);
        for (guid, name) in [(fourth, "Fourth"), (fifth, "Fifth")] {
            let (tx, _rx) = crate::session_channel::session_channel(0, "client");
            online.insert(guid, online_player(name, 0, 0, tx));
            registry.invite(leader, "Leader", guid);
        }

        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::Kick { target: fourth },
            &config,
        );
        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::KickByName {
                name: "Fifth".to_owned(),
            },
            &config,
        );

        assert_eq!(registry.pending_invite(fourth), None);
        assert_eq!(registry.pending_invite(fifth), None);
        assert!(party_results(&mut leader_rx).is_empty(), "no refusal");
    }

    /// Leadership is not handed to a member who is offline.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp `HandleGroupSetLeaderOpcode`
    /// (`Player* player = sObjectMgr.GetPlayer(guid); if (!player …) return;`).
    #[test]
    fn an_offline_member_cannot_be_promoted() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, mut online, [leader, second, _], _rx) =
            party_at([(0, 0), (0, 0), (0, 0)]);
        online.remove(&second);

        handle_group_request(
            &mut registry,
            &online,
            &maps,
            leader,
            GroupRequest::SetLeader { target: second },
            &config,
        );

        assert_eq!(registry.group_of(leader).map(|g| g.leader), Some(leader));
    }

    /// The `(area, status)` of every `SMSG_MEETINGSTONE_SETQUEUE` a receiver drained.
    fn setqueues(rx: &mut crate::session_channel::SessionReceiver) -> Vec<(u32, u8)> {
        let mut seen = Vec::new();
        while let Ok(out) = rx.try_recv() {
            if let Outgoing::Packet { opcode, body } = out
                && opcode == wire::opcodes::SMSG_MEETINGSTONE_SETQUEUE
                && let (Some(area), Some(&status)) =
                    (body.get(0..4).and_then(|w| w.try_into().ok()), body.get(4))
            {
                seen.push((u32::from_le_bytes(area), status));
            }
        }
        seen
    }

    /// Queues `leader`'s group at the meeting stone of area 718, as a party of `size`.
    fn queue_group(
        queue: &mut crate::lfg::LfgQueue,
        registry: &GroupRegistry,
        leader: ObjectGuid,
        size: u32,
    ) -> u32 {
        let group_id = registry.group_id_of(leader).expect("the leader is grouped");
        queue.add_group(crate::lfg::QueuedGroup {
            group_id,
            available_roles: 0b111,
            dps_count: 0,
            team: 1,
            area_id: 718,
            player_count: size,
            group_timer_ms: 300_000,
        });
        group_id
    }

    /// A party queuing at a meeting stone is judged member by member: an online member under
    /// `LFG.Matchmaking` by the talent tab they lean on, an offline member by their class. Here
    /// the warrior (protection) tanks, the shadow priest yields the damage slot to the mage and
    /// so leaves the healer open, and the offline mage counts as damage.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::CalculateLFGRoles` /
    /// `Group::FillPremadeLFG` (`GetPlayerClassByGUID` for every member slot).
    #[test]
    fn a_queued_party_counts_offline_members_and_reads_talents_under_matchmaking() {
        use crate::lfg::{ROLE_DAMAGE, ROLE_HEALER, ROLE_TANK};
        let (registry, mut online, [leader, priest, mage], _rx) =
            party_at([(0, 0), (0, 0), (0, 0)]);
        if let Some(entry) = online.get_mut(&leader) {
            entry.class = 1;
            entry.lfg_talent_tab = 2;
        }
        if let Some(entry) = online.get_mut(&priest) {
            entry.class = 5;
            entry.lfg_talent_tab = 2;
        }
        online.remove(&mage);
        let classes = HashMap::from([(mage, 8_u8)]);
        let mut queue = crate::lfg::LfgQueue::default();

        super::handle_meetingstone_request(
            &mut queue,
            &registry,
            &online,
            (&classes, true),
            leader,
            super::MeetingStoneRequest::Join {
                area_id: 718,
                talent_tab: Some(2),
            },
        );

        let group_id = registry.group_id_of(leader).expect("grouped");
        let queued = queue.group(group_id).expect("the party is queued");
        assert_eq!(queued.available_roles & ROLE_TANK, 0, "the warrior tanks");
        assert_eq!(
            queued.available_roles & ROLE_HEALER,
            ROLE_HEALER,
            "nobody heals: the priest is shadow"
        );
        assert_eq!(queued.available_roles & ROLE_DAMAGE, ROLE_DAMAGE);
        assert_eq!(
            queued.dps_count, 1,
            "the offline mage is the one damage dealer"
        );
        assert_eq!(queued.player_count, 3);
    }

    /// A human queuing solo starts with queue priority and a bot without, so the bots that fill a
    /// human's queue never win a role from them.
    ///
    /// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::AddToQueue`
    /// (`playerInfo.hasQueuePriority = !leader->GetPlayerbotAI()`)
    #[cfg(feature = "playerbots")]
    #[test]
    fn a_human_queues_with_priority_and_a_bot_without() {
        let human = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let bot = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let (human_tx, _human_rx) = crate::session_channel::session_channel(0, "client");
        let (bot_tx, _bot_rx) = crate::session_channel::session_channel(0, "client");
        let mut online = HashMap::new();
        online.insert(human, online_player("Human", 0, 0, human_tx));
        let mut entry = online_player("Bot", 0, 0, bot_tx);
        entry.is_bot = true;
        online.insert(bot, entry);
        let registry = GroupRegistry::default();
        let classes = HashMap::new();
        let mut queue = crate::lfg::LfgQueue::default();
        for player in [human, bot] {
            super::handle_meetingstone_request(
                &mut queue,
                &registry,
                &online,
                (&classes, false),
                player,
                super::MeetingStoneRequest::Join {
                    area_id: 1581,
                    talent_tab: None,
                },
            );
        }
        let priority: Vec<(ObjectGuid, bool)> =
            queue.players().map(|p| (p.guid, p.has_priority)).collect();
        assert_eq!(priority, vec![(human, true), (bot, false)]);
    }

    /// The manager's read of the queue lists every solo-queued player with what it needs: side,
    /// bot or human, the area, the wait, and the continent of the graveyard (an instance's parent).
    #[cfg(feature = "playerbots")]
    #[test]
    fn the_lfg_snapshot_lists_who_waits_where() {
        let human = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let (human_tx, _human_rx) = crate::session_channel::session_channel(0, "client");
        let mut online = HashMap::new();
        online.insert(human, online_player("Human", 36, 1, human_tx));
        let mut queue = crate::lfg::LfgQueue::default();
        queue.add_player(crate::lfg::QueuedPlayer::new(human, 1, 1581, 1, None));
        let templates = HashMap::from([(
            36_u32,
            crate::entities::InstanceTemplate {
                parent: 0,
                level_min: 17,
                level_max: 26,
                max_players: 10,
                reset_delay: 0,
                ghost_entrance: crate::entities::Position {
                    map: 0,
                    zone: 0,
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    orientation: 0.0,
                },
            },
        )]);

        let rows =
            super::lfg_queue_snapshot(&queue, &GroupRegistry::default(), &online, &templates);

        assert_eq!(
            rows,
            vec![super::LfgQueueSnapshotRow {
                guid: human.raw(),
                alliance: true,
                is_bot: false,
                area_id: 1581,
                grouped: false,
                roles: crate::lfg::class_roles(1),
                time_in_lfg_ms: 0,
                grave_map_id: 0,
            }]
        );
    }

    /// The pair the matcher forms from two solo players re-enters the queue with its roles judged
    /// as any queued party's: under `LFG.Matchmaking` by each online member's talent tab. A
    /// protection warrior and a shadow priest leave the healer open and hold one damage slot.
    ///
    /// upstream: classic/src/game/LFG/LFGQueue.cpp `LFGQueue::Update` ("Pick first 2 players")
    /// → `LFGMgr::AddToQueue` → classic/src/game/Groups/Group.cpp `Group::CalculateLFGRoles`
    #[tokio::test]
    async fn a_matcher_formed_pair_is_queued_with_talent_roles_under_matchmaking() {
        use crate::lfg::{ROLE_DAMAGE, ROLE_HEALER, ROLE_TANK};
        let warrior = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let priest = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let (warrior_tx, _warrior_rx) = crate::session_channel::session_channel(0, "client");
        let (priest_tx, _priest_rx) = crate::session_channel::session_channel(0, "client");
        let mut online = HashMap::new();
        let mut entry = online_player("Warrior", 0, 0, warrior_tx);
        entry.class = 1;
        entry.lfg_talent_tab = 2;
        online.insert(warrior, entry);
        let mut entry = online_player("Priest", 0, 0, priest_tx);
        entry.class = 5;
        entry.lfg_talent_tab = 2;
        online.insert(priest, entry);
        let mut registry = GroupRegistry::default();
        let mut queue = crate::lfg::LfgQueue::default();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(1))
            .connect_lazy("postgres://harness:harness@127.0.0.1:1/harness")
            .expect("the harness database URL is a valid constant");
        let mut persists = super::GroupPersists::new();

        super::execute_lfg_actions(
            &mut queue,
            &mut registry,
            &online,
            &HashMap::new(),
            &pool,
            true,
            vec![crate::lfg::LfgAction::FormGroup {
                leader: warrior,
                member: priest,
                area_id: 718,
            }],
            &mut persists,
        );

        let group_id = registry.group_id_of(warrior).expect("the pair is grouped");
        let queued = queue.group(group_id).expect("and queued");
        assert_eq!(queued.available_roles & ROLE_TANK, 0, "the warrior tanks");
        assert_eq!(
            queued.available_roles & ROLE_HEALER,
            ROLE_HEALER,
            "nobody heals: the priest is shadow"
        );
        assert_eq!(queued.available_roles & ROLE_DAMAGE, ROLE_DAMAGE);
        assert_eq!(queued.dps_count, 1, "the shadow priest is damage");
    }

    /// A group the meeting-stone queue forms or fills reaches the maps' rosters, as an accepted
    /// invite's does — else its members' maps think them ungrouped (no party aura, no shared
    /// credit, and a bot never sees the human the queue grouped it with).
    ///
    /// upstream: classic/src/game/LFG/LFGQueue.cpp `LFGQueue::Update` / `FindRoleToGroup` →
    /// `Group::Create` / `Group::AddMember` (one shared `Group` every map reads)
    #[tokio::test]
    async fn a_queue_formed_and_filled_group_reaches_the_maps() {
        use super::super::{MapCommand, MapHandle, MapTickStats};
        let [leader, member, filler] =
            [1, 2, 3].map(|n| ObjectGuid::from_high_counter(HighGuid::Player, n));
        let mut online = HashMap::new();
        let mut keep = Vec::new();
        for (guid, name) in [(leader, "Leader"), (member, "Member"), (filler, "Filler")] {
            let (tx, rx) = crate::session_channel::session_channel(0, "client");
            keep.push(rx);
            online.insert(guid, online_player(name, 0, 0, tx));
        }
        let (tx, mut map_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut maps = HashMap::new();
        maps.insert(
            (0, 0),
            MapHandle {
                tx,
                tick_stats: MapTickStats::default(),
            },
        );
        let mut rosters = || {
            let mut out = Vec::new();
            while let Ok(cmd) = map_rx.try_recv() {
                if let MapCommand::SetGroupRoster { player, roster, .. } = cmd {
                    out.push((player, roster.len()));
                }
            }
            out.sort();
            out
        };
        let mut registry = GroupRegistry::default();
        let mut queue = crate::lfg::LfgQueue::default();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(1))
            .connect_lazy("postgres://harness:harness@127.0.0.1:1/harness")
            .expect("the harness database URL is a valid constant");
        let mut persists = super::GroupPersists::new();

        super::execute_lfg_actions(
            &mut queue,
            &mut registry,
            &online,
            &maps,
            &pool,
            false,
            vec![crate::lfg::LfgAction::FormGroup {
                leader,
                member,
                area_id: 1581,
            }],
            &mut persists,
        );
        assert_eq!(
            rosters(),
            vec![(leader, 1), (member, 1)],
            "both members of the formed pair are grouped on the map"
        );

        let group_id = registry.group_id_of(leader).expect("the pair is grouped");
        super::execute_lfg_actions(
            &mut queue,
            &mut registry,
            &online,
            &maps,
            &pool,
            false,
            vec![crate::lfg::LfgAction::FillGroup {
                group_id,
                player: filler,
            }],
            &mut persists,
        );
        assert_eq!(
            rosters(),
            vec![(leader, 2), (member, 2), (filler, 2)],
            "the filled member joins every member's map roster"
        );
    }

    /// A member leaving a queued party updates its size and tells the party; the last leave
    /// disbands it and takes it out of the queue.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (`GROUP_LEAVE &&
    /// IsInLFG()` → `PARTY_MEMBER_LEFT_LFG`, then `sLFGMgr.UpdateGroup(this, false, guid)`) and
    /// `Group::Disband` (`RemoveGroupFromQueue`, `SetQueue(0, NONE)` to each former member).
    #[test]
    fn leaving_and_disbanding_keep_the_lfg_queue_in_step() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (
            mut registry,
            online,
            [leader, second, third],
            [mut leader_rx, mut second_rx, mut third_rx],
        ) = party_at([(0, 0); 3]);
        let mut queue = crate::lfg::LfgQueue::default();
        let group_id = queue_group(&mut queue, &registry, leader, 3);

        super::handle_group_request_with_lfg(
            &mut registry,
            &mut queue,
            &online,
            &maps,
            &HashMap::new(),
            third,
            GroupRequest::Leave,
            &config,
        );
        assert!(queue.is_group_queued(group_id), "two members stay queued");
        assert_eq!(
            setqueues(&mut third_rx),
            vec![(0, wire::server::lfg::STATUS_NONE)]
        );
        assert_eq!(
            setqueues(&mut leader_rx),
            vec![(718, wire::server::lfg::STATUS_PARTY_MEMBER_LEFT_LFG)]
        );
        assert_eq!(
            setqueues(&mut second_rx),
            vec![(718, wire::server::lfg::STATUS_PARTY_MEMBER_LEFT_LFG)]
        );

        super::handle_group_request_with_lfg(
            &mut registry,
            &mut queue,
            &online,
            &maps,
            &HashMap::new(),
            second,
            GroupRequest::Leave,
            &config,
        );
        assert!(
            !queue.is_group_queued(group_id),
            "a disbanded party leaves the queue"
        );
        assert_eq!(
            setqueues(&mut second_rx),
            vec![(0, wire::server::lfg::STATUS_NONE)]
        );
        assert_eq!(
            setqueues(&mut leader_rx),
            vec![(0, wire::server::lfg::STATUS_NONE)]
        );
    }

    /// A kick takes the party out of the queue and queues the kicked member on their own; a leader
    /// who leaves takes the party out too.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` — the `GROUP_KICK &&
    /// IsInLFG()` arm (`PARTY_MEMBER_REMOVED_PARTY_REMOVED`, `RemoveGroupFromQueue`,
    /// `LOOKING_FOR_NEW_PARTY_IN_QUEUE`, `AddToQueue(player)`) and `if (leaderChanged)
    /// RemoveGroupFromQueue`.
    #[test]
    fn a_kick_or_a_leader_change_takes_the_party_out_of_the_queue() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, online, [leader, _, third], [_, mut second_rx, mut third_rx]) =
            party_at([(0, 0); 3]);
        let mut queue = crate::lfg::LfgQueue::default();
        let group_id = queue_group(&mut queue, &registry, leader, 3);

        super::handle_group_request_with_lfg(
            &mut registry,
            &mut queue,
            &online,
            &maps,
            &HashMap::new(),
            leader,
            GroupRequest::Kick { target: third },
            &config,
        );
        assert!(!queue.is_group_queued(group_id));
        assert_eq!(
            setqueues(&mut second_rx),
            vec![
                (0, wire::server::lfg::STATUS_PARTY_MEMBER_REMOVED),
                (0, wire::server::lfg::STATUS_LEAVE_QUEUE),
            ]
        );
        assert_eq!(
            setqueues(&mut third_rx),
            vec![(718, wire::server::lfg::STATUS_LOOKING_FOR_NEW_PARTY)]
        );

        // A fresh three-party queued again; this time the leader walks out.
        let (mut registry, online, [leader, ..], [_, mut second_rx, _]) = party_at([(0, 0); 3]);
        let mut queue = crate::lfg::LfgQueue::default();
        let group_id = queue_group(&mut queue, &registry, leader, 3);
        super::handle_group_request_with_lfg(
            &mut registry,
            &mut queue,
            &online,
            &maps,
            &HashMap::new(),
            leader,
            GroupRequest::Leave,
            &config,
        );
        assert!(
            !queue.is_group_queued(group_id),
            "a new leader is not queued"
        );
        assert_eq!(
            setqueues(&mut second_rx),
            vec![(0, wire::server::lfg::STATUS_LEAVE_QUEUE)]
        );
    }

    /// An invitee who accepts joins the queued party's count and leaves their own solo queue.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::AddMember` — the solo-queue removal
    /// (`RemovePlayerFromQueue`, `PLAYER_CLIENT_LEAVE` when the areas differ) and
    /// `sLFGMgr.UpdateGroup(this, true, guid)`.
    #[test]
    fn an_accepted_invite_joins_the_queued_party() {
        let maps: HashMap<(u32, u32), MapHandle> = HashMap::new();
        let config = ServerConfig::default();
        let (mut registry, mut online, [leader, ..], _rx) = party_at([(0, 0); 3]);
        let mut queue = crate::lfg::LfgQueue::default();
        let group_id = queue_group(&mut queue, &registry, leader, 3);
        let (tx, mut joiner_rx) = crate::session_channel::session_channel(0, "client");
        let joiner = ObjectGuid::from_high_counter(HighGuid::Player, 9);
        online.insert(joiner, online_player("Joiner", 0, 0, tx));
        queue.add_player(crate::lfg::QueuedPlayer::new(joiner, 1, 1581, 1, None));
        registry.invite(leader, "Leader", joiner);

        super::handle_group_request_with_lfg(
            &mut registry,
            &mut queue,
            &online,
            &maps,
            &HashMap::new(),
            joiner,
            GroupRequest::Accept,
            &config,
        );

        assert!(
            !queue.is_player_queued(joiner),
            "the joiner leaves the solo queue"
        );
        assert_eq!(
            setqueues(&mut joiner_rx),
            vec![(0, wire::server::lfg::STATUS_LEAVE_QUEUE)],
            "queued for another area, so they are told"
        );
        assert!(queue.is_group_queued(group_id));
        // A fifth member would complete it; four is still looking.
        assert!(
            !queue.update_group(group_id, 0, 0, 4),
            "the party already counts four"
        );
    }

    /// The cleared roster is a 24-byte frame: `uint64` x3, all zero.
    ///
    /// The port wrote only the 14 bytes the client actually parses (group type, own flags, member
    /// count, leader guid). That reads the same to a 1.12 client — it stops after the leader guid —
    /// but it is not the frame the reference emits, and the length is observable to anything that
    /// counts bytes (a proxy, a capture diff, the golden fixtures). A faithful port writes 24.
    ///
    /// Mutation: `vec![0u8; 14]` (or any other length) fails this test and only this test.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:456-458) and
    /// `Group::Disband` (:546-548) — `data.Initialize(SMSG_GROUP_LIST, 24); data << uint64(0) <<
    /// uint64(0) << uint64(0);`
    #[test]
    fn a_cleared_roster_is_three_zero_uint64s() {
        // Arrange: one online player to send it to.
        let (tx, mut rx) = crate::session_channel::session_channel(0, "client");
        let player = online_player("Leaver", 0, 0, tx);

        // Act
        super::send_cleared_group_list(&player);

        // Assert: the reference's exact frame — 24 zero bytes under SMSG_GROUP_LIST.
        let Ok(Outgoing::Packet { opcode, body }) = rx.try_recv() else {
            panic!("the leaver must be sent a cleared roster at all");
        };
        assert_eq!(opcode, crate::groups::SMSG_GROUP_LIST);
        assert_eq!(body, vec![0u8; 24], "uint64(0) x3");
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// `BattleGround::AddOrSetPlayerToCorrectBgGroup` and `m_bgRaids[PVP_TEAM_COUNT]`.
    #[test]
    fn battleground_raids_are_one_per_instance_and_faction_and_preserve_original_groups() {
        let first = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let original_leader = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let outsider = ObjectGuid::from_high_counter(HighGuid::Player, 3);
        let horde = ObjectGuid::from_high_counter(HighGuid::Player, 4);
        let other_instance = ObjectGuid::from_high_counter(HighGuid::Player, 5);
        let mut persisted = GroupRegistry::default();
        let original_id = persisted
            .create_lfg_party(original_leader, "Lead", outsider, "Outside")
            .expect("original party forms");
        let mut battlegrounds = BattlegroundGroups::default();

        let alliance_id = battlegrounds.join(77, true, first, "First", false);
        assert_eq!(
            battlegrounds.join(77, true, original_leader, "Lead", true),
            alliance_id
        );
        let horde_id = battlegrounds.join(77, false, horde, "Horde", false);
        let other_id = battlegrounds.join(78, true, other_instance, "Other", false);

        let raid = battlegrounds
            .registry()
            .group(alliance_id)
            .expect("alliance raid exists");
        assert_eq!(raid.kind, GroupKind::Raid);
        assert_eq!(raid.len(), 2);
        assert_eq!(raid.leader, original_leader);
        assert_ne!(alliance_id, horde_id);
        assert_ne!(alliance_id, other_id);
        assert_eq!(persisted.group_id_of(original_leader), Some(original_id));
        assert_eq!(persisted.group_id_of(outsider), Some(original_id));
        assert!(
            !persisted
                .group(original_id)
                .is_some_and(|g| g.is_member(first))
        );
    }

    /// A battleground group has a minimum size of one, and a relogger already on its roster is not
    /// inserted twice. upstream: `Group::GetMembersMinCount`'s battle-group arm plus
    /// `AddOrSetPlayerToCorrectBgGroup`'s `IsMember` branch.
    #[test]
    fn battleground_relog_is_idempotent_and_last_survivor_keeps_the_raid() {
        let first = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let second = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let mut battlegrounds = BattlegroundGroups::default();
        let id = battlegrounds.join(77, true, first, "First", false);
        battlegrounds.join(77, true, second, "Second", false);
        assert_eq!(battlegrounds.join(77, true, first, "First", false), id);
        assert_eq!(
            battlegrounds
                .registry()
                .group(id)
                .map(crate::groups::Group::len),
            Some(2)
        );

        let outcome = battlegrounds.leave(first).expect("first member leaves");

        assert!(!outcome.disbanded);
        assert_eq!(
            battlegrounds
                .registry()
                .group(id)
                .map(crate::groups::Group::len),
            Some(1)
        );
        assert!(battlegrounds.contains(second));
        let outcome = battlegrounds.leave(second).expect("last member leaves");
        assert!(outcome.disbanded);
        assert!(battlegrounds.registry().group(id).is_none());
    }

    #[test]
    fn only_current_group_operations_route_to_the_battleground_raid() {
        assert!(
            GroupRequest::SetLeader {
                target: ObjectGuid::default()
            }
            .uses_battleground_group()
        );
        assert!(
            GroupRequest::Chat {
                kind: super::GroupChatKind::RaidWarning,
                language: 0,
                message: String::new(),
            }
            .uses_battleground_group()
        );
        assert!(
            GroupRequest::Chat {
                kind: super::GroupChatKind::Battleground,
                language: 0,
                message: String::new(),
            }
            .uses_battleground_group()
        );
        assert!(
            !GroupRequest::Chat {
                kind: super::GroupChatKind::Party,
                language: 0,
                message: String::new(),
            }
            .uses_battleground_group()
        );
        assert!(
            !GroupRequest::Invite {
                target_name: String::new()
            }
            .uses_battleground_group()
        );
    }

    /// A ready check reaches the bots in the group: they have no session to receive the
    /// `MSG_RAID_READY_CHECK` prompt, so each bot member's map is handed it instead — and only the
    /// start (an answer is not a question) from a leader or assistant (the gate `fan_ready_check`
    /// applies).
    #[cfg(feature = "playerbots")]
    #[test]
    fn a_ready_check_start_reaches_each_bot_member() {
        use super::super::{MapCommand, MapHandle, MapTickStats};
        let (registry, mut online, [leader, bot, human], _rx) = party_at([(0, 0); 3]);
        if let Some(p) = online.get_mut(&bot) {
            p.is_bot = true;
        }
        let (tx, mut map_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut maps = HashMap::new();
        maps.insert(
            (0, 0),
            MapHandle {
                tx,
                tick_stats: MapTickStats::default(),
            },
        );
        let mut prompts = || {
            let mut out = Vec::new();
            while let Ok(cmd) = map_rx.try_recv() {
                if let MapCommand::DeliverBotReadyPrompt { bot, requester } = cmd {
                    out.push((bot, requester));
                }
            }
            out
        };

        super::forward_ready_prompt_to_bot_members(&registry, &online, &maps, leader, None);
        assert_eq!(
            prompts(),
            vec![(bot, leader)],
            "only the bot member is handed the prompt"
        );

        super::forward_ready_prompt_to_bot_members(&registry, &online, &maps, human, Some(1));
        assert!(prompts().is_empty(), "an answer is not a prompt");

        super::forward_ready_prompt_to_bot_members(&registry, &online, &maps, human, None);
        assert!(
            prompts().is_empty(),
            "a plain member cannot start a ready check"
        );
    }
}

#[cfg(test)]
mod persist_tests {
    use super::*;

    /// `settle_group_persist` is the ordering `group_instance`'s foreign key needs: the
    /// `player_group` row must be committed before anything references it.
    ///
    /// The task here sets a flag the assert reads, so "the handle was awaited" is observable rather
    /// than assumed — a settle that returned without waiting would leave it false. Awaiting also
    /// has to REMOVE the handle: a `JoinHandle` polled twice panics, so leaving it in the map would
    /// turn a second dungeon entry by the same party into a crash.
    ///
    /// Mutation-checked: make `settle_group_persist` `pending.get(&group_id)` without awaiting and
    /// the flag assert fails; make it await without removing and the drain assert fails.
    ///
    /// upstream: `Group::Create` (`Group.cpp:123`) writes the `groups` row synchronously, before
    /// `Group::BindToInstance` (:1458) can reference it — there is no window there to reproduce.
    #[tokio::test]
    async fn settling_a_group_persist_waits_for_it_and_drops_the_handle() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let committed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&committed);
        let mut pending: GroupPersists = HashMap::new();
        pending.insert(
            7,
            tokio::spawn(async move {
                tokio::task::yield_now().await;
                flag.store(true, Ordering::SeqCst);
            }),
        );

        settle_group_persist(&mut pending, 7).await;

        assert!(
            committed.load(Ordering::SeqCst),
            "the bind path must not run before the player_group row is written"
        );
        assert!(
            !pending.contains_key(&7),
            "the handle is dropped once awaited — polling a JoinHandle twice panics"
        );
        // A group with nothing in flight is the common case and must not block or panic.
        settle_group_persist(&mut pending, 7).await;
        settle_group_persist(&mut pending, 99).await;
    }

    /// The map cannot grow without bound on a server whose parties never enter an instance:
    /// finished handles are pruned, unfinished ones are kept so a later entry can still wait.
    ///
    /// Mutation-checked: invert the `retain` predicate and both asserts fail.
    #[tokio::test]
    async fn finished_persists_are_pruned_and_in_flight_ones_kept() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let mut pending: GroupPersists = HashMap::new();
        let done = tokio::spawn(async {});
        // Let it actually finish before pruning, or the test pins nothing.
        assert!(done.await.is_ok());
        pending.insert(1, tokio::spawn(async {}));
        pending.insert(
            2,
            tokio::spawn(async move {
                let _ = rx.await;
            }),
        );
        tokio::task::yield_now().await;

        prune_group_persists(&mut pending);

        assert!(!pending.contains_key(&1), "a finished persist is dropped");
        assert!(pending.contains_key(&2), "an in-flight one is kept");
        drop(tx);
    }
}
