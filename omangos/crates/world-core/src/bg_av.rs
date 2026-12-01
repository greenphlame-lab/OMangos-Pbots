//! Alterac Valley match rules: the reinforcement-score state machine that owns the two teams'
//! reinforcement pools, independent of the engine wiring (the nodes, towers, captains, generals,
//! graveyards, and mines that drive the score, and the world-state scoreboard, come in later slices).
//!
//! Each team starts with [`INITIAL_REINFORCEMENTS`]. A team bleeds reinforcements when its players
//! die (−1 each), when one of its towers is destroyed ([`RES_TOWER`]), and when its captain is slain
//! ([`RES_CAPTAIN`]); the pool can also tick back up (a held mine). When a team's pool empties the
//! *other* team wins, and slaying a team's general ends the match for the other team outright.
//!
//! upstream: `classic/src/game/BattleGround/BattleGroundAV.cpp` (`BattleGroundAV`).

use crate::bg_wsg::Team;

/// Reinforcements each team starts with. upstream: `BG_AV_SCORE_INITIAL_POINTS`.
pub const INITIAL_REINFORCEMENTS: u32 = 600;
/// Reinforcement total below which the one-time near-lose warning fires. upstream:
/// `BG_AV_SCORE_NEAR_LOSE`.
pub const NEAR_LOSE: u32 = 120;
/// Reinforcements a team loses when one of its towers is destroyed. upstream: `BG_AV_RES_TOWER`.
pub const RES_TOWER: u32 = 75;
/// Reinforcements a team loses when its captain is slain. upstream: `BG_AV_RES_CAPTAIN`.
pub const RES_CAPTAIN: u32 = 100;
/// Milliseconds a node stays assaulted before the assaulting team takes it. upstream: `BG_AV_CAPTIME`.
pub const NODE_CAPTURE_MS: u32 = 4 * 60 * 1000;
/// Milliseconds to take the neutral Snowfall graveyard the first time (longer than a normal cap).
/// upstream: `BG_AV_SNOWFALL_FIRSTCAP`.
pub const SNOWFALL_FIRST_CAPTURE_MS: u32 = 5 * 60 * 1000;
/// Milliseconds between reinforcement ticks from a held mine. upstream: `BG_AV_MINE_TICK_TIMER`.
pub const MINE_TICK_MS: u32 = 45 * 1000;
/// Milliseconds a captured mine stays owned before it reverts to neutral. upstream:
/// `BG_AV_MINE_RECLAIM_TIMER`.
pub const MINE_RECLAIM_MS: u32 = 20 * 60 * 1000;

/// The 15 Alterac Valley nodes (graveyards then towers), in `AVNodeIds` order. upstream: `AVNodeIds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvNode {
    /// Stormpike Aid Station graveyard. upstream: `BG_AV_NODES_FIRSTAID_STATION`.
    FirstAidStation,
    /// Stormpike graveyard. upstream: `BG_AV_NODES_STORMPIKE_GRAVE`.
    StormpikeGrave,
    /// Stoneheart graveyard. upstream: `BG_AV_NODES_STONEHEART_GRAVE`.
    StoneheartGrave,
    /// Snowfall graveyard (starts neutral). upstream: `BG_AV_NODES_SNOWFALL_GRAVE`.
    SnowfallGrave,
    /// Iceblood graveyard. upstream: `BG_AV_NODES_ICEBLOOD_GRAVE`.
    IcebloodGrave,
    /// Frostwolf graveyard. upstream: `BG_AV_NODES_FROSTWOLF_GRAVE`.
    FrostwolfGrave,
    /// Frostwolf Hut graveyard. upstream: `BG_AV_NODES_FROSTWOLF_HUT`.
    FrostwolfHut,
    /// Dun Baldar South Bunker (tower). upstream: `BG_AV_NODES_DUNBALDAR_SOUTH`.
    DunbaldarSouth,
    /// Dun Baldar North Bunker (tower). upstream: `BG_AV_NODES_DUNBALDAR_NORTH`.
    DunbaldarNorth,
    /// Icewing Bunker (tower). upstream: `BG_AV_NODES_ICEWING_BUNKER`.
    IcewingBunker,
    /// Stoneheart Bunker (tower). upstream: `BG_AV_NODES_STONEHEART_BUNKER`.
    StoneheartBunker,
    /// Iceblood Tower. upstream: `BG_AV_NODES_ICEBLOOD_TOWER`.
    IcebloodTower,
    /// Tower Point. upstream: `BG_AV_NODES_TOWER_POINT`.
    TowerPoint,
    /// Frostwolf East Tower. upstream: `BG_AV_NODES_FROSTWOLF_ETOWER`.
    FrostwolfEast,
    /// Frostwolf West Tower. upstream: `BG_AV_NODES_FROSTWOLF_WTOWER`.
    FrostwolfWest,
}

impl AvNode {
    /// Every node, in `AVNodeIds` order.
    pub const ALL: [AvNode; 15] = [
        AvNode::FirstAidStation,
        AvNode::StormpikeGrave,
        AvNode::StoneheartGrave,
        AvNode::SnowfallGrave,
        AvNode::IcebloodGrave,
        AvNode::FrostwolfGrave,
        AvNode::FrostwolfHut,
        AvNode::DunbaldarSouth,
        AvNode::DunbaldarNorth,
        AvNode::IcewingBunker,
        AvNode::StoneheartBunker,
        AvNode::IcebloodTower,
        AvNode::TowerPoint,
        AvNode::FrostwolfEast,
        AvNode::FrostwolfWest,
    ];

    /// The node's `AVNodeIds` index.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            AvNode::FirstAidStation => 0,
            AvNode::StormpikeGrave => 1,
            AvNode::StoneheartGrave => 2,
            AvNode::SnowfallGrave => 3,
            AvNode::IcebloodGrave => 4,
            AvNode::FrostwolfGrave => 5,
            AvNode::FrostwolfHut => 6,
            AvNode::DunbaldarSouth => 7,
            AvNode::DunbaldarNorth => 8,
            AvNode::IcewingBunker => 9,
            AvNode::StoneheartBunker => 10,
            AvNode::IcebloodTower => 11,
            AvNode::TowerPoint => 12,
            AvNode::FrostwolfEast => 13,
            AvNode::FrostwolfWest => 14,
        }
    }

    /// Whether the node is a tower/bunker (destroyed one-way) rather than a graveyard (captured back
    /// and forth). upstream: `graveyardId == 0`.
    #[must_use]
    pub const fn is_tower(self) -> bool {
        self.index() >= 7
    }

    /// The node's owner at match start (`None` = neutral, only Snowfall). upstream:
    /// `avNodeDefaults[node].initialOwner`.
    #[must_use]
    pub const fn initial_owner(self) -> Option<Team> {
        match self {
            AvNode::FirstAidStation
            | AvNode::StormpikeGrave
            | AvNode::StoneheartGrave
            | AvNode::DunbaldarSouth
            | AvNode::DunbaldarNorth
            | AvNode::IcewingBunker
            | AvNode::StoneheartBunker => Some(Team::Alliance),
            AvNode::SnowfallGrave => None,
            AvNode::IcebloodGrave
            | AvNode::FrostwolfGrave
            | AvNode::FrostwolfHut
            | AvNode::IcebloodTower
            | AvNode::TowerPoint
            | AvNode::FrostwolfEast
            | AvNode::FrostwolfWest => Some(Team::Horde),
        }
    }
}

/// The neutral Snowfall graveyard's map-icon world state (its only neutral state). upstream:
/// `BG_AV_STATE_GY_SNOWFALL_N`.
pub const WS_SNOWFALL_NEUTRAL: u32 = 1966;

