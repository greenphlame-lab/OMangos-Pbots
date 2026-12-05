//! Arathi Basin match rules: the node-capture state machine that owns the five capture nodes and
//! the two teams' resource pools, independent of the engine wiring (which drives it from the
//! battleground instance — the banner gameobjects, the world-state scoreboard, the honor/reputation
//! rewards, the graveyard links, and the match-end port-out).
//!
//! Each node cycles **neutral → contested → occupied**. Clicking a banner of a node you do not own
//! assaults it (a 1-minute contest timer); when the timer elapses the node is captured. Occupied
//! nodes tick resources into the owning team's pool at a rate that scales with how many nodes the
//! team holds; the first team to [`MAX_TEAM_SCORE`] resources wins.
//!
//! upstream: `classic/src/game/BattleGround/BattleGroundAB.cpp` (`BattleGroundAB`).

use shared::ObjectGuid;

use crate::bg_wsg::Team;

/// Resources needed to win. upstream: `BG_AB_MAX_TEAM_SCORE`.
pub const MAX_TEAM_SCORE: u32 = 2000;
/// Resource total past which the one-time near-victory warning fires. upstream:
/// `BG_AB_WARNING_NEAR_VICTORY_SCORE`.
pub const WARNING_NEAR_VICTORY_SCORE: u32 = 1800;
/// Milliseconds a node stays contested before it is captured. upstream: `BG_AB_FLAG_CAPTURING_TIME`.
pub const FLAG_CAPTURING_TIME: u32 = 60_000;
/// Milliseconds between a node's status change and its physical banner swapping in. upstream: the
/// `3000` delay queued by `DoUpdateBanner`.
pub const BANNER_DELAY: u32 = 3_000;

/// Resources awarded each honor tick → one kill's worth of bonus honor. upstream:
/// `BG_AB_NORMAL_HONOR_INTERVAL`.
pub const NORMAL_HONOR_INTERVAL: u32 = 260;
/// Resources awarded each reputation tick. upstream: `BG_AB_NORMAL_REPUTATION_INTERVAL`.
pub const NORMAL_REPUTATION_INTERVAL: u32 = 160;
/// Resources between honor ticks during the Arathi Basin Call to Arms weekend. upstream:
/// `BG_AB_WEEKEND_HONOR_INTERVAL`.
pub const WEEKEND_HONOR_INTERVAL: u32 = 160;
/// Resources between reputation ticks during the Call to Arms weekend. upstream:
/// `BG_AB_WEEKEND_REPUTATION_INTERVAL`.
pub const WEEKEND_REPUTATION_INTERVAL: u32 = 120;

/// The quest-reward spell cast on a team holding four bases. upstream:
/// `BG_AB_SPELL_QUEST_REWARD_4_BASES` (quests 8114/8121).
pub const SPELL_QUEST_REWARD_4_BASES: u32 = 24_061;
/// The quest-reward spell cast on a team holding all five bases. upstream:
/// `BG_AB_SPELL_QUEST_REWARD_5_BASES` (quests 8115/8122).
pub const SPELL_QUEST_REWARD_5_BASES: u32 = 24_064;

/// The resource-bar world state per team (the progress toward [`MAX_TEAM_SCORE`]). upstream:
/// `BG_AB_OP_RESOURCES_ALLY` / `BG_AB_OP_RESOURCES_HORDE`.
pub const WS_RESOURCES_ALLY: u32 = 1776;
/// The Horde resource-bar world state. upstream: `BG_AB_OP_RESOURCES_HORDE`.
pub const WS_RESOURCES_HORDE: u32 = 1777;
/// The occupied-base count per team. upstream: `BG_AB_OP_OCCUPIED_BASES_ALLY` / `_HORDE`.
pub const WS_OCCUPIED_BASES_ALLY: u32 = 1779;
/// The Horde occupied-base count. upstream: `BG_AB_OP_OCCUPIED_BASES_HORDE`.
pub const WS_OCCUPIED_BASES_HORDE: u32 = 1778;
/// The resource-bar maximum world state (shows the `/2000` cap). upstream: `BG_AB_OP_RESOURCES_MAX`.
pub const WS_RESOURCES_MAX: u32 = 1780;
/// The near-victory warning threshold world state. upstream: `BG_AB_OP_RESOURCES_WARNING`.
pub const WS_RESOURCES_WARNING: u32 = 1955;

