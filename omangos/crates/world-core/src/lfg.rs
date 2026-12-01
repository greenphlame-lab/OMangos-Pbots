//! Looking-for-group meeting-stone queue: the role model and the role-based matcher.
//!
//! upstream: classic/src/game/LFG/{LFGMgr,LFGQueue,LFGDefines}.{h,cpp}. A player (or a party's
//! leader) clicks a meeting stone to queue for that stone's area. The queue periodically matches
//! queued solo players into five-person groups by area + team, honouring class role priority, and
//! fills partially-formed groups with the roles they still need.
//!
//! This module is the pure core (queue state + role math + the matcher); it is owned by the world
//! registry (cross-map, like [`groups`](crate::groups)) and its [`LfgQueue::update`] returns the
//! [`LfgAction`]s the world loop carries out (creating groups, sending packets). It deliberately
//! holds no async, no DB, and no packet plumbing so the matching logic can be unit-tested.

use std::collections::BTreeMap;

use shared::ObjectGuid;

use shared::lfg_roles::{PRIORITY_NONE, role_priority};
pub use shared::lfg_roles::{
    ROLE_DAMAGE, ROLE_HEALER, ROLE_TANK, class_roles, highest_talent_tab, talent_roles,
};

/// The roles tested, in fill order. upstream: `LFGQueue.cpp` `PotentialRoles`.
const POTENTIAL_ROLES: [u8; 3] = [ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE];

/// A full group. upstream: `LFGQueue::m_groupSize`.
const MAX_GROUP_SIZE: u32 = 5;
/// At most three damage dealers per group. upstream: `LFGMgr::GetMaximumDPSSlots`.
const MAX_DPS_SLOTS: u32 = 3;
/// After 30 minutes in queue a player gains time priority. upstream: `LFGQueue::Update`.
const QUEUE_PRIORITY_MS: u32 = 30 * 60 * 1000;
/// A waiting group is re-notified every 5 minutes. upstream: the `groupTimer` reset.
const GROUP_BROADCAST_MS: u32 = 5 * 60 * 1000;

/// One roster member as the group role calculation sees them: their class (which ranks them
/// against the rest of the party) and the roles they may take.
/// upstream: `Group::CalculateLFGRoles`'s per-member `playerClass` / `lfgRole`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberRoles {
    /// The member's class, `0` when it cannot be resolved (`GetPlayerClassByGUID`'s miss).
    pub class: u8,
    /// The roles the member may fill.
    pub roles: u8,
}

impl MemberRoles {
    /// A member as upstream judges them: an online member under `LFG.Matchmaking` by the talent
    /// tab they lean on (`talent_tab`), everyone else — offline, or matchmaking off — by every
    /// role their class can fill.
    /// upstream: `Group::CalculateLFGRoles` — `if (member && CONFIG_BOOL_LFG_MATCHMAKING)
    /// CalculateTalentRoles(member) else CalculateRoles(playerClass)`.
    #[must_use]
    pub fn of(class: u8, talent_tab: Option<u32>) -> Self {
        Self {
            class,
            roles: match talent_tab {
                Some(tab) => talent_roles(class, tab),
                None => class_roles(class),
            },
        }
    }
}

/// The open roles and dps count for a party queuing as a group: each member claims the highest-
/// priority role it can that is still open, losing ties to an unprocessed member with strictly
/// higher class priority. Every roster member counts, offline ones included. Returns
/// `(available_roles, dps_count)`. upstream: `Group::CalculateLFGRoles` + `Group::FillPremadeLFG`.
#[must_use]
pub fn calculate_group_roles(members: &[MemberRoles]) -> (u8, u32) {
    let member_classes: Vec<u8> = members.iter().map(|member| member.class).collect();
    let member_classes = member_classes.as_slice();
    let mut available = ROLE_TANK | ROLE_DAMAGE | ROLE_HEALER;
    let mut dps_count = 0_u32;
    let mut processed = vec![false; member_classes.len()];
    for (idx, member) in members.iter().enumerate() {
        let roles = member.roles;
        for &role in &POTENTIAL_ROLES {
            if roles & role == 0 || available & role != role {
                continue;
            }
            if fill_premade_role(
                member_classes,
                &mut processed,
                idx,
                role,
                &mut available,
                &mut dps_count,
            ) {
                break;
            }
        }
    }
    (available, dps_count)
}