/// The map-icon world state for `node` held (or contested) by `owner`. The grey variant is shown
/// while contested. The id is toggled with the world-state add/remove value. upstream:
/// `avNodeWorldStates` (`worldStateAlly`/`AllyGrey`/`Horde`/`HordeGrey`).
#[must_use]
pub const fn node_visual_world_state(node: AvNode, owner: Team, contested: bool) -> u32 {
    // (ally, ally contested/grey, horde, horde contested/grey) per node.
    let (ally, ally_grey, horde, horde_grey) = match node {
        AvNode::FirstAidStation => (1325, 1326, 1327, 1328),
        AvNode::StormpikeGrave => (1333, 1335, 1334, 1336),
        AvNode::StoneheartGrave => (1302, 1304, 1301, 1303),
        AvNode::SnowfallGrave => (1341, 1343, 1342, 1344),
        AvNode::IcebloodGrave => (1346, 1348, 1347, 1349),
        AvNode::FrostwolfGrave => (1337, 1339, 1338, 1340),
        AvNode::FrostwolfHut => (1329, 1331, 1330, 1332),
        AvNode::DunbaldarSouth => (1361, 1375, 1370, 1378),
        AvNode::DunbaldarNorth => (1362, 1374, 1371, 1379),
        AvNode::IcewingBunker => (1363, 1376, 1372, 1380),
        AvNode::StoneheartBunker => (1364, 1377, 1373, 1381),
        AvNode::IcebloodTower => (1368, 1390, 1385, 1395),
        AvNode::TowerPoint => (1367, 1389, 1384, 1394),
        AvNode::FrostwolfEast => (1366, 1388, 1383, 1393),
        AvNode::FrostwolfWest => (1365, 1387, 1382, 1392),
    };
    match (owner, contested) {
        (Team::Alliance, false) => ally,
        (Team::Alliance, true) => ally_grey,
        (Team::Horde, false) => horde,
        (Team::Horde, true) => horde_grey,
    }
}

/// The map-icon world state a node shows at match start (its initial owner's solid banner, or the
/// neutral Snowfall icon). upstream: `avNodeDefaults[node].defaultWorldState`.
#[must_use]
pub fn node_default_world_state(node: AvNode) -> u32 {
    match node.initial_owner() {
        Some(team) => node_visual_world_state(node, team, false),
        None => WS_SNOWFALL_NEUTRAL,
    }
}

/// Whether a node is being assaulted or is controlled. upstream: `AVStates`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointState {
    /// Held by its owner. upstream: `POINT_CONTROLLED`.
    Controlled,
    /// Being assaulted; taken when the timer elapses. upstream: `POINT_ASSAULTED`.
    Assaulted,
}

/// One node's ownership state. `None` owners are neutral. upstream: `AVNodeInfo`.
#[derive(Debug, Clone, Copy)]
struct AvNodeState {
    /// Who currently holds (or is assaulting) the node. upstream: `owner`.
    owner: Option<Team>,
    /// Who held it before the current assault. upstream: `prevOwner`.
    prev_owner: Option<Team>,
    /// The last team to fully control it (gates re-assault vs defend). upstream: `totalOwner`.
    total_owner: Option<Team>,
    /// Assaulted or controlled. upstream: `state`.
    state: PointState,
    /// Assault countdown (ms), `0` when controlled. upstream: `timer`.
    timer_ms: u32,
}

impl AvNodeState {
    fn initial(node: AvNode) -> Self {
        let owner = node.initial_owner();
        AvNodeState {
            owner,
            prev_owner: owner,
            total_owner: owner,
            state: PointState::Controlled,
            timer_ms: 0,
        }
    }
}

/// The two Alterac Valley mines (each ticks reinforcements to its owner). upstream: `AVMineIds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvMine {
    /// The northern Irondeep mine. upstream: `BG_AV_IRONDEEP_MINE_ID`.
    Irondeep,
    /// The southern Coldtooth mine. upstream: `BG_AV_COLDTOOTH_MINE_ID`.
    Coldtooth,
}

impl AvMine {
    /// Both mines.
    pub const ALL: [AvMine; 2] = [AvMine::Irondeep, AvMine::Coldtooth];

    /// The mine's `AVMineIds` index.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            AvMine::Irondeep => 0,
            AvMine::Coldtooth => 1,
        }
    }
}

/// One mine's ownership state. `None` owner = neutral (no ticks). upstream: `m_mineOwner` +
/// `m_mineTimer` + `m_mineReclaimTimer`.
#[derive(Debug, Clone, Copy, Default)]
struct AvMineState {
    /// Who holds the mine, or `None` when neutral. upstream: `m_mineOwner`.
    owner: Option<Team>,
    /// Countdown to the next reinforcement tick (ms), while owned. upstream: `m_mineTimer`.
    tick_timer_ms: u32,
    /// Countdown until an owned mine reverts to neutral (ms). upstream: `m_mineReclaimTimer`.
    reclaim_timer_ms: u32,
}

/// What a score change produced, for the engine to react (refresh the reinforcement scoreboard, warn
/// of a near loss, end the match).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvEvent {
    /// `team`'s reinforcement pool is now `value`. upstream: the `BG_AV_STATE_SCORE_*` world state.
    Reinforcements {
        /// The team whose pool changed.
        team: Team,
        /// Their new reinforcement total.
        value: u32,
    },
    /// `team` dropped below [`NEAR_LOSE`] (one-time warning + sound). upstream: the
    /// `m_wasInformedNearLose` arm.
    NearLose {
        /// The near-defeated team.
        team: Team,
    },
    /// `team` won (the loser's pool emptied, or the loser's general was slain). upstream:
    /// `EndBattleGround(winner)`.
    Won {
        /// The winning team.
        team: Team,
    },
    /// `team` began assaulting `node` (it is now contested). upstream:
    /// `BattleGroundAV::ProcessPlayerAssaultsPoint`.
    NodeAssaulted {
        /// The assaulted node.
        node: AvNode,
        /// The assaulting team.
        team: Team,
    },
    /// `team` defended `node` while it was being assaulted (it returns to controlled at once).
    /// upstream: `BattleGroundAV::ProcessPlayerDefendsPoint`.
    NodeDefended {
        /// The defended node.
        node: AvNode,
        /// The defending team.
        team: Team,
    },
    /// `node`'s assault timer elapsed: `team` took it (a tower destroyed, or a graveyard captured).
    /// upstream: `BattleGroundAV::ProcessPlayerDestroyedPoint`.
    NodeCaptured {
        /// The taken node.
        node: AvNode,
        /// The team that took it.
        team: Team,
        /// Whether the node is a tower (destroyed) rather than a graveyard (captured).
        is_tower: bool,
    },
    /// `mine`'s owner changed to `team` (`None` = reverted to neutral). upstream:
    /// `BattleGroundAV::ChangeMineOwner`.
    MineClaimed {
        /// The mine whose owner changed.
        mine: AvMine,
        /// The new owner, or `None` when it reverts to neutral.
        team: Option<Team>,
    },
}

/// The Alterac Valley match state. upstream: `BattleGroundAV`.
#[derive(Debug, Clone)]
pub struct AlteracValley {
    alliance_reinforcements: u32,
    horde_reinforcements: u32,
    alliance_informed_near_lose: bool,
    horde_informed_near_lose: bool,
    /// Per-node capture state, indexed by [`AvNode::index`]. upstream: `m_nodes`.
    nodes: [AvNodeState; 15],
    /// Per-mine ownership state, indexed by [`AvMine::index`]. upstream: `m_mineOwner` et al.
    mines: [AvMineState; 2],
    /// Each team's nine Alterac Valley quest turn-in counters, rows indexed alliance 0 / horde 1.
    /// Counter 0 (armour scraps) is the one that gates a visible change — the graveyard-guard rank —
    /// the rest are quotas the match logs as they are met. upstream: `m_teamQuestStatus`.
    team_quest_status: [[u32; AV_QUEST_COUNTERS]; 2],
    winner: Option<Team>,
}