/// The world-state value that shows a node's map icon. upstream: `WORLD_STATE_ADD`.
pub const WORLD_STATE_ADD: u32 = 1;
/// The world-state value that hides a node's map icon. upstream: `WORLD_STATE_REMOVE`.
pub const WORLD_STATE_REMOVE: u32 = 0;

/// The resource-bar world state for `team`.
#[must_use]
pub const fn resources_world_state(team: Team) -> u32 {
    match team {
        Team::Alliance => WS_RESOURCES_ALLY,
        Team::Horde => WS_RESOURCES_HORDE,
    }
}

/// The occupied-base-count world state for `team`.
#[must_use]
pub const fn occupied_bases_world_state(team: Team) -> u32 {
    match team {
        Team::Alliance => WS_OCCUPIED_BASES_ALLY,
        Team::Horde => WS_OCCUPIED_BASES_HORDE,
    }
}

/// The map-icon world state for `node` in `status`. The icon is toggled by sending
/// [`WORLD_STATE_ADD`]/[`WORLD_STATE_REMOVE`] as the value; the *id* encodes the node + ownership.
/// upstream: `abDefaultStates` (neutral icon) / `abOccupiedStates` / `abContestedStates`.
#[must_use]
pub const fn node_visual_world_state(node: Node, status: NodeStatus) -> u32 {
    // (neutral icon, ally occupied, horde occupied, ally contested, horde contested).
    let (icon, ally, horde, con_a, con_h) = match node {
        Node::Stables => (1842, 1767, 1768, 1769, 1770),
        Node::Blacksmith => (1846, 1782, 1783, 1784, 1785),
        Node::Farm => (1845, 1772, 1773, 1774, 1775),
        Node::LumberMill => (1844, 1792, 1793, 1794, 1795),
        Node::GoldMine => (1843, 1787, 1788, 1789, 1790),
    };
    match status {
        NodeStatus::Neutral => icon,
        NodeStatus::Occupied(Team::Alliance) => ally,
        NodeStatus::Occupied(Team::Horde) => horde,
        NodeStatus::Contested(Team::Alliance) => con_a,
        NodeStatus::Contested(Team::Horde) => con_h,
    }
}

/// Per-update tick interval (ms) indexed by how many nodes a team holds (`0..=5`): more nodes tick
/// faster. upstream: `abTickIntervals`.
const TICK_INTERVALS: [u32; 6] = [0, 12_000, 9_000, 6_000, 3_000, 1_000];
/// Resources granted per tick indexed by held-node count. upstream: `abTickPoints`.
const TICK_POINTS: [u32; 6] = [0, 10, 10, 10, 10, 30];

/// The five capturable nodes, in the order upstream uses for spawn-event ids. upstream: `ABNodes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Node {
    /// The Stables. upstream: `BG_AB_NODE_STABLES`.
    Stables,
    /// The Blacksmith. upstream: `BG_AB_NODE_BLACKSMITH`.
    Blacksmith,
    /// The Farm. upstream: `BG_AB_NODE_FARM`.
    Farm,
    /// The Lumber Mill. upstream: `BG_AB_NODE_LUMBER_MILL`.
    LumberMill,
    /// The Gold Mine. upstream: `BG_AB_NODE_GOLD_MINE`.
    GoldMine,
}

impl Node {
    /// Every node, in upstream order. upstream: the `0..BG_AB_MAX_NODES` loop.
    pub const ALL: [Node; 5] = [
        Node::Stables,
        Node::Blacksmith,
        Node::Farm,
        Node::LumberMill,
        Node::GoldMine,
    ];

    /// The node's index in [`Node::ALL`] (its `ABNodes` value).
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Node::Stables => 0,
            Node::Blacksmith => 1,
            Node::Farm => 2,
            Node::LumberMill => 3,
            Node::GoldMine => 4,
        }
    }
}

/// A node's ownership state. upstream: `ABNodeStatus` (the neutral/contested/occupied integer
/// scheme, expressed here as a sum type carrying the owning team).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeStatus {
    /// Owned by nobody (the starting state). upstream: `BG_AB_NODE_STATUS_NEUTRAL`.
    Neutral,
    /// Being assaulted by `team`; captured when the node timer elapses. upstream:
    /// `BG_AB_NODE_STATUS_*_CONTESTED`.
    Contested(Team),
    /// Held by `team`, ticking resources. upstream: `BG_AB_NODE_STATUS_*_OCCUPIED`.
    Occupied(Team),
}