/// Grants `member_classes[idx]` the `role` unless another not-yet-allocated member has strictly
/// higher class priority for it, claiming the slot on success. upstream: `Group::FillPremadeLFG`.
fn fill_premade_role(
    member_classes: &[u8],
    processed: &mut [bool],
    idx: usize,
    role: u8,
    available: &mut u8,
    dps_count: &mut u32,
) -> bool {
    let priority = role_priority(member_classes.get(idx).copied().unwrap_or(0), role);
    for (other, &other_class) in member_classes.iter().enumerate() {
        if other == idx || processed.get(other).copied().unwrap_or(false) {
            continue;
        }
        if priority < role_priority(other_class, role) {
            return false;
        }
    }
    match role {
        ROLE_TANK => *available &= !ROLE_TANK,
        ROLE_HEALER => *available &= !ROLE_HEALER,
        ROLE_DAMAGE if *dps_count < MAX_DPS_SLOTS => {
            *dps_count += 1;
            if *dps_count >= MAX_DPS_SLOTS {
                *available &= !ROLE_DAMAGE;
            }
        }
        _ => {}
    }
    if let Some(slot) = processed.get_mut(idx) {
        *slot = true;
    }
    true
}

/// A solo player waiting in the queue. upstream: `LFGPlayerQueueInfo`.
#[derive(Clone, Debug)]
pub struct QueuedPlayer {
    /// The player.
    pub guid: ObjectGuid,
    /// `HORDE`/`ALLIANCE` — only same-team players are matched together.
    pub team: u32,
    /// The meeting stone's area the player queued for.
    pub area_id: u32,
    /// The player's class (drives the role mask + priority).
    pub class: u8,
    /// The roles this player can fill ([`class_roles`]).
    pub role_mask: u8,
    /// Milliseconds spent in the queue (drives time priority).
    pub time_in_lfg_ms: u32,
    /// Whether the player has earned queue (time) priority. upstream: `hasQueuePriority`.
    pub has_priority: bool,
}

impl QueuedPlayer {
    /// A freshly-queued solo player of `class` for `area_id` on `team`.
    ///
    /// `talent_tab` is `Some(tab)` when `LFG.Matchmaking` is on, and narrows the player to the one
    /// role their spec actually plays; `None` offers every role the class can fill.
    /// upstream: `LFGMgr::AddToQueue`'s `if (CONFIG_BOOL_LFG_MATCHMAKING)
    /// CalculateTalentRoles(leader) else CalculateRoles(class)`
    #[must_use]
    pub fn new(
        guid: ObjectGuid,
        team: u32,
        area_id: u32,
        class: u8,
        talent_tab: Option<u32>,
    ) -> Self {
        Self {
            guid,
            team,
            area_id,
            class,
            role_mask: match talent_tab {
                Some(tab) => talent_roles(class, tab),
                None => class_roles(class),
            },
            time_in_lfg_ms: 0,
            has_priority: false,
        }
    }
}

/// A partially-formed group looking for more members. upstream: `LFGGroupQueueInfo`.
#[derive(Clone, Debug)]
pub struct QueuedGroup {
    /// The group id (in the group registry).
    pub group_id: u32,
    /// The roles still open (bits cleared as they are filled). upstream: `availableRoles`.
    pub available_roles: u8,
    /// Damage dealers already in the group (capped at [`MAX_DPS_SLOTS`]).
    pub dps_count: u32,
    /// The group's team.
    pub team: u32,
    /// The area the group is queued for.
    pub area_id: u32,
    /// Current member count (the group is removed from the queue at [`MAX_GROUP_SIZE`]).
    pub player_count: u32,
    /// Milliseconds until the next "still waiting" broadcast. upstream: `groupTimer`.
    pub group_timer_ms: u32,
}