impl Default for AlteracValley {
    fn default() -> Self {
        AlteracValley {
            alliance_reinforcements: INITIAL_REINFORCEMENTS,
            horde_reinforcements: INITIAL_REINFORCEMENTS,
            alliance_informed_near_lose: false,
            horde_informed_near_lose: false,
            nodes: AvNode::ALL.map(AvNodeState::initial),
            mines: [AvMineState::default(); 2],
            // upstream: `BattleGroundAV::Reset`'s `m_teamQuestStatus[i][j] = 0` double loop.
            team_quest_status: [[0; AV_QUEST_COUNTERS]; 2],
            winner: None,
        }
    }
}

impl AlteracValley {
    /// A fresh match (both teams at [`INITIAL_REINFORCEMENTS`]). upstream: `BattleGroundAV::Reset`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `team`'s reinforcement pool.
    #[must_use]
    pub fn reinforcements(&self, team: Team) -> u32 {
        match team {
            Team::Alliance => self.alliance_reinforcements,
            Team::Horde => self.horde_reinforcements,
        }
    }

    /// The winner, once decided.
    #[must_use]
    pub fn winner(&self) -> Option<Team> {
        self.winner
    }

    fn reinforcements_mut(&mut self, team: Team) -> &mut u32 {
        match team {
            Team::Alliance => &mut self.alliance_reinforcements,
            Team::Horde => &mut self.horde_reinforcements,
        }
    }

    fn informed_near_lose(&self, team: Team) -> bool {
        match team {
            Team::Alliance => self.alliance_informed_near_lose,
            Team::Horde => self.horde_informed_near_lose,
        }
    }

    fn informed_near_lose_mut(&mut self, team: Team) -> &mut bool {
        match team {
            Team::Alliance => &mut self.alliance_informed_near_lose,
            Team::Horde => &mut self.horde_informed_near_lose,
        }
    }

    /// Adds `points` to (positive) or removes from (negative) `team`'s reinforcement pool, flooring
    /// at zero. A removal that empties the pool wins the match for the other team; one that crosses
    /// [`NEAR_LOSE`] warns once. A finished match ignores further changes. upstream:
    /// `BattleGroundAV::UpdateScore`.
    pub fn update_score(&mut self, team: Team, points: i32) -> Vec<AvEvent> {
        if points < 0 {
            self.lose_reinforcements(team, points.unsigned_abs())
        } else {
            self.gain_reinforcements(team, points.unsigned_abs())
        }
    }

    /// Removes `amount` reinforcements from `team` (flooring at zero), winning for the other team if
    /// the pool empties and warning once on crossing [`NEAR_LOSE`]. upstream: the `points < 0` arm of
    /// `UpdateScore`.
    fn lose_reinforcements(&mut self, team: Team, amount: u32) -> Vec<AvEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let new_value = self.reinforcements(team).saturating_sub(amount);
        *self.reinforcements_mut(team) = new_value;