/// What a banner click or update changed, for the engine to react (swap banner objects, refresh the
/// world-state scoreboard, reward honor/reputation, relink graveyards, end the match).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbEvent {
    /// `player` of `team` claimed a neutral `node` (it is now contested). Plays the claim sound and
    /// scores a base assaulted. upstream: the neutral arm of `HandlePlayerClickedOnFlag`.
    NodeClaimed {
        /// The claimed node.
        node: Node,
        /// The claiming team.
        team: Team,
        /// The claiming player (for the chat message + score credit).
        player: ObjectGuid,
    },
    /// `player` of `team` assaulted `node` (it is now contested). Scores a base assaulted. upstream:
    /// the contested/occupied-reassault arms of `HandlePlayerClickedOnFlag`.
    NodeAssaulted {
        /// The assaulted node.
        node: Node,
        /// The assaulting team.
        team: Team,
        /// The assaulting player.
        player: ObjectGuid,
    },
    /// `player` of `team` defended `node` while it was being contested back from their occupation (it
    /// returns to occupied at once). Scores a base defended. upstream: the defend arm of
    /// `HandlePlayerClickedOnFlag`.
    NodeDefended {
        /// The defended node.
        node: Node,
        /// The defending team.
        team: Team,
        /// The defending player.
        player: ObjectGuid,
    },
    /// `node`'s contest timer elapsed and `team` captured it (it is now occupied). upstream: the
    /// node-timer arm of `BattleGroundAB::Update`.
    NodeCaptured {
        /// The captured node.
        node: Node,
        /// The capturing team.
        team: Team,
    },
    /// `node`'s map-icon world state must change to reflect `status` now (immediate, before the
    /// physical banner swaps). upstream: `DoUpdateNodeWorldstate`.
    NodeWorldState {
        /// The node whose icon changes.
        node: Node,
        /// The node's new status.
        status: NodeStatus,
    },
    /// `node`'s physical banner gameobject must be swapped to show `status` (queued [`BANNER_DELAY`]
    /// after the status change). upstream: the delayed `DoUpdateBanner` → `SpawnEvent`.
    BannerSwap {
        /// The node whose banner swaps.
        node: Node,
        /// The status the new banner shows.
        status: NodeStatus,
    },
    /// `team` now holds `count` bases (drives the occupied-bases world state). upstream:
    /// `ProcessNodeCapture` / the assault decrement.
    BasesOccupied {
        /// The team whose holding changed.
        team: Team,
        /// The team's new occupied-base count.
        count: u32,
    },
    /// Cast a held-bases quest-reward `spell` on `team` (4-base or 5-base). upstream:
    /// `ProcessNodeCapture`'s `CastSpellOnTeam`.
    QuestReward {
        /// The rewarded team.
        team: Team,
        /// [`SPELL_QUEST_REWARD_4_BASES`] or [`SPELL_QUEST_REWARD_5_BASES`].
        spell: u32,
    },
    /// Link the `node`'s graveyard to `team`, or to nobody (`None`) when the node is lost. upstream:
    /// `SetGraveYardLinkTeam`.
    GraveyardLink {
        /// The node whose graveyard relinks.
        node: Node,
        /// The new holder, or `None` to disable it.
        team: Option<Team>,
    },
    /// Award `team` one kill's bonus honor (a resource honor tick matured). upstream:
    /// `RewardHonorToTeam` in `Update`.
    HonorTick {
        /// The rewarded team.
        team: Team,
    },
    /// Award `team` a reputation tick. upstream: `RewardReputationToTeam` in `Update`.
    ReputationTick {
        /// The rewarded team.
        team: Team,
    },
    /// `team`'s resource pool reached `value` (drives the resource world state). upstream: the
    /// `BG_AB_OP_RESOURCES_*` set in `Update`.
    Resources {
        /// The team whose pool changed.
        team: Team,
        /// The team's new resource total.
        value: u32,
    },
    /// `team` crossed the near-victory threshold (one-time warning + sound). upstream: the
    /// `m_isInformedNearVictory` arm.
    NearVictory {
        /// The near-winning team.
        team: Team,
    },
    /// `team` reached [`MAX_TEAM_SCORE`] and won. upstream: `EndBattleGround(winner)`.
    Won {
        /// The winning team.
        team: Team,
    },
}