/// One outcome of a matcher tick, for the world loop to carry out (create groups / send packets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LfgAction {
    /// A solo player filled a role the group still needed: add them to the group and broadcast
    /// `SMSG_MEETINGSTONE_MEMBER_ADDED`. upstream: `FindRoleToGroup`'s tail.
    FillGroup {
        /// The group to add to.
        group_id: u32,
        /// The player who is joining.
        player: ObjectGuid,
    },
    /// Form a fresh two-person LFG group from two solo players queued for `area_id`, then re-queue
    /// it as a group seeking the rest. upstream: the "pick first 2 players" branch.
    FormGroup {
        /// The group leader (the lowest-guid queued player).
        leader: ObjectGuid,
        /// The first other same-area, same-team player.
        member: ObjectGuid,
        /// The area both queued for (the new group re-enters the queue for it).
        area_id: u32,
    },
    /// A waiting group passed another 5-minute mark: broadcast `SMSG_MEETINGSTONE_IN_PROGRESS`.
    /// upstream: the `groupTimer` reset branch.
    GroupStillWaiting {
        /// The still-waiting group.
        group_id: u32,
    },
    /// A group filled to five and left the queue: broadcast `SMSG_MEETINGSTONE_COMPLETE` then
    /// `SMSG_MEETINGSTONE_SETQUEUE` with `NONE`. upstream: `RemoveGroupFromQueue` `GROUP_SYSTEM_LEAVE`.
    GroupComplete {
        /// The now-complete group.
        group_id: u32,
    },
}

/// The cross-map looking-for-group queue. upstream: `LFGQueue`.
#[derive(Default)]
pub struct LfgQueue {
    /// Solo players, ordered by guid so the matcher picks a deterministic (lowest-guid) leader.
    players: BTreeMap<ObjectGuid, QueuedPlayer>,
    /// Partially-formed groups, by group id.
    groups: BTreeMap<u32, QueuedGroup>,
}

impl LfgQueue {
    /// Queues a solo player (replacing any prior entry for the same guid). upstream:
    /// `LFGQueue::AddPlayer`.
    pub fn add_player(&mut self, player: QueuedPlayer) {
        self.players.insert(player.guid, player);
    }

    /// Queues a (partially-formed) group. upstream: `LFGQueue::AddGroup`.
    pub fn add_group(&mut self, group: QueuedGroup) {
        self.groups.insert(group.group_id, group);
    }

    /// Removes a solo player from the queue, returning whether one was present. upstream:
    /// `LFGQueue::RemovePlayerFromQueue`.
    pub fn remove_player(&mut self, guid: ObjectGuid) -> bool {
        self.players.remove(&guid).is_some()
    }

    /// Removes a group from the queue, returning whether one was present. upstream:
    /// `LFGQueue::RemoveGroupFromQueue`.
    pub fn remove_group(&mut self, group_id: u32) -> bool {
        self.groups.remove(&group_id).is_some()
    }

    /// Whether the player is queued solo. upstream: `LFGQueue::IsPlayerInQueue`.
    #[must_use]
    pub fn is_player_queued(&self, guid: ObjectGuid) -> bool {
        self.players.contains_key(&guid)
    }

    /// Whether the group is queued. upstream: `LFGQueue::IsGroupInQueue`.
    #[must_use]
    pub fn is_group_queued(&self, group_id: u32) -> bool {
        self.groups.contains_key(&group_id)
    }

    /// The area a solo-queued player is waiting in. upstream: `LFGPlayerQueueInfo::areaId`.
    #[must_use]
    pub fn player_area(&self, guid: ObjectGuid) -> Option<u32> {
        self.players.get(&guid).map(|player| player.area_id)
    }

    /// Re-reads a queued group's open roles, damage count and size after its roster changed.
    /// Nothing changes when the size is the same; a group that reached five leaves the queue, and
    /// `true` says so (the caller tells the party it is complete). The group keeps its team, area
    /// and "still waiting" timer: upstream copies a fresh `LFGGroupQueueInfo` over the whole entry
    /// and so overwrites those with uninitialized fields, `UPSTREAM_BUGS.md` (the LFG roster update
    /// overwrites a queued group's area and team).
    /// upstream: `LFGQueue::UpdateGroup` (fed by `LFGMgr::UpdateGroup` → `Group::CalculateLFGRoles`).
    pub fn update_group(
        &mut self,
        group_id: u32,
        available_roles: u8,
        dps_count: u32,
        player_count: u32,
    ) -> bool {
        let Some(group) = self.groups.get_mut(&group_id) else {
            return false; // already removed
        };
        if group.player_count == player_count {
            return false;
        }
        group.available_roles = available_roles;
        group.dps_count = dps_count;
        group.player_count = player_count;
        if player_count >= MAX_GROUP_SIZE {
            self.groups.remove(&group_id);
            return true;
        }
        false
    }