        let mut events = vec![AvEvent::Reinforcements {
            team,
            value: new_value,
        }];
        if new_value == 0 {
            let winner = team.opposite();
            self.winner = Some(winner);
            events.push(AvEvent::Won { team: winner });
        } else if new_value < NEAR_LOSE && !self.informed_near_lose(team) {
            *self.informed_near_lose_mut(team) = true;
            events.push(AvEvent::NearLose { team });
        }
        events
    }

    /// Adds `amount` reinforcements to `team` (e.g. a held mine ticking). upstream: the `points > 0`
    /// arm of `UpdateScore`.
    fn gain_reinforcements(&mut self, team: Team, amount: u32) -> Vec<AvEvent> {
        if self.winner.is_some() || amount == 0 {
            return Vec::new();
        }
        let new_value = self.reinforcements(team) + amount;
        *self.reinforcements_mut(team) = new_value;
        vec![AvEvent::Reinforcements {
            team,
            value: new_value,
        }]
    }

    /// A player of `team` died: their team loses one reinforcement. upstream:
    /// `BattleGroundAV::HandleKillPlayer` → `UpdateScore(team, -1)`.
    pub fn player_killed(&mut self, team: Team) -> Vec<AvEvent> {
        self.lose_reinforcements(team, 1)
    }

    /// A tower owned by `team` was destroyed: that team loses [`RES_TOWER`] reinforcements. upstream:
    /// the `UpdateScore(ownerTeam, -BG_AV_RES_TOWER)` on tower destruction.
    pub fn tower_destroyed(&mut self, team: Team) -> Vec<AvEvent> {
        self.lose_reinforcements(team, RES_TOWER)
    }

    /// `team`'s captain was slain: that team loses [`RES_CAPTAIN`] reinforcements. upstream:
    /// `BattleGroundAV::HandleKillUnit` → `UpdateScore(team, -BG_AV_RES_CAPTAIN)`.
    pub fn captain_slain(&mut self, team: Team) -> Vec<AvEvent> {
        self.lose_reinforcements(team, RES_CAPTAIN)
    }

    /// `team`'s general (Vanndar / Drek'Thar) was slain: the other team wins outright. upstream:
    /// `BattleGroundAV::HandleKillUnit` → `EndBattleGround(otherTeam)`.
    pub fn general_slain(&mut self, team: Team) -> Vec<AvEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let winner = team.opposite();
        self.winner = Some(winner);
        vec![AvEvent::Won { team: winner }]
    }

    /// The owner of `node` (`None` = neutral).
    #[must_use]
    pub fn node_owner(&self, node: AvNode) -> Option<Team> {
        self.node_state(node).owner
    }

    /// Whether `attacker`'s enemy general (Drek'Thar for the Alliance, Vanndar for the Horde) is
    /// vulnerable: none of the enemy's defensive towers + keep graveyard is still enemy-*controlled*
    /// (a contested or fallen one no longer guards the boss). upstream: the end-boss tower-status
    /// block of `BGTactics::SelectAvObjective{Alliance,Horde}`.
    #[must_use]
    pub fn enemy_general_vulnerable(&self, attacker: Team) -> bool {
        let enemy = attacker.opposite();
        let nodes: [AvNode; 5] = match enemy {
            Team::Horde => [
                AvNode::IcebloodTower,
                AvNode::TowerPoint,
                AvNode::FrostwolfEast,
                AvNode::FrostwolfWest,
                AvNode::FrostwolfHut,
            ],
            Team::Alliance => [
                AvNode::DunbaldarSouth,
                AvNode::DunbaldarNorth,
                AvNode::IcewingBunker,
                AvNode::StoneheartBunker,
                AvNode::FirstAidStation,
            ],
        };
        nodes
            .iter()
            .all(|&n| self.node_owner(n) != Some(enemy) || self.node_assaulted(n))
    }

    /// Whether `node` is currently being assaulted (vs controlled).
    #[must_use]
    pub fn node_assaulted(&self, node: AvNode) -> bool {
        matches!(self.node_state(node).state, PointState::Assaulted)
    }

    /// How many of `team`'s own towers it still holds (never destroyed by the enemy). A tower's
    /// `total_owner` only changes when it is destroyed, so a tower still owned by its starting team
    /// has survived. upstream: `m_homeTowersControlled`.
    #[must_use]
    pub fn surviving_home_towers(&self, team: Team) -> u32 {
        let count = AvNode::ALL
            .iter()
            .filter(|node| {
                node.is_tower()
                    && node.initial_owner() == Some(team)
                    && self.node_state(**node).total_owner == Some(team)
            })
            .count();
        u32::try_from(count).unwrap_or(0)
    }

    /// How many nodes `team` currently controls — graveyards and towers alike, a tower it destroyed
    /// and holds included; a node under assault counts for nobody. Each pays the end-of-match
    /// "owned graveyard" reputation. upstream: the `gravesOwned` tally in
    /// `BattleGroundAV::EndBattleGround`, which loops over all `BG_AV_MAX_NODES` with
    /// `state == POINT_CONTROLLED && owner != TEAM_INDEX_NEUTRAL` (vmangos counts towers too).
    #[must_use]
    pub fn graves_owned(&self, team: Team) -> u32 {
        let count = AvNode::ALL
            .iter()
            .filter(|node| {
                self.node_state(**node).owner == Some(team)
                    && matches!(self.node_state(**node).state, PointState::Controlled)
            })
            .count();
        u32::try_from(count).unwrap_or(0)
    }

    /// How many mines `team` currently owns. upstream: the `minesOwned` tally in `EndBattleGround`.
    #[must_use]
    pub fn mines_owned(&self, team: Team) -> u32 {
        let count = AvMine::ALL
            .iter()
            .filter(|mine| self.mine_state(**mine).owner == Some(team))
            .count();
        u32::try_from(count).unwrap_or(0)
    }

    fn node_state(&self, node: AvNode) -> &AvNodeState {
        self.nodes
            .get(node.index())
            .expect("AvNode::index is 0..15")
    }

    fn node_state_mut(&mut self, node: AvNode) -> &mut AvNodeState {
        self.nodes
            .get_mut(node.index())
            .expect("AvNode::index is 0..15")
    }

    /// `team` clicked `node`'s controlled banner to assault it (it becomes contested with the capture
    /// timer running). A node already owned by, or fully owned by, `team` is ignored. upstream:
    /// `BattleGroundAV::ProcessPlayerAssaultsPoint` → `AssaultNode`.
    pub fn assault_node(&mut self, node: AvNode, team: Team) -> Vec<AvEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let state = self.node_state(node);
        if state.owner == Some(team) || state.total_owner == Some(team) {
            return Vec::new();
        }
        // A neutral previous owner (the first Snowfall take) takes longer.
        let timer = if state.prev_owner.is_some() {
            NODE_CAPTURE_MS
        } else {
            SNOWFALL_FIRST_CAPTURE_MS
        };
        let state = self.node_state_mut(node);
        state.timer_ms = timer;
        state.prev_owner = state.owner;
        state.owner = Some(team);
        state.state = PointState::Assaulted;
        vec![AvEvent::NodeAssaulted { node, team }]
    }

    /// `team` clicked `node`'s contested banner to defend it (it returns to controlled at once). The
    /// initial neutral-Snowfall click is routed to an assault instead. A node not assaulted, already
    /// owned by `team`, or whose previous owner is not `team`, is ignored. upstream:
    /// `BattleGroundAV::ProcessPlayerDefendsPoint` → `DefendNode`.
    pub fn defend_node(&mut self, node: AvNode, team: Team) -> Vec<AvEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let state = self.node_state(node);
        if state.owner == Some(team) || state.state != PointState::Assaulted {
            return Vec::new();
        }
        // The initial Snowfall capture arrives as a "defend" click but is really an assault.
        if state.total_owner.is_none() && node == AvNode::SnowfallGrave {
            return self.assault_node(node, team);
        }
        if state.prev_owner != Some(team) {
            return Vec::new();
        }
        let state = self.node_state_mut(node);
        state.prev_owner = state.owner;
        state.owner = Some(team);
        state.state = PointState::Controlled;
        state.timer_ms = 0;
        vec![AvEvent::NodeDefended { node, team }]
    }

    /// Advances every assaulted node's capture timer by `diff` ms, taking the node when it elapses
    /// (a tower's destruction also costs its old owner [`RES_TOWER`] reinforcements). upstream: the
    /// node-timer loop of `BattleGroundAV::Update` → `ProcessPlayerDestroyedPoint`.
    pub fn update(&mut self, diff: u32) -> Vec<AvEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let mut events = Vec::new();

        // Held mines tick reinforcements to their owner and revert to neutral on the reclaim timer.
        for mine in AvMine::ALL {
            let Some(team) = self.mine_state(mine).owner else {
                continue;
            };
            // upstream uses a strict `<` here, so a tick lands the update after the timer underflows.
            if self.mine_state(mine).tick_timer_ms < diff {
                self.mine_state_mut(mine).tick_timer_ms = MINE_TICK_MS;
                events.extend(self.gain_reinforcements(team, 1));
            } else {
                self.mine_state_mut(mine).tick_timer_ms -= diff;
            }
            if self.mine_state(mine).reclaim_timer_ms > diff {
                self.mine_state_mut(mine).reclaim_timer_ms -= diff;
            } else {
                events.extend(self.change_mine_owner(mine, None));
            }
        }

        for node in AvNode::ALL {
            let state = self.node_state(node);
            if state.state != PointState::Assaulted {
                continue;
            }
            if state.timer_ms > diff {
                self.node_state_mut(node).timer_ms -= diff;
            } else {
                events.extend(self.destroy_node(node));
            }
        }
        events
    }

    /// A node's assault timer elapsed: the assaulting team takes it. upstream: `DestroyNode` +
    /// `ProcessPlayerDestroyedPoint`.
    fn destroy_node(&mut self, node: AvNode) -> Vec<AvEvent> {
        let Some(team) = self.node_state(node).owner else {
            return Vec::new();
        };
        let state = self.node_state_mut(node);
        state.total_owner = state.owner;
        state.prev_owner = state.owner;
        state.state = PointState::Controlled;
        state.timer_ms = 0;

        let is_tower = node.is_tower();
        let mut events = vec![AvEvent::NodeCaptured {
            node,
            team,
            is_tower,
        }];
        if is_tower {
            // Destroying a tower costs its former defenders (the other team) reinforcements.
            events.extend(self.lose_reinforcements(team.opposite(), RES_TOWER));
        }
        events
    }

    /// The owner of `mine` (`None` = neutral).
    #[must_use]
    pub fn mine_owner(&self, mine: AvMine) -> Option<Team> {
        self.mine_state(mine).owner
    }

    fn mine_state(&self, mine: AvMine) -> &AvMineState {
        self.mines.get(mine.index()).expect("AvMine::index is 0..2")
    }

    fn mine_state_mut(&mut self, mine: AvMine) -> &mut AvMineState {
        self.mines
            .get_mut(mine.index())
            .expect("AvMine::index is 0..2")
    }

    /// Changes `mine`'s owner to `team` (`None` = neutral). Claiming for a team (re)arms the tick and
    /// reclaim timers; a redundant change is ignored. upstream: `BattleGroundAV::ChangeMineOwner`.
    pub fn change_mine_owner(&mut self, mine: AvMine, team: Option<Team>) -> Vec<AvEvent> {
        if self.winner.is_some() || self.mine_state(mine).owner == team {
            return Vec::new();
        }
        let state = self.mine_state_mut(mine);
        state.owner = team;
        if team.is_some() {
            state.reclaim_timer_ms = MINE_RECLAIM_MS;
            state.tick_timer_ms = MINE_TICK_MS;
        }
        vec![AvEvent::MineClaimed { mine, team }]
    }

    /// How many armour scraps `team` has handed in, and every other Alterac Valley quest counter it
    /// keeps. Indexed as upstream indexes `m_teamQuestStatus[teamIdx]` — see
    /// [`AlteracValley::handle_quest_complete`] for which quest feeds which slot.
    ///
    /// upstream: `BattleGroundAV::m_teamQuestStatus[teamIdx]`
    #[must_use]
    pub fn quest_status(&self, team: Team) -> [u32; AV_QUEST_COUNTERS] {
        // Destructured rather than indexed: `m_teamQuestStatus` is `[PVP_TEAM_COUNT][9]` and there
        // are exactly two teams, so the row is chosen without a fallible index.
        let [alliance, horde] = &self.team_quest_status;
        match team {
            Team::Alliance => *alliance,
            Team::Horde => *horde,
        }
    }

    /// Which of the four graveyard-defender ranks `team`'s captured graveyards field, from the
    /// armour scraps it has turned in: 0 (Defender) below 500, then Seasoned, Veteran and Champion
    /// at 500 / 1000 / 1500 — the 25th, 50th and 75th turn-in, each scrap quest being worth 20.
    ///
    /// The rank is the low half of the guard event's `event2`
    /// (`teamIndex * BG_AV_MAX_GRAVETYPES + rank`), so it selects which of the four creature sets
    /// `creature_battleground` holds for that graveyard is on the field.
    ///
    /// upstream: `BattleGroundAV::PopulateNode`'s `graveDefenderType` ladder
    #[must_use]
    pub fn grave_defender_type(&self, team: Team) -> u8 {
        let scraps = self.quest_status(team)[0];
        if scraps < 500 {
            0
        } else if scraps < 1000 {
            1
        } else if scraps < 1500 {
            2
        } else {
            3
        }
    }

    /// Books one Alterac Valley quest turn-in against `team`'s counters, returning what the match
    /// owes for it — `None` when the quest is not one Alterac Valley tracks.
    ///
    /// Every quest in the switch pays its team reputation; the armour-scrap chain additionally
    /// upgrades the guards standing at every graveyard that team controls, on the turn-in that
    /// crosses 500, 1000 or 1500 scraps.
    ///
    /// Two upstream defects are corrected here rather than carried, both filed in
    /// `docs/porting/UPSTREAM_BUGS.md`: `HandleQuestComplete` has no call site at all in the
    /// reference (U15), so none of this ever runs there, and its Ichman/Mulverick arm increments
    /// counter 3 but then tests counter 1 (U18).
    ///
    /// upstream: `BattleGroundAV::HandleQuestComplete`
    pub fn handle_quest_complete(&mut self, quest: u32, team: Team) -> Option<AvQuestOutcome> {
        let [alliance, horde] = &mut self.team_quest_status;
        let counters = match team {
            Team::Alliance => alliance,
            Team::Horde => horde,
        };
        let mut reputation: i32 = 0;
        let mut upgrades_graveyard_guards = false;
        match quest {
            QUEST_ARMOR_SCRAPS_A
            | QUEST_ARMOR_SCRAPS_A_REPEAT
            | QUEST_ARMOR_SCRAPS_H
            | QUEST_ARMOR_SCRAPS_H_REPEAT => {
                let scraps = bump(counters, 0, 20);
                reputation = 1;
                // 25, 50 and 75 turn-ins: the graveyard guards step up a rank.
                upgrades_graveyard_guards = matches!(scraps, 500 | 1000 | 1500);
            }
            QUEST_SLIDORES_FLEET | QUEST_GUSES_FLEET => {
                let done = bump(counters, 1, 1);
                reputation = 1;
                if done == 120 {
                    tracing::debug!(quest, ?team, "alterac valley: air-strike beacon quota met");
                }
            }
            QUEST_VIPORES_FLEET | QUEST_JEZTORS_FLEET => {
                let done = bump(counters, 2, 1);
                reputation = 2;
                if done == 60 {
                    tracing::debug!(quest, ?team, "alterac valley: air-strike beacon quota met");
                }
            }
            QUEST_ICHMANS_FLEET | QUEST_MULVERICKS_FLEET => {
                let done = bump(counters, 3, 1);
                reputation = 5;
                if done == 30 {
                    tracing::debug!(quest, ?team, "alterac valley: air-strike beacon quota met");
                }
            }
            // The 5-item turn-in counts as five of the 1-item one: upstream falls through from the
            // `+= 4` into the single-item arm's `+ 1`, for both the counter and the reputation.
            QUEST_CRYSTAL_CLUSTER
            | QUEST_GALLON_OF_BLOOD
            | QUEST_IVUS_FOREST_LORD
            | QUEST_LOKHOLAR_ICE_LORD => {
                let bulk = matches!(quest, QUEST_CRYSTAL_CLUSTER | QUEST_GALLON_OF_BLOOD);
                if bulk {
                    bump(counters, 4, 4);
                    reputation = 4;
                }
                let done = bump(counters, 4, 1);
                reputation += 1;
                if done >= 200 {
                    tracing::debug!(quest, ?team, "alterac valley: elemental lord quota met");
                }
            }
            QUEST_IRONDEEP_SUPPLIES_A | QUEST_COLDTOOTH_SUPPLIES_H => {
                let done = bump(counters, 5, 1);
                reputation = 2;
                if done == 28 && counters.get(6) == Some(&7) {
                    tracing::debug!(quest, ?team, "alterac valley: ground assault ready");
                }
            }
            QUEST_COLDTOOTH_SUPPLIES_A | QUEST_IRONDEEP_SUPPLIES_H => {
                let done = bump(counters, 6, 1);
                reputation = 3;
                if done == 7 && counters.get(5) == Some(&20) {
                    tracing::debug!(quest, ?team, "alterac valley: ground assault ready");
                }
            }
            QUEST_RAM_RIDING | QUEST_RAM_HIDE => {
                let done = bump(counters, 7, 1);
                reputation = 1;
                if done == 25 && counters.get(8) == Some(&25) {
                    tracing::debug!(quest, ?team, "alterac valley: rider assault ready");
                }
            }
            QUEST_EMPTY_STABLES_A | QUEST_EMPTY_STABLES_H => {
                let done = bump(counters, 8, 1);
                reputation = 1;
                if done == 25 && counters.get(7) == Some(&25) {
                    tracing::debug!(quest, ?team, "alterac valley: rider assault ready");
                }
            }
            _ => return None,
        }
        Some(AvQuestOutcome {
            reputation,
            upgrades_graveyard_guards,
        })
    }
}