/// The per-node mutable state. upstream: the parallel `m_nodeStatus`/`m_prevNodeStatus`/
/// `m_nodeTimers`/`m_bannerTimers` arrays, gathered per node.
#[derive(Debug, Clone, Copy)]
struct NodeState {
    /// Current ownership. upstream: `m_nodeStatus`.
    status: NodeStatus,
    /// Previous ownership (distinguishes a defend from a re-assault). upstream: `m_prevNodeStatus`.
    prev_status: NodeStatus,
    /// Contest countdown (ms), `0` when not contested. upstream: `m_nodeTimers`.
    timer: u32,
    /// Delayed banner-respawn countdown (ms), `0` when idle. upstream: `m_bannerTimers[].timer`.
    banner_timer: u32,
    /// The status the queued banner will show. upstream: `m_bannerTimers[].status`.
    banner_status: NodeStatus,
}

impl Default for NodeState {
    fn default() -> Self {
        NodeState {
            status: NodeStatus::Neutral,
            prev_status: NodeStatus::Neutral,
            timer: 0,
            banner_timer: 0,
            banner_status: NodeStatus::Neutral,
        }
    }
}

/// The per-team mutable state. upstream: the parallel `BG_AB_OP_RESOURCES_*`/`_OCCUPIED_BASES_*`
/// world states and the `m_lastTick`/`m_honorScoreTicks`/`m_reputationScoreTics` arrays.
#[derive(Debug, Clone, Copy, Default)]
struct TeamState {
    /// Resource pool. upstream: `BG_AB_OP_RESOURCES_*`.
    resources: u32,
    /// Occupied-base count. upstream: `BG_AB_OP_OCCUPIED_BASES_*`.
    occupied_bases: u32,
    /// Accumulated update time toward the next resource tick. upstream: `m_lastTick`.
    last_tick: u32,
    /// Resources accrued since the last matured honor tick. upstream: `m_honorScoreTicks`.
    honor_score_ticks: u32,
    /// Resources accrued since the last matured reputation tick. upstream: `m_reputationScoreTics`.
    reputation_score_ticks: u32,
}

/// The Arathi Basin match state. upstream: `BattleGroundAB`.
#[derive(Debug, Clone)]
pub struct ArathiBasin {
    /// Per-node state, indexed by [`Node::index`].
    nodes: [NodeState; 5],
    /// Per-team state, indexed by [`Team::index`].
    teams: [TeamState; 2],
    /// Whether the near-victory warning has fired (once per match). upstream:
    /// `m_isInformedNearVictory`.
    informed_near_victory: bool,
    /// Resources between honor ticks. upstream: `m_honorTicks`.
    honor_ticks: u32,
    /// Resources between reputation ticks. upstream: `m_reputationTics`.
    reputation_ticks: u32,
    /// The winner, once decided.
    winner: Option<Team>,
}

impl Default for ArathiBasin {
    fn default() -> Self {
        ArathiBasin {
            nodes: [NodeState::default(); 5],
            teams: [TeamState::default(); 2],
            informed_near_victory: false,
            honor_ticks: NORMAL_HONOR_INTERVAL,
            reputation_ticks: NORMAL_REPUTATION_INTERVAL,
            winner: None,
        }
    }
}

impl ArathiBasin {
    /// A fresh match (all nodes neutral, no resources). upstream: `BattleGroundAB::Reset`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the honor / reputation tick intervals for whether this match runs during the Arathi
    /// Basin Call to Arms holiday weekend (which pays out faster). The caller resolves the holiday;
    /// the rules engine only holds the resulting rates. upstream: `BattleGroundAB::Reset` —
    /// `m_honorTicks`/`m_reputationTics` chosen by `BattleGroundMgr::IsBgWeekend(GetTypeId())`.
    pub const fn set_weekend(&mut self, weekend: bool) {
        self.honor_ticks = if weekend {
            WEEKEND_HONOR_INTERVAL
        } else {
            NORMAL_HONOR_INTERVAL
        };
        self.reputation_ticks = if weekend {
            WEEKEND_REPUTATION_INTERVAL
        } else {
            NORMAL_REPUTATION_INTERVAL
        };
    }

    /// The `node`'s state. The index is an `ABNodes` value in `0..5`, so the slot always exists.
    fn node(&self, node: Node) -> &NodeState {
        self.nodes.get(node.index()).expect("Node::index is 0..5")
    }

    /// The `node`'s mutable state.
    fn node_mut(&mut self, node: Node) -> &mut NodeState {
        self.nodes
            .get_mut(node.index())
            .expect("Node::index is 0..5")
    }

    /// The `team`'s state. The index is a `PvpTeamIndex` in `0..2`, so the slot always exists.
    fn team(&self, team: Team) -> &TeamState {
        self.teams.get(team.index()).expect("Team::index is 0..2")
    }