    /// A queued group's entry, if it is queued.
    #[must_use]
    pub fn group(&self, group_id: u32) -> Option<&QueuedGroup> {
        self.groups.get(&group_id)
    }

    /// The area a queued group is waiting in, for the `INFO` reply. upstream: `Group::GetLFGAreaId`.
    #[must_use]
    pub fn group_area(&self, group_id: u32) -> Option<u32> {
        self.groups.get(&group_id).map(|group| group.area_id)
    }

    /// Every solo-queued player, lowest guid first — the population manager's LFG-fill reads who is
    /// waiting where. upstream: `LFGQueue::m_queuedPlayers` (`GetPlayerQueueInfo` in
    /// `RandomPlayerbotMgr::CheckLfgQueue`).
    pub fn players(&self) -> impl Iterator<Item = &QueuedPlayer> {
        self.players.values()
    }

    /// Every queued group, by group id. upstream: `LFGQueue::m_queuedGroups` (`GetGroupQueueInfo`
    /// in `RandomPlayerbotMgr::CheckLfgQueue`).
    pub fn groups(&self) -> impl Iterator<Item = &QueuedGroup> {
        self.groups.values()
    }

    /// Whether anything is queued (the world loop can skip ticking an empty queue).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.players.is_empty() && self.groups.is_empty()
    }

    /// Advances the queue by `dt_ms`, returning the actions to carry out. Ticks player timers,
    /// fills open group roles from solo players, and forms a new group when five players are
    /// waiting.
    ///
    /// `matchmaking_timeout_ms` is `Some` only when `LFG.Matchmaking` is on: a player who has waited
    /// that long has their spec-narrowed role mask widened back to their full class roles.
    ///
    /// upstream: `LFGQueue::Update` (one pass, minus the 500ms thread sleep).
    pub fn update(&mut self, dt_ms: u32, matchmaking_timeout_ms: Option<u32>) -> Vec<LfgAction> {
        let mut actions = Vec::new();

        // Tick every solo player's queue time; 30 minutes grants time priority.
        for player in self.players.values_mut() {
            player.time_in_lfg_ms = player.time_in_lfg_ms.saturating_add(dt_ms);
            // `LFG.MatchmakingTimer`: a spec-narrowed player who has waited this long is widened
            // back to every role their class can fill, so a holy priest is not left in the queue
            // forever because the only groups forming want damage.
            // upstream: `LFGQueue::Update` — `if (CONFIG_BOOL_LFG_MATCHMAKING &&
            // timeInLFG >= CONFIG_UINT32_LFG_MATCHMAKING_TIMER * IN_MILLISECONDS)
            // { rolePriority.clear(); CalculateRoles(playerClass); }`
            if let Some(widen_after_ms) = matchmaking_timeout_ms
                && player.time_in_lfg_ms >= widen_after_ms
            {
                player.role_mask = class_roles(player.class);
            }
            if player.time_in_lfg_ms >= QUEUE_PRIORITY_MS {
                player.has_priority = true;
            }
        }

        self.fill_groups(dt_ms, &mut actions);
        self.form_new_group(&mut actions);
        actions
    }

    /// Fills each queued group with solo players whose role it still needs, then advances each
    /// group's "still waiting" timer. At most one group is completed (and removed) per tick.
    fn fill_groups(&mut self, dt_ms: u32, actions: &mut Vec<LfgAction>) {
        let group_ids: Vec<u32> = self.groups.keys().copied().collect();
        for group_id in group_ids {
            let Some(group) = self.groups.get(&group_id) else {
                continue;
            };
            let (team, area) = (group.team, group.area_id);
            // Snapshot the candidate players; `find_role_to_group` removes them as they are taken.
            let candidates: Vec<ObjectGuid> = self.players.keys().copied().collect();
            for candidate in candidates {
                if self
                    .groups
                    .get(&group_id)
                    .is_none_or(|g| g.player_count >= MAX_GROUP_SIZE)
                {
                    break;
                }
                let Some(player) = self.players.get(&candidate) else {
                    continue;
                };
                if player.team != team || player.area_id != area {
                    continue;
                }
                let role_mask = player.role_mask;
                for &role in &POTENTIAL_ROLES {
                    if role_mask & role == 0 {
                        continue;
                    }
                    let needed = self
                        .groups
                        .get(&group_id)
                        .is_some_and(|g| g.available_roles & role == role);
                    if needed && self.find_role_to_group(candidate, group_id, role) {
                        actions.push(LfgAction::FillGroup {
                            group_id,
                            player: candidate,
                        });
                        break;
                    }
                }
            }
            // A group that just filled leaves the queue; only one completes per tick (upstream
            // breaks the group loop after removing a full group).
            if self
                .groups
                .get(&group_id)
                .is_some_and(|g| g.player_count >= MAX_GROUP_SIZE)
            {
                self.groups.remove(&group_id);
                actions.push(LfgAction::GroupComplete { group_id });
                break;
            }
            if let Some(group) = self.groups.get_mut(&group_id) {
                if group.group_timer_ms <= dt_ms {
                    group.group_timer_ms = GROUP_BROADCAST_MS;
                    actions.push(LfgAction::GroupStillWaiting { group_id });
                } else {
                    group.group_timer_ms -= dt_ms;
                }
            }
        }
    }

    /// Whether `player` wins `role` for the group over the other queued players, and if so claims
    /// the role: updates the group's open roles / dps count and removes the player from the queue.
    /// upstream: `LFGQueue::FindRoleToGroup`.
    fn find_role_to_group(&mut self, player: ObjectGuid, group_id: u32, role: u8) -> bool {
        let Some(candidate) = self.players.get(&player) else {
            return false;
        };
        let (area, team, time, class, queue_priority) = (
            candidate.area_id,
            candidate.team,
            candidate.time_in_lfg_ms,
            candidate.class,
            candidate.has_priority,
        );
        // upstream narrows the role priority to a bool (has-any-priority for this role), so the
        // arbitration only asks "does this class naturally fill the role", not how strongly.
        let class_priority = role_priority(class, role) != PRIORITY_NONE;
        for (other_guid, other) in &self.players {
            if *other_guid == player {
                continue;
            }
            if other.area_id != area || other.team != team {
                continue;
            }
            if other.role_mask & role != role {
                continue;
            }
            let other_class_priority = role_priority(other.class, role) != PRIORITY_NONE;
            let other_longer = other.time_in_lfg_ms > time;
            // Another player naturally fills the role and we do not — they win it.
            if other_class_priority && !class_priority {
                return false;
            }
            // They have time priority and have waited longer — they are ahead.
            if other.has_priority && other_longer {
                return false;
            }
            // We lack time priority and they have waited longer — they are ahead.
            if !queue_priority && other_longer {
                return false;
            }
        }
        let Some(group) = self.groups.get_mut(&group_id) else {
            return false;
        };
        match role {
            ROLE_TANK => group.available_roles &= !ROLE_TANK,
            ROLE_HEALER => group.available_roles &= !ROLE_HEALER,
            ROLE_DAMAGE => {
                if group.dps_count < MAX_DPS_SLOTS {
                    group.dps_count += 1;
                    if group.dps_count >= MAX_DPS_SLOTS {
                        group.available_roles &= !ROLE_DAMAGE;
                    }
                }
            }
            _ => return false,
        }
        group.player_count += 1;
        self.players.remove(&player);
        true
    }

    /// When five solo players are queued, forms a new two-person group from the lowest-guid leader
    /// and the first other same-area, same-team player; the world loop creates the real group and
    /// re-queues it. upstream: the "Pick first 2 players and form group" branch.
    fn form_new_group(&mut self, actions: &mut Vec<LfgAction>) {
        // Counts stay in usize space; the u32 group-size constant widens losslessly for comparison.
        let full_group = MAX_GROUP_SIZE as usize;
        if self.players.len() < full_group {
            return;
        }
        let Some((&leader, leader_info)) = self.players.iter().next() else {
            return;
        };
        let (area, team) = (leader_info.area_id, leader_info.team);
        let member = self
            .players
            .iter()
            .find(|(guid, info)| **guid != leader && info.area_id == area && info.team == team)
            .map(|(guid, _)| *guid);
        // upstream needs four other players in the leader's area to commit to forming the pair.
        let same_area = self
            .players
            .values()
            .filter(|info| info.guid != leader && info.area_id == area && info.team == team)
            .count();
        if same_area < full_group - 1 {
            return;
        }
        if let Some(member) = member {
            self.players.remove(&leader);
            self.players.remove(&member);
            actions.push(LfgAction::FormGroup {
                leader,
                member,
                area_id: area,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::lfg_roles::{
        CLASS_DRUID, CLASS_HUNTER, CLASS_MAGE, CLASS_PRIEST, CLASS_WARRIOR, PRIORITY_HIGH,
        PRIORITY_LOW, PRIORITY_NORMAL,
    };

    fn guid(n: u64) -> ObjectGuid {
        ObjectGuid::from_raw(n)
    }

    #[test]
    fn class_roles_match_the_upstream_table() {
        assert_eq!(class_roles(CLASS_WARRIOR), ROLE_TANK | ROLE_DAMAGE);
        assert_eq!(
            class_roles(CLASS_DRUID),
            ROLE_TANK | ROLE_DAMAGE | ROLE_HEALER
        );
        assert_eq!(class_roles(CLASS_PRIEST), ROLE_DAMAGE | ROLE_HEALER);
        assert_eq!(class_roles(CLASS_MAGE), ROLE_DAMAGE);
        assert_eq!(class_roles(0), 0, "unknown class fills nothing");
    }

    #[test]
    fn role_priority_matches_the_upstream_table() {
        assert_eq!(role_priority(CLASS_WARRIOR, ROLE_TANK), PRIORITY_HIGH);
        assert_eq!(role_priority(CLASS_DRUID, ROLE_TANK), PRIORITY_NORMAL);
        assert_eq!(role_priority(CLASS_PRIEST, ROLE_HEALER), PRIORITY_HIGH);
        assert_eq!(role_priority(CLASS_PRIEST, ROLE_DAMAGE), PRIORITY_LOW);
        assert_eq!(role_priority(CLASS_HUNTER, ROLE_TANK), PRIORITY_NONE);
    }

    #[test]
    fn group_role_calc_assigns_tank_heal_and_dps() {
        // Arrange: warrior (tank), priest (heal), and two mages (dps).
        let (available, dps) = calculate_group_roles(
            &[CLASS_WARRIOR, CLASS_PRIEST, CLASS_MAGE, CLASS_MAGE]
                .map(|c| MemberRoles::of(c, None)),
        );

        // Assert: tank + healer claimed (cleared), dps still open at 2 of 3.
        assert_eq!(available & ROLE_TANK, 0, "warrior took tank");
        assert_eq!(available & ROLE_HEALER, 0, "priest took healer");
        assert_eq!(available & ROLE_DAMAGE, ROLE_DAMAGE, "dps still open (2/3)");
        assert_eq!(dps, 2);
    }

    /// Under matchmaking an online member is judged by their talents: a shadow priest (tab 2)
    /// takes a damage slot and leaves the healer open, where a class-only reading would have
    /// claimed the healer for them.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::CalculateLFGRoles` →
    /// classic/src/game/LFG/LFGMgr.cpp `LFGMgr::CalculateTalentRoles`.
    #[test]
    fn group_role_calc_reads_an_online_members_talents_under_matchmaking() {
        let (by_class, _) = calculate_group_roles(&[MemberRoles::of(CLASS_PRIEST, None)]);
        assert_eq!(by_class & ROLE_HEALER, 0, "a priest by class heals");

        let (by_talent, dps) = calculate_group_roles(&[MemberRoles::of(CLASS_PRIEST, Some(2))]);
        assert_eq!(
            by_talent & ROLE_HEALER,
            ROLE_HEALER,
            "a shadow priest leaves the healer open"
        );
        assert_eq!(dps, 1);
    }

    #[test]
    fn five_solo_players_in_one_area_form_a_group() {
        // Arrange: five same-area, same-team players (guids 1..=5).
        let mut queue = LfgQueue::default();
        for n in 1..=5 {
            queue.add_player(QueuedPlayer::new(guid(n), 0, 100, CLASS_WARRIOR, None));
        }

        // Act
        let actions = queue.update(0, None);

        // Assert: the lowest-guid leader pairs with the next player for area 100.
        assert_eq!(
            actions,
            vec![LfgAction::FormGroup {
                leader: guid(1),
                member: guid(2),
                area_id: 100,
            }]
        );
        assert!(!queue.is_player_queued(guid(1)));
        assert!(!queue.is_player_queued(guid(2)));
        assert!(queue.is_player_queued(guid(3)), "the rest stay queued");
    }

    #[test]
    fn fewer_than_five_in_the_area_does_not_form_a_group() {
        // Arrange: five players but only four share the leader's area.
        let mut queue = LfgQueue::default();
        for n in 1..=4 {
            queue.add_player(QueuedPlayer::new(guid(n), 0, 100, CLASS_MAGE, None));
        }
        queue.add_player(QueuedPlayer::new(guid(5), 0, 999, CLASS_MAGE, None));

        // Act
        let actions = queue.update(0, None);

        // Assert
        assert!(actions.is_empty());
        assert!(queue.is_player_queued(guid(1)));
    }

    #[test]
    fn a_solo_healer_fills_a_group_that_needs_one() {
        // Arrange: a group still missing a healer, and a solo priest in the same area/team.
        let mut queue = LfgQueue::default();
        queue.add_group(QueuedGroup {
            group_id: 7,
            available_roles: ROLE_HEALER | ROLE_DAMAGE,
            dps_count: 1,
            team: 0,
            area_id: 100,
            player_count: 2,
            group_timer_ms: GROUP_BROADCAST_MS,
        });
        queue.add_player(QueuedPlayer::new(guid(1), 0, 100, CLASS_PRIEST, None));

        // Act
        let actions = queue.update(0, None);

        // Assert: the priest is pulled into the group as its healer.
        assert!(actions.contains(&LfgAction::FillGroup {
            group_id: 7,
            player: guid(1),
        }));
        assert!(!queue.is_player_queued(guid(1)));
    }

    #[test]
    fn the_fifth_member_completes_and_dequeues_the_group() {
        // Arrange: a group of four needing one last dps, and a solo mage in the same area/team.
        let mut queue = LfgQueue::default();
        queue.add_group(QueuedGroup {
            group_id: 9,
            available_roles: ROLE_DAMAGE,
            dps_count: 2,
            team: 0,
            area_id: 100,
            player_count: 4,
            group_timer_ms: GROUP_BROADCAST_MS,
        });
        queue.add_player(QueuedPlayer::new(guid(1), 0, 100, CLASS_MAGE, None));

        // Act
        let actions = queue.update(0, None);

        // Assert: the mage fills the slot and the now-full group leaves the queue.
        assert!(actions.contains(&LfgAction::FillGroup {
            group_id: 9,
            player: guid(1),
        }));
        assert!(actions.contains(&LfgAction::GroupComplete { group_id: 9 }));
        assert!(!queue.is_group_queued(9));
    }

    /// A roster change re-reads the group's roles and size but keeps its area, team and timer;
    /// a group that reaches five leaves the queue.
    /// upstream: classic/src/game/LFG/LFGQueue.cpp `LFGQueue::UpdateGroup`.
    #[test]
    fn a_roster_change_updates_the_queued_group() {
        let mut queue = LfgQueue::default();
        queue.add_group(QueuedGroup {
            group_id: 7,
            available_roles: ROLE_TANK | ROLE_HEALER | ROLE_DAMAGE,
            dps_count: 1,
            team: 1,
            area_id: 718,
            player_count: 2,
            group_timer_ms: 1234,
        });

        assert!(!queue.update_group(7, ROLE_HEALER | ROLE_DAMAGE, 2, 3));
        let group = queue.groups.get(&7).expect("still queued");
        assert_eq!(
            (group.player_count, group.available_roles, group.dps_count),
            (3, ROLE_HEALER | ROLE_DAMAGE, 2)
        );
        assert_eq!(
            (group.team, group.area_id, group.group_timer_ms),
            (1, 718, 1234)
        );

        assert!(
            queue.update_group(7, 0, 3, 5),
            "five members complete the group"
        );
        assert!(!queue.is_group_queued(7));
        assert!(
            !queue.update_group(7, 0, 3, 4),
            "a removed group is left alone"
        );
    }

    #[test]
    fn a_waiting_group_is_renotified_after_five_minutes() {
        // Arrange: a lonely group whose 5-minute timer is about to expire and no candidates.
        let mut queue = LfgQueue::default();
        queue.add_group(QueuedGroup {
            group_id: 3,
            available_roles: ROLE_TANK,
            dps_count: 3,
            team: 0,
            area_id: 100,
            player_count: 4,
            group_timer_ms: 1000,
        });

        // Act: advance two seconds (past the 1s remaining).
        let actions = queue.update(2000, None);

        // Assert
        assert_eq!(actions, vec![LfgAction::GroupStillWaiting { group_id: 3 }]);
    }
}