/// How many quest counters each Alterac Valley team keeps. upstream: the `9` of
/// `m_teamQuestStatus[PVP_TEAM_COUNT][9]`.
pub const AV_QUEST_COUNTERS: usize = 9;

/// The reputation faction an Alliance Alterac Valley turn-in pays into (Stormpike Guard). upstream:
/// `BG_AV_FACTION_ID_STORMPIKE`.
pub const FACTION_STORMPIKE: u32 = 730;
/// The reputation faction a Horde Alterac Valley turn-in pays into (Frostwolf Clan). upstream:
/// `BG_AV_FACTION_ID_FROSTWOLF`.
pub const FACTION_FROSTWOLF: u32 = 729;

/// The faction an Alterac Valley turn-in by `team` pays reputation into. upstream: the
/// `avTeamFactions[]` pair / `HandleQuestComplete`'s `RewardReputationToTeam` argument.
#[must_use]
pub const fn quest_reputation_faction(team: Team) -> u32 {
    match team {
        Team::Alliance => FACTION_STORMPIKE,
        Team::Horde => FACTION_FROSTWOLF,
    }
}

/// What one tracked Alterac Valley quest turn-in owes the turning-in team: reputation for everyone
/// on it, and — on the scrap turn-in that crosses a rank boundary — a guard upgrade at every
/// graveyard it controls.
///
/// upstream: the `reputation` local and the `PopulateNode` loop of
/// `BattleGroundAV::HandleQuestComplete`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvQuestOutcome {
    /// Reputation to award every player of the team, in the team's own Alterac Valley faction.
    /// upstream: `RewardReputationToTeam(avTeamFactions[teamIdx], reputation, team)`.
    pub reputation: i32,
    /// Whether this turn-in crossed an armour-scrap rank boundary, so every graveyard the team
    /// controls must re-field its guards a rank higher. upstream: the `PopulateNode` loop.
    pub upgrades_graveyard_guards: bool,
}