    /// The `team`'s mutable state.
    fn team_mut(&mut self, team: Team) -> &mut TeamState {
        self.teams
            .get_mut(team.index())
            .expect("Team::index is 0..2")
    }

    /// The status of `node`.
    #[must_use]
    pub fn node_status(&self, node: Node) -> NodeStatus {
        self.node(node).status
    }

    /// `team`'s resource pool.
    #[must_use]
    pub fn resources(&self, team: Team) -> u32 {
        self.team(team).resources
    }

    /// The number of bases `team` occupies.
    #[must_use]
    pub fn bases_occupied(&self, team: Team) -> u32 {
        self.team(team).occupied_bases
    }

    /// The winner, once decided.
    #[must_use]
    pub fn winner(&self) -> Option<Team> {
        self.winner
    }

    /// `player` of `team` clicked `node`'s banner. Resolves the node-status transition (claim,
    /// re-assault, defend, or assault) and queues the world-state, banner, score, and graveyard
    /// effects. A click after the match ends does nothing. upstream:
    /// `BattleGroundAB::HandlePlayerClickedOnFlag`.
    pub fn click_banner(&mut self, player: ObjectGuid, team: Team, node: Node) -> Vec<AbEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        // A node the clicker's own team is already assaulting or holding has nothing to take: the
        // banner there belongs to their faction and only the other side can use it (a client never
        // offers it). Without this a bot "capturing" its team's contested node restarted the
        // 1-minute timer, so the node never fell. upstream: the banner gameobjects' faction gate in
        // `GameObject::Use`, ahead of `BattleGroundAB::HandlePlayerClickedOnFlag`.
        if matches!(
            self.node(node).status,
            NodeStatus::Contested(holder) | NodeStatus::Occupied(holder) if holder == team
        ) {
            return Vec::new();
        }
        let mut events = Vec::new();

        match self.node(node).status {
            // Neutral → contested: claim.
            NodeStatus::Neutral => {
                let n = self.node_mut(node);
                n.prev_status = n.status;
                n.status = NodeStatus::Contested(team);
                n.timer = FLAG_CAPTURING_TIME;
                events.push(AbEvent::NodeClaimed { node, team, player });
            }
            // Contested: a defend if we are taking it back from our own occupation, else a re-assault.
            NodeStatus::Contested(_) => {
                if matches!(self.node(node).prev_status, NodeStatus::Occupied(_)) {
                    // Last state was occupied → defend, returning straight to occupied.
                    let n = self.node_mut(node);
                    n.prev_status = n.status;
                    n.status = NodeStatus::Occupied(team);
                    n.timer = 0;
                    events.push(AbEvent::NodeDefended { node, team, player });
                    self.process_node_capture(node, team, &mut events);
                } else {
                    // Last state was neutral/contested → re-assault (change the contesting team).
                    let n = self.node_mut(node);
                    n.prev_status = n.status;
                    n.status = NodeStatus::Contested(team);
                    n.timer = FLAG_CAPTURING_TIME;
                    events.push(AbEvent::NodeAssaulted { node, team, player });
                }
            }
            // Occupied (by the enemy) → contested: assault, dropping the holder's base count.
            NodeStatus::Occupied(holder) => {
                let n = self.node_mut(node);
                n.prev_status = n.status;
                n.status = NodeStatus::Contested(team);
                n.timer = FLAG_CAPTURING_TIME;
                events.push(AbEvent::NodeAssaulted { node, team, player });

                let holder_state = self.team_mut(holder);
                holder_state.occupied_bases = holder_state.occupied_bases.saturating_sub(1);
                events.push(AbEvent::BasesOccupied {
                    team: holder,
                    count: self.team(holder).occupied_bases,
                });
                events.push(AbEvent::GraveyardLink { node, team: None });
            }
        }