/// Adds `by` to quest counter `slot` of one team's row and returns its new value — the
/// `m_teamQuestStatus[teamIdx][n] += x` of every arm of `HandleQuestComplete`, with the index
/// bounds-checked once instead of nine times.
fn bump(counters: &mut [u32; AV_QUEST_COUNTERS], slot: usize, by: u32) -> u32 {
    let counter = counters
        .get_mut(slot)
        .expect("every call site names a literal slot below AV_QUEST_COUNTERS");
    *counter += by;
    *counter
}

/// Armour Scraps (Alliance, first turn-in). upstream: `BG_AV_QUEST_ARMOR_SCRAPS_A`.
const QUEST_ARMOR_SCRAPS_A: u32 = 7223;
/// More Armor Scraps (Alliance, repeatable). upstream: `BG_AV_QUEST_ARMOR_SCRAPS_A_REPEAT`.
const QUEST_ARMOR_SCRAPS_A_REPEAT: u32 = 6781;
/// Enemy Booty (Horde, first turn-in). upstream: `BG_AV_QUEST_ARMOR_SCRAPS_H`.
const QUEST_ARMOR_SCRAPS_H: u32 = 7224;
/// More Booty! (Horde, repeatable). upstream: `BG_AV_QUEST_ARMOR_SCRAPS_H_REPEAT`.
const QUEST_ARMOR_SCRAPS_H_REPEAT: u32 = 6741;
/// Call of Air - Slidore's Fleet (Alliance). upstream: `BG_AV_QUEST_SLIDORES_FLEET`.
const QUEST_SLIDORES_FLEET: u32 = 6942;
/// Call of Air - Vipore's Fleet (Alliance). upstream: `BG_AV_QUEST_VIPORES_FLEET`.
const QUEST_VIPORES_FLEET: u32 = 6941;
/// Call of Air - Ichman's Fleet (Alliance). upstream: `BG_AV_QUEST_ICHMANS_FLEET`.
const QUEST_ICHMANS_FLEET: u32 = 6943;
/// Call of Air - Guse's Fleet (Horde). upstream: `BG_AV_QUEST_GUSES_FLEET`.
const QUEST_GUSES_FLEET: u32 = 6825;
/// Call of Air - Jeztor's Fleet (Horde). upstream: `BG_AV_QUEST_JEZTORS_FLEET`.
const QUEST_JEZTORS_FLEET: u32 = 6826;
/// Call of Air - Mulverick's Fleet (Horde). upstream: `BG_AV_QUEST_MULVERICKS_FLEET`.
const QUEST_MULVERICKS_FLEET: u32 = 6827;
/// Crystal Cluster (Alliance, five crystals at once). upstream: `BG_AV_QUEST_CRYSTAL_CLUSTER`.
const QUEST_CRYSTAL_CLUSTER: u32 = 7386;
/// A Gallon of Blood (Horde, five vials at once). upstream: `BG_AV_QUEST_GALLON_OF_BLOOD`.
const QUEST_GALLON_OF_BLOOD: u32 = 7385;
/// Ivus the Forest Lord (Alliance, one crystal). upstream: `BG_AV_QUEST_IVUS_FOREST_LORD`.
const QUEST_IVUS_FOREST_LORD: u32 = 6881;
/// Lokholar the Ice Lord (Horde, one vial). upstream: `BG_AV_QUEST_LOKHOLAR_ICE_LORD`.
const QUEST_LOKHOLAR_ICE_LORD: u32 = 6801;
/// Irondeep Supplies (Alliance — the mine nearest their start). upstream:
/// `BG_AV_QUEST_IRONDEEP_SUPPLIES_A`.
const QUEST_IRONDEEP_SUPPLIES_A: u32 = 5892;
/// Coldtooth Supplies (Horde — the mine nearest their start). upstream:
/// `BG_AV_QUEST_COLDTOOTH_SUPPLIES_H`.
const QUEST_COLDTOOTH_SUPPLIES_H: u32 = 5893;
/// Coldtooth Supplies (Alliance — the far mine). upstream: `BG_AV_QUEST_COLDTOOTH_SUPPLIES_A`.
const QUEST_COLDTOOTH_SUPPLIES_A: u32 = 6982;
/// Irondeep Supplies (Horde — the far mine). upstream: `BG_AV_QUEST_IRONDEEP_SUPPLIES_H`.
const QUEST_IRONDEEP_SUPPLIES_H: u32 = 6985;
/// Ram Riding Harnesses (Alliance). upstream: `BG_AV_QUEST_RAM_RIDING`.
const QUEST_RAM_RIDING: u32 = 7026;
/// Ram Hide Harnesses (Horde). upstream: `BG_AV_QUEST_RAM_HIDE`.
const QUEST_RAM_HIDE: u32 = 7002;
/// Empty Stables (Alliance). upstream: `BG_AV_QUEST_EMPTY_STABLES_A`.
const QUEST_EMPTY_STABLES_A: u32 = 7027;
/// Empty Stables (Horde). upstream: `BG_AV_QUEST_EMPTY_STABLES_H`.
const QUEST_EMPTY_STABLES_H: u32 = 7001;

#[cfg(test)]
mod tests {
    use super::{
        AlteracValley, AvEvent, AvMine, AvNode, FACTION_FROSTWOLF, FACTION_STORMPIKE,
        INITIAL_REINFORCEMENTS, MINE_RECLAIM_MS, MINE_TICK_MS, NEAR_LOSE, NODE_CAPTURE_MS,
        RES_CAPTAIN, RES_TOWER, SNOWFALL_FIRST_CAPTURE_MS, quest_reputation_faction,
    };
    use crate::bg_wsg::Team;

    #[test]
    fn enemy_general_is_vulnerable_only_when_its_defenses_fall() {
        // Arrange: the five Horde defensive nodes (towers + the Frostwolf keep graveyard) that guard
        // Drek'Thar from an Alliance assault.
        let defense = [
            AvNode::IcebloodTower,
            AvNode::TowerPoint,
            AvNode::FrostwolfEast,
            AvNode::FrostwolfWest,
            AvNode::FrostwolfHut,
        ];
        let mut av = AlteracValley::new();

        // Act / Assert: protected while any defense still stands.
        assert!(
            !av.enemy_general_vulnerable(Team::Alliance),
            "Drek'Thar is protected at the start"
        );
        for &node in &defense[..4] {
            av.assault_node(node, Team::Alliance);
        }
        av.update(NODE_CAPTURE_MS);
        assert!(
            !av.enemy_general_vulnerable(Team::Alliance),
            "one Horde tower still stands"
        );

        // The last defense falls → the general is vulnerable.
        av.assault_node(defense[4], Team::Alliance);
        av.update(NODE_CAPTURE_MS);
        assert!(av.enemy_general_vulnerable(Team::Alliance));
    }

    #[test]
    fn a_match_starts_with_full_reinforcements() {
        let av = AlteracValley::new();
        assert_eq!(av.reinforcements(Team::Alliance), INITIAL_REINFORCEMENTS);
        assert_eq!(av.reinforcements(Team::Horde), INITIAL_REINFORCEMENTS);
        assert_eq!(av.winner(), None);
    }

    #[test]
    fn a_player_death_costs_one_reinforcement() {
        // Arrange / Act
        let mut av = AlteracValley::new();
        let events = av.player_killed(Team::Horde);

        // Assert
        assert_eq!(av.reinforcements(Team::Horde), INITIAL_REINFORCEMENTS - 1);
        assert_eq!(
            events,
            vec![AvEvent::Reinforcements {
                team: Team::Horde,
                value: INITIAL_REINFORCEMENTS - 1,
            }]
        );
    }

    #[test]
    fn tower_and_captain_losses_apply_their_fixed_costs() {
        // Arrange
        let mut av = AlteracValley::new();

        // Act
        av.tower_destroyed(Team::Alliance);
        av.captain_slain(Team::Alliance);

        // Assert
        assert_eq!(
            av.reinforcements(Team::Alliance),
            INITIAL_REINFORCEMENTS - RES_TOWER - RES_CAPTAIN
        );
    }

    #[test]
    fn crossing_the_near_lose_threshold_warns_exactly_once() {
        // Arrange: drain Alliance to just above the threshold.
        let mut av = AlteracValley::new();
        let drain = INITIAL_REINFORCEMENTS - NEAR_LOSE; // leaves exactly NEAR_LOSE
        av.update_score(Team::Alliance, -(i32::try_from(drain).expect("fits")));
        assert_eq!(av.reinforcements(Team::Alliance), NEAR_LOSE);

        // Act: the next loss drops below NEAR_LOSE (warns), a further loss does not warn again.
        let first = av.update_score(Team::Alliance, -1);
        let second = av.update_score(Team::Alliance, -1);

        // Assert
        assert!(first.contains(&AvEvent::NearLose {
            team: Team::Alliance
        }));
        assert!(!second.contains(&AvEvent::NearLose {
            team: Team::Alliance
        }));
    }

    #[test]
    fn end_game_tallies_track_surviving_towers_graves_and_mines() {
        // Arrange: a fresh match — each side starts with 4 towers, 3 graveyards, no mines.
        let mut av = AlteracValley::new();
        assert_eq!(av.surviving_home_towers(Team::Alliance), 4);
        assert_eq!(av.surviving_home_towers(Team::Horde), 4);
        assert_eq!(
            av.graves_owned(Team::Alliance),
            7,
            "every controlled node counts — 3 graveyards and 4 towers"
        );
        assert_eq!(av.mines_owned(Team::Horde), 0);

        // Act: the Horde takes an Alliance bunker and a mine.
        av.assault_node(AvNode::DunbaldarSouth, Team::Horde);
        assert_eq!(
            av.graves_owned(Team::Horde),
            7,
            "a node under assault is not controlled, so it counts for nobody"
        );
        av.update(NODE_CAPTURE_MS);
        av.change_mine_owner(AvMine::Irondeep, Some(Team::Horde));

        // Assert: the Alliance lost a home tower; the Horde holds a mine.
        assert_eq!(av.surviving_home_towers(Team::Alliance), 3);
        assert_eq!(av.surviving_home_towers(Team::Horde), 4);
        assert_eq!(av.mines_owned(Team::Horde), 1);
        assert_eq!(
            av.graves_owned(Team::Horde),
            8,
            "the destroyed-and-held bunker is a controlled Horde node"
        );
        assert_eq!(av.graves_owned(Team::Alliance), 6);
    }

    #[test]
    fn emptying_a_pool_wins_for_the_other_team() {
        // Arrange
        let mut av = AlteracValley::new();

        // Act: wipe out the Horde pool.
        let events = av.update_score(
            Team::Horde,
            -(i32::try_from(INITIAL_REINFORCEMENTS).expect("fits")),
        );

        // Assert: Alliance wins, the match is locked.
        assert!(events.contains(&AvEvent::Won {
            team: Team::Alliance
        }));
        assert_eq!(av.winner(), Some(Team::Alliance));
        assert!(av.player_killed(Team::Alliance).is_empty());
    }

    #[test]
    fn nodes_start_with_their_default_owners() {
        let av = AlteracValley::new();
        assert_eq!(av.node_owner(AvNode::FirstAidStation), Some(Team::Alliance));
        assert_eq!(av.node_owner(AvNode::FrostwolfHut), Some(Team::Horde));
        assert_eq!(av.node_owner(AvNode::SnowfallGrave), None);
        assert!(!av.node_assaulted(AvNode::StormpikeGrave));
    }

    #[test]
    fn assaulting_an_enemy_graveyard_then_waiting_captures_it() {
        // Arrange: Horde assaults the Alliance Stormpike graveyard.
        let mut av = AlteracValley::new();
        let assault = av.assault_node(AvNode::StormpikeGrave, Team::Horde);
        assert_eq!(
            assault,
            vec![AvEvent::NodeAssaulted {
                node: AvNode::StormpikeGrave,
                team: Team::Horde,
            }]
        );
        assert!(av.node_assaulted(AvNode::StormpikeGrave));

        // Act: the full capture window elapses.
        let events = av.update(NODE_CAPTURE_MS);

        // Assert: Horde now owns it, no reinforcement loss (a graveyard).
        assert_eq!(av.node_owner(AvNode::StormpikeGrave), Some(Team::Horde));
        assert!(!av.node_assaulted(AvNode::StormpikeGrave));
        assert!(events.contains(&AvEvent::NodeCaptured {
            node: AvNode::StormpikeGrave,
            team: Team::Horde,
            is_tower: false,
        }));
        assert_eq!(av.reinforcements(Team::Alliance), INITIAL_REINFORCEMENTS);
    }

    #[test]
    fn destroying_a_tower_costs_the_owner_reinforcements() {
        // Arrange: Horde assaults an Alliance bunker.
        let mut av = AlteracValley::new();
        av.assault_node(AvNode::DunbaldarSouth, Team::Horde);

        // Act: the tower falls.
        let events = av.update(NODE_CAPTURE_MS);

        // Assert: the Alliance (former owner) loses RES_TOWER reinforcements.
        assert!(events.contains(&AvEvent::NodeCaptured {
            node: AvNode::DunbaldarSouth,
            team: Team::Horde,
            is_tower: true,
        }));
        assert_eq!(
            av.reinforcements(Team::Alliance),
            INITIAL_REINFORCEMENTS - RES_TOWER
        );
    }

    #[test]
    fn defending_an_assaulted_node_returns_it_to_the_owner() {
        // Arrange: Horde assaults a node the Alliance owns, then an Alliance player clicks it back.
        let mut av = AlteracValley::new();
        av.assault_node(AvNode::StoneheartGrave, Team::Horde);

        // Act
        let events = av.defend_node(AvNode::StoneheartGrave, Team::Alliance);

        // Assert: back under Alliance control, no capture.
        assert_eq!(
            events,
            vec![AvEvent::NodeDefended {
                node: AvNode::StoneheartGrave,
                team: Team::Alliance,
            }]
        );
        assert_eq!(av.node_owner(AvNode::StoneheartGrave), Some(Team::Alliance));
        assert!(!av.node_assaulted(AvNode::StoneheartGrave));
    }

    #[test]
    fn the_neutral_snowfall_graveyard_takes_the_longer_first_capture() {
        // Arrange: the first click on the neutral (controlled) Snowfall banner is an assault.
        let mut av = AlteracValley::new();
        let events = av.assault_node(AvNode::SnowfallGrave, Team::Alliance);
        assert_eq!(
            events,
            vec![AvEvent::NodeAssaulted {
                node: AvNode::SnowfallGrave,
                team: Team::Alliance,
            }]
        );

        // Act: a normal 4-minute wait is not yet enough (the first cap is 5 minutes).
        let early = av.update(NODE_CAPTURE_MS);
        assert!(early.is_empty());
        assert!(av.node_assaulted(AvNode::SnowfallGrave));

        // Assert: the remaining time completes the capture.
        let done = av.update(SNOWFALL_FIRST_CAPTURE_MS - NODE_CAPTURE_MS);
        assert!(done.contains(&AvEvent::NodeCaptured {
            node: AvNode::SnowfallGrave,
            team: Team::Alliance,
            is_tower: false,
        }));
        assert_eq!(av.node_owner(AvNode::SnowfallGrave), Some(Team::Alliance));
    }

    #[test]
    fn clicking_a_contested_neutral_snowfall_reassaults_for_the_other_team() {
        // Arrange: Alliance is mid-assault on the still-neutral Snowfall (total owner neutral).
        let mut av = AlteracValley::new();
        av.assault_node(AvNode::SnowfallGrave, Team::Alliance);

        // Act: a Horde click on the contested banner re-assaults rather than defending.
        let events = av.defend_node(AvNode::SnowfallGrave, Team::Horde);

        // Assert
        assert!(events.contains(&AvEvent::NodeAssaulted {
            node: AvNode::SnowfallGrave,
            team: Team::Horde,
        }));
        assert_eq!(av.node_owner(AvNode::SnowfallGrave), Some(Team::Horde));
    }