        // The map icon updates at once; the physical banner swaps after BANNER_DELAY.
        let status = self.node(node).status;
        events.push(AbEvent::NodeWorldState { node, status });
        let n = self.node_mut(node);
        n.banner_timer = BANNER_DELAY;
        n.banner_status = status;
        events
    }

    /// Advances the match by `diff` ms: matures the delayed banner swaps and node captures, accrues
    /// resources for held nodes, and tests the win condition. upstream: `BattleGroundAB::Update`.
    pub fn update(&mut self, diff: u32) -> Vec<AbEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let mut events = Vec::new();

        for node in Node::ALL {
            // The delayed banner respawn.
            let banner_timer = self.node(node).banner_timer;
            if banner_timer != 0 {
                if banner_timer <= diff {
                    let status = self.node(node).banner_status;
                    events.push(AbEvent::BannerSwap { node, status });
                    self.node_mut(node).banner_timer = 0;
                } else {
                    self.node_mut(node).banner_timer = banner_timer - diff;
                }
            }

            // The contested → occupied capture timer.
            let timer = self.node(node).timer;
            if timer != 0 {
                if timer <= diff {
                    self.node_mut(node).timer = 0;
                    if let NodeStatus::Contested(team) = self.node(node).status {
                        let n = self.node_mut(node);
                        n.prev_status = n.status;
                        n.status = NodeStatus::Occupied(team);
                        let status = n.status;
                        // queue the occupied banner (delayed), then apply the capture benefits
                        n.banner_timer = BANNER_DELAY;
                        n.banner_status = status;
                        events.push(AbEvent::NodeCaptured { node, team });
                        events.push(AbEvent::NodeWorldState { node, status });
                        self.process_node_capture(node, team, &mut events);
                    }
                } else {
                    self.node_mut(node).timer = timer - diff;
                }
            }
        }

        for team in [Team::Alliance, Team::Horde] {
            let points = self.held_node_count(team);
            self.accrue_resources(team, points, diff, &mut events);
        }

        // Test the win condition (alliance first, like upstream).
        for team in [Team::Alliance, Team::Horde] {
            if self.winner.is_none() && self.team(team).resources >= MAX_TEAM_SCORE {
                self.winner = Some(team);
                events.push(AbEvent::Won { team });
            }
        }

        events
    }

    /// How many nodes `team` currently occupies. upstream: the `team_points` tally loop.
    fn held_node_count(&self, team: Team) -> u32 {
        let held = self
            .nodes
            .iter()
            .filter(|n| n.status == NodeStatus::Occupied(team))
            .count();
        u32::try_from(held).expect("at most 5 nodes")
    }

    /// Accrues one team's resources for the nodes it holds, maturing honor/reputation ticks and the
    /// near-victory warning. upstream: the per-team accumulation block of `BattleGroundAB::Update`.
    fn accrue_resources(&mut self, team: Team, points: u32, diff: u32, events: &mut Vec<AbEvent>) {
        if points == 0 {
            return;
        }
        let idx = points as usize;
        let interval = *TICK_INTERVALS.get(idx).expect("held nodes are 1..=5");
        let gain = *TICK_POINTS.get(idx).expect("held nodes are 1..=5");

        {
            let state = self.team_mut(team);
            state.last_tick += diff;
            if state.last_tick <= interval {
                return;
            }
            state.last_tick -= interval;
            state.honor_score_ticks += gain;
            state.reputation_score_ticks += gain;
        }

        let new_value = (self.team(team).resources + gain).min(MAX_TEAM_SCORE);

        if self.team(team).reputation_score_ticks >= self.reputation_ticks {
            events.push(AbEvent::ReputationTick { team });
            let rep = self.reputation_ticks;
            self.team_mut(team).reputation_score_ticks -= rep;
        }
        if self.team(team).honor_score_ticks >= self.honor_ticks {
            events.push(AbEvent::HonorTick { team });
            let honor = self.honor_ticks;
            self.team_mut(team).honor_score_ticks -= honor;
        }
        if !self.informed_near_victory && new_value > WARNING_NEAR_VICTORY_SCORE {
            events.push(AbEvent::NearVictory { team });
            self.informed_near_victory = true;
        }

        self.team_mut(team).resources = new_value;
        events.push(AbEvent::Resources {
            team,
            value: new_value,
        });
    }

    /// Applies the benefits of `team` taking `node`: raises its occupied-base count, casts the
    /// four/five-base quest reward at the thresholds, and links the node's graveyard. upstream:
    /// `BattleGroundAB::ProcessNodeCapture`.
    fn process_node_capture(&mut self, node: Node, team: Team, events: &mut Vec<AbEvent>) {
        self.team_mut(team).occupied_bases += 1;
        let count = self.team(team).occupied_bases;
        events.push(AbEvent::BasesOccupied { team, count });

        if count >= 5 {
            events.push(AbEvent::QuestReward {
                team,
                spell: SPELL_QUEST_REWARD_5_BASES,
            });
        } else if count >= 4 {
            events.push(AbEvent::QuestReward {
                team,
                spell: SPELL_QUEST_REWARD_4_BASES,
            });
        }

        events.push(AbEvent::GraveyardLink {
            node,
            team: Some(team),
        });
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::{
        AbEvent, ArathiBasin, FLAG_CAPTURING_TIME, MAX_TEAM_SCORE, NORMAL_HONOR_INTERVAL,
        NORMAL_REPUTATION_INTERVAL, Node, NodeStatus, SPELL_QUEST_REWARD_4_BASES,
        WEEKEND_HONOR_INTERVAL, WEEKEND_REPUTATION_INTERVAL,
    };
    use crate::bg_wsg::Team;

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    #[test]
    fn clicking_a_neutral_node_claims_it_contested() {
        // Arrange
        let mut ab = ArathiBasin::new();
        let alice = player(1);

        // Act
        let events = ab.click_banner(alice, Team::Alliance, Node::Stables);

        // Assert: claimed, contested, the map icon updates immediately.
        assert_eq!(
            ab.node_status(Node::Stables),
            NodeStatus::Contested(Team::Alliance)
        );
        assert!(events.contains(&AbEvent::NodeClaimed {
            node: Node::Stables,
            team: Team::Alliance,
            player: alice,
        }));
        assert!(events.contains(&AbEvent::NodeWorldState {
            node: Node::Stables,
            status: NodeStatus::Contested(Team::Alliance),
        }));
    }

    #[test]
    fn a_team_cannot_reassault_a_node_it_already_contests_or_holds() {
        // Arrange: alliance claims the stables and 40 s of the minute run down.
        let mut ab = ArathiBasin::new();
        ab.click_banner(player(1), Team::Alliance, Node::Stables);
        ab.update(40_000);

        // Act: a second alliance player clicks the same banner.
        let events = ab.click_banner(player(2), Team::Alliance, Node::Stables);

        // Assert: nothing happens, and the original timer still captures 20 s later.
        assert!(events.is_empty());
        ab.update(20_000);
        assert_eq!(
            ab.node_status(Node::Stables),
            NodeStatus::Occupied(Team::Alliance)
        );

        // Holding it, a click is a no-op too.
        assert!(
            ab.click_banner(player(3), Team::Alliance, Node::Stables)
                .is_empty()
        );
        assert_eq!(ab.bases_occupied(Team::Alliance), 1);
    }

    #[test]
    fn a_contested_node_is_captured_when_its_timer_elapses() {
        // Arrange: alliance claims the farm.
        let mut ab = ArathiBasin::new();
        ab.click_banner(player(1), Team::Alliance, Node::Farm);

        // Act: let the full capture window pass.
        let events = ab.update(FLAG_CAPTURING_TIME);

        // Assert: occupied, base counted, graveyard linked.
        assert_eq!(
            ab.node_status(Node::Farm),
            NodeStatus::Occupied(Team::Alliance)
        );
        assert_eq!(ab.bases_occupied(Team::Alliance), 1);
        assert!(events.contains(&AbEvent::NodeCaptured {
            node: Node::Farm,
            team: Team::Alliance,
        }));
        assert!(events.contains(&AbEvent::GraveyardLink {
            node: Node::Farm,
            team: Some(Team::Alliance),
        }));
    }

    #[test]
    fn enemy_assault_on_an_occupied_node_drops_the_holders_base_count() {
        // Arrange: alliance occupies the mine.
        let mut ab = ArathiBasin::new();
        ab.click_banner(player(1), Team::Alliance, Node::GoldMine);
        ab.update(FLAG_CAPTURING_TIME);
        assert_eq!(ab.bases_occupied(Team::Alliance), 1);

        // Act: horde assaults the occupied mine.
        let events = ab.click_banner(player(2), Team::Horde, Node::GoldMine);

        // Assert: contested by horde, alliance loses the base, the graveyard is unlinked.
        assert_eq!(
            ab.node_status(Node::GoldMine),
            NodeStatus::Contested(Team::Horde)
        );
        assert_eq!(ab.bases_occupied(Team::Alliance), 0);
        assert!(events.contains(&AbEvent::BasesOccupied {
            team: Team::Alliance,
            count: 0,
        }));
        assert!(events.contains(&AbEvent::GraveyardLink {
            node: Node::GoldMine,
            team: None,
        }));
    }

    #[test]
    fn reclicking_a_node_contested_back_from_occupation_defends_it() {
        // Arrange: alliance occupies the stables, horde assaults it (now contested, prev=occupied).
        let mut ab = ArathiBasin::new();
        ab.click_banner(player(1), Team::Alliance, Node::Stables);
        ab.update(FLAG_CAPTURING_TIME);
        ab.click_banner(player(2), Team::Horde, Node::Stables);
        // The previous occupier was alliance; an alliance click now is a defend.

        // Act
        let events = ab.click_banner(player(3), Team::Alliance, Node::Stables);

        // Assert: straight back to occupied, no capture timer, scored as a defend.
        assert_eq!(
            ab.node_status(Node::Stables),
            NodeStatus::Occupied(Team::Alliance)
        );
        assert!(events.iter().any(|e| matches!(
            e,
            AbEvent::NodeDefended {
                team: Team::Alliance,
                ..
            }
        )));
    }

    #[test]
    fn holding_four_bases_casts_the_four_base_quest_reward() {
        // Arrange: alliance claims four nodes.
        let mut ab = ArathiBasin::new();
        let nodes = [
            Node::Stables,
            Node::Blacksmith,
            Node::Farm,
            Node::LumberMill,
        ];
        for (n, node) in nodes.iter().enumerate() {
            ab.click_banner(
                player(u32::try_from(n).expect("small") + 1),
                Team::Alliance,
                *node,
            );
        }

        // Act: capture all four at once.
        let events = ab.update(FLAG_CAPTURING_TIME);

        // Assert: the fourth capture rewards the 4-base quest spell.
        assert_eq!(ab.bases_occupied(Team::Alliance), 4);
        assert!(events.contains(&AbEvent::QuestReward {
            team: Team::Alliance,
            spell: SPELL_QUEST_REWARD_4_BASES,
        }));
    }

    #[test]
    fn resources_accrue_for_held_nodes_until_a_team_wins() {
        // Arrange: alliance holds all five nodes (fastest tick rate).
        let mut ab = ArathiBasin::new();
        for (n, node) in Node::ALL.iter().enumerate() {
            ab.click_banner(
                player(u32::try_from(n).expect("small") + 1),
                Team::Alliance,
                *node,
            );
        }
        ab.update(FLAG_CAPTURING_TIME);
        assert_eq!(ab.bases_occupied(Team::Alliance), 5);

        // Act: drive a second of updates at a time until someone wins.
        let mut won = None;
        for _ in 0..10_000 {
            for event in ab.update(1_000) {
                if let AbEvent::Won { team } = event {
                    won = Some(team);
                }
            }
            if won.is_some() {
                break;
            }
        }

        // Assert
        assert_eq!(won, Some(Team::Alliance));
        assert_eq!(ab.winner(), Some(Team::Alliance));
        assert!(ab.resources(Team::Alliance) >= MAX_TEAM_SCORE);
        // A finished match ignores further clicks.
        assert!(
            ab.click_banner(player(99), Team::Horde, Node::Farm)
                .is_empty()
        );
    }

    /// The resources banked when the first honor / reputation tick matures, for a match set to the
    /// weekend rates or not.
    fn first_tick_resources(weekend: bool) -> (u32, u32) {
        let mut ab = ArathiBasin::new();
        ab.set_weekend(weekend);
        ab.click_banner(player(1), Team::Alliance, Node::Stables);
        ab.update(FLAG_CAPTURING_TIME);
        let (mut honor_at, mut rep_at) = (0, 0);
        for _ in 0..10_000 {
            for event in ab.update(1_000) {
                match event {
                    AbEvent::HonorTick { .. } if honor_at == 0 => {
                        honor_at = ab.resources(Team::Alliance);
                    }
                    AbEvent::ReputationTick { .. } if rep_at == 0 => {
                        rep_at = ab.resources(Team::Alliance);
                    }
                    _ => {}
                }
            }
            if honor_at != 0 && rep_at != 0 {
                break;
            }
        }
        (honor_at, rep_at)
    }

    #[test]
    fn call_to_arms_weekend_matures_honor_and_reputation_ticks_sooner() {
        // Arrange / Act: the same one-node match at the normal and the weekend rates.
        let normal = first_tick_resources(false);
        let weekend = first_tick_resources(true);

        // Assert: the first tick lands at the interval's resource count, 260/160 normally and
        // 160/120 on the Call to Arms weekend (resources accrue 10 at a time, so exactly).
        assert_eq!(normal, (NORMAL_HONOR_INTERVAL, NORMAL_REPUTATION_INTERVAL));
        assert_eq!(
            weekend,
            (WEEKEND_HONOR_INTERVAL, WEEKEND_REPUTATION_INTERVAL)
        );
    }
}