    #[test]
    fn mines_start_neutral_and_can_be_claimed() {
        // Arrange
        let mut av = AlteracValley::new();
        assert_eq!(av.mine_owner(AvMine::Irondeep), None);

        // Act
        let events = av.change_mine_owner(AvMine::Irondeep, Some(Team::Horde));

        // Assert
        assert_eq!(av.mine_owner(AvMine::Irondeep), Some(Team::Horde));
        assert_eq!(
            events,
            vec![AvEvent::MineClaimed {
                mine: AvMine::Irondeep,
                team: Some(Team::Horde),
            }]
        );
    }

    #[test]
    fn a_held_mine_ticks_a_reinforcement_to_its_owner() {
        // Arrange: Horde holds the Coldtooth mine; raise its pool a touch so a tick is visible.
        let mut av = AlteracValley::new();
        av.update_score(Team::Horde, -10);
        av.change_mine_owner(AvMine::Coldtooth, Some(Team::Horde));
        let before = av.reinforcements(Team::Horde);

        // Act: past a full mine-tick interval (upstream's strict `<` lands the tick once the timer
        // underflows the elapsed time).
        let events = av.update(MINE_TICK_MS + 1);

        // Assert: +1 reinforcement to Horde.
        assert_eq!(av.reinforcements(Team::Horde), before + 1);
        assert!(events.contains(&AvEvent::Reinforcements {
            team: Team::Horde,
            value: before + 1,
        }));
    }

    #[test]
    fn a_mine_reverts_to_neutral_after_the_reclaim_timer() {
        // Arrange: Alliance claims a mine.
        let mut av = AlteracValley::new();
        av.change_mine_owner(AvMine::Irondeep, Some(Team::Alliance));

        // Act: the full reclaim window elapses.
        let events = av.update(MINE_RECLAIM_MS);

        // Assert: the mine is neutral again.
        assert_eq!(av.mine_owner(AvMine::Irondeep), None);
        assert!(events.contains(&AvEvent::MineClaimed {
            mine: AvMine::Irondeep,
            team: None,
        }));
    }

    #[test]
    fn slaying_a_general_wins_for_the_other_team_at_once() {
        // Arrange
        let mut av = AlteracValley::new();

        // Act: the Horde general falls with both pools still full.
        let events = av.general_slain(Team::Horde);

        // Assert
        assert_eq!(
            events,
            vec![AvEvent::Won {
                team: Team::Alliance
            }]
        );
        assert_eq!(av.winner(), Some(Team::Alliance));
        assert_eq!(av.reinforcements(Team::Horde), INITIAL_REINFORCEMENTS);
    }

    /// The armour-scrap ladder, by number. A scrap quest is worth 20, so the rank steps at the 25th,
    /// 50th and 75th turn-in — and only ON those turn-ins does the match re-field the guards, which
    /// is why the boundary is `== 500` and not `>= 500`.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// `BattleGroundAV::HandleQuestComplete` (the scrap arm) + `BattleGroundAV::PopulateNode`
    /// (`graveDefenderType`)
    #[test]
    fn the_graveyard_guard_rank_steps_at_the_25th_50th_and_75th_scrap_turn_in() {
        /// "Armor Scraps" — the Alliance turn-in. upstream: `BG_AV_QUEST_ARMOR_SCRAPS_A`.
        const ARMOR_SCRAPS_A: u32 = 7223;

        let mut av = AlteracValley::new();
        assert_eq!(
            av.grave_defender_type(Team::Alliance),
            0,
            "a match opens at rank 0"
        );

        let mut upgraded_on: Vec<u32> = Vec::new();
        for turn_in in 1..=80u32 {
            let outcome = av
                .handle_quest_complete(ARMOR_SCRAPS_A, Team::Alliance)
                .expect("armour scraps are a tracked Alterac Valley quest");
            assert_eq!(outcome.reputation, 1, "a scrap turn-in pays 1 reputation");
            if outcome.upgrades_graveyard_guards {
                upgraded_on.push(turn_in);
            }
        }

        assert_eq!(
            upgraded_on,
            vec![25, 50, 75],
            "the guards are re-fielded on exactly the turn-ins that cross 500/1000/1500"
        );
        assert_eq!(av.quest_status(Team::Alliance)[0], 1600);
        assert_eq!(
            av.grave_defender_type(Team::Alliance),
            3,
            "past 1500 is the top rank"
        );
        // The counters are per team: the Horde has handed in nothing.
        assert_eq!(av.quest_status(Team::Horde)[0], 0);
        assert_eq!(av.grave_defender_type(Team::Horde), 0);
    }

    /// The five-item turn-in is five of the one-item one, in the counter AND in the reputation: the
    /// reference reaches it by falling out of the bulk arm into the single arm, so the bulk quest
    /// books `4 + 1` and pays `4 + 1`.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// `BattleGroundAV::HandleQuestComplete` (the deliberate `BG_AV_QUEST_CRYSTAL_CLUSTER`
    /// fallthrough into `BG_AV_QUEST_IVUS_FOREST_LORD`)
    #[test]
    fn the_bulk_elemental_turn_in_counts_and_pays_as_five_single_ones() {
        /// "Crystal Cluster" — five crystals at once (Alliance).
        const CRYSTAL_CLUSTER: u32 = 7386;
        /// "Ivus the Forest Lord" — one crystal (Alliance).
        const IVUS_FOREST_LORD: u32 = 6881;

        let mut bulk = AlteracValley::new();
        let bulk_outcome = bulk
            .handle_quest_complete(CRYSTAL_CLUSTER, Team::Alliance)
            .expect("the crystal cluster is a tracked quest");
        let mut single = AlteracValley::new();
        for _ in 0..5 {
            single
                .handle_quest_complete(IVUS_FOREST_LORD, Team::Alliance)
                .expect("Ivus the Forest Lord is a tracked quest");
        }

        assert_eq!(bulk_outcome.reputation, 5);
        assert_eq!(bulk.quest_status(Team::Alliance)[4], 5);
        assert_eq!(
            bulk.quest_status(Team::Alliance),
            single.quest_status(Team::Alliance),
            "five singles and one bulk leave the same counter"
        );
        assert!(
            !bulk_outcome.upgrades_graveyard_guards,
            "only the scrap chain moves the guards"
        );
    }

    /// A quest Alterac Valley does not track is not its business — no counter moves and no
    /// reputation is paid. upstream: `HandleQuestComplete`'s `default:` arm, which returns before
    /// `RewardReputationToTeam`.
    #[test]
    fn an_untracked_quest_books_nothing() {
        let mut av = AlteracValley::new();
        assert!(av.handle_quest_complete(1, Team::Alliance).is_none());
        assert_eq!(
            av.quest_status(Team::Alliance),
            [0; super::AV_QUEST_COUNTERS]
        );
    }

    /// Each side's turn-ins pay into its own Alterac Valley faction. upstream: `avTeamFactions`
    /// (`BG_AV_FACTION_ID_STORMPIKE` 730 / `BG_AV_FACTION_ID_FROSTWOLF` 729).
    #[test]
    fn a_turn_in_pays_reputation_into_its_own_sides_faction() {
        assert_eq!(quest_reputation_faction(Team::Alliance), FACTION_STORMPIKE);
        assert_eq!(quest_reputation_faction(Team::Horde), FACTION_FROSTWOLF);
        assert_eq!((FACTION_STORMPIKE, FACTION_FROSTWOLF), (730, 729));
    }
}
