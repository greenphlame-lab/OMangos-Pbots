//! Read-only inspection DTOs — the neutral vocabulary the inspection service
//! is built on.
//!
//! These are *projections*: flat, primitive, dependency-free mirrors of the
//! live server state that both the bot host (`playerbot-host`, which fills them
//! from a `BotState`) and the proto/admin layer (`vanilla-world`, which
//! maps them onto the generated tonic types) speak. They deliberately do **not**
//! borrow the live structures — a snapshot is a point-in-time copy that crosses
//! the map-task boundary by value, so nothing here references `playerbot` or
//! tonic/serde. They live next to [`UnitState`](crate::bot_host::UnitState) and
//! [`AuraInfo`](crate::bot_host::AuraInfo) in spirit: the same seam-crate role,
//! one layer up (whole-brain / whole-map rather than single-unit reads).
//!
//! The module is gated behind the `inspect` feature so a lean build drops the
//! whole inspection surface. The bot-brain DTOs here are only vocabulary; what
//! *produces* them (the `BotHost` brain methods, the brain-stream subscribers)
//! additionally needs `bot-debug`.

/// A requested set of bot-brain sections, as a small `Copy` bitset.
///
/// A snapshot is *sectioned*: the caller asks for exactly the subsystems it
/// wants and pays only for those (building a GOAP plan view or draining a BT
/// trace is not free). [`BotBrainSnapshot`]'s `Option` fields are `Some` iff
/// the matching bit was requested, so an empty section is "not asked for"
/// rather than "asked for and empty".
///
/// `bitflags` is not a workspace dependency, so this is a hand-rolled `u16`
/// wrapper rather than a derived flags type — nine flags, room to spare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BotSections(u16);

impl BotSections {
    /// Top-level macro-FSM state (World / Combat / Dead) and World sub-state.
    pub const FSM: Self = Self(1 << 0);
    /// BDI layer: active desire, committed intention, forced-command state.
    pub const BDI: Self = Self(1 << 1);
    /// GOAP layer: the current plan step and the strategy flags it drives.
    pub const GOAP: Self = Self(1 << 2);
    /// The per-bot blackboard, projected as `(key, value)` string pairs.
    pub const BLACKBOARD: Self = Self(1 << 3);
    /// The live behavior-tree trace (the repurposed disk-monitor capture).
    pub const BT_TRACE: Self = Self(1 << 4);
    /// The bot's threat table against its current attackers.
    pub const THREAT: Self = Self(1 << 5);
    /// The active raid/dungeon encounter FSM state.
    pub const ENCOUNTER: Self = Self(1 << 6);
    /// Group/raid coordination state (roster, tanks, main-assist).
    pub const GROUP: Self = Self(1 << 7);
    /// Vitals (health/power/level/alive/in-combat/position).
    pub const VITALS: Self = Self(1 << 8);
    /// The spatial overlay view (design D32): position/facing, target/master/focus/pull lines,
    /// movement goal + planned path, leash, formation slot, flee/pull-return/hold spots and nearby
    /// hostiles — see [`SpatialView`]. Bit 11 (not 9) leaves room for the decision-trace bits added
    /// alongside it.
    pub const SPATIAL: Self = Self(1 << 11);

    /// No sections.
    pub const NONE: Self = Self(0);

    /// The cheap default tier streamed each tick: macro-FSM + vitals, plus the
    /// always-present current-target and active-BT-leaf fields carried on every
    /// [`BotBrainSnapshot`]. This is what a watcher gets without asking for more.
    pub const CORE: Self = Self(Self::FSM.0 | Self::VITALS.0);

    /// Every section.
    pub const ALL: Self = Self(
        Self::FSM.0
            | Self::BDI.0
            | Self::GOAP.0
            | Self::BLACKBOARD.0
            | Self::BT_TRACE.0
            | Self::THREAT.0
            | Self::ENCOUNTER.0
            | Self::GROUP.0
            | Self::VITALS.0
            | Self::SPATIAL.0,
    );

    /// Build a section set from a raw bit pattern, discarding any unknown bits.
    #[must_use]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// The raw bit pattern.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether every bit of `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether `self` and `other` share at least one bit.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Set every bit of `other`.
    pub const fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Clear every bit of `other`.
    pub const fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// Whether no section is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl Default for BotSections {
    /// The cheap [`CORE`](Self::CORE) tier — the streaming default.
    fn default() -> Self {
        Self::CORE
    }
}

impl core::ops::BitOr for BotSections {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for BotSections {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// A one-line listing of a live bot, for the `ListBots` directory.
///
/// The cheap roster row: enough to identify a bot and route a follow-up
/// `InspectBotBrain` to the right map, without building any section.
#[derive(Clone, Debug)]
pub struct BotSummary {
    /// The bot's raw player guid (its inspection handle).
    pub handle: u64,
    /// Display name.
    pub name: String,
    /// The map id the bot is currently on.
    pub map_id: u32,
    /// The instance id of that map (`0` for the open-world/continent map).
    pub instance_id: u32,
    /// Class id (`Player.class`): Warrior 1 … Druid 11.
    pub class: u8,
    /// Role bitmask (`BotRole`): TANK 1 / HEAL 2 / DPS 4.
    pub role: u8,
    /// The active macro-FSM state, as a stable label (`"World"`/`"Combat"`/`"Dead"`).
    pub active_fsm: String,
    /// The plain-language "why" line (design D32): one sentence saying what the bot is doing and
    /// what holds it back. Rendered from facts the bot captured on its last tick.
    pub why: String,
}

/// A bot's vitals — the cheap, always-present core of a brain snapshot.
#[derive(Clone, Copy, Debug)]
pub struct Vitals {
    /// Current health.
    pub health: u32,
    /// Maximum health.
    pub max_health: u32,
    /// Current active power.
    pub power: u32,
    /// Maximum active power.
    pub max_power: u32,
    /// Wire power type: `0` mana, `1` rage, `3` energy.
    pub power_type: u8,
    /// Level.
    pub level: u8,
    /// Whether the bot is alive.
    pub alive: bool,
    /// Whether the bot is in combat.
    pub in_combat: bool,
    /// World x of the bot.
    pub x: f32,
    /// World y of the bot.
    pub y: f32,
    /// World z of the bot.
    pub z: f32,
}

/// One candidate desire the BDI layer scored this evaluation — the decision
/// rationale, including the *losing* options, not just the winner.
///
/// Mirrors one slot of `playerbot`'s `DesireScores` (`ScoredDesire`): the
/// desire kind, its computed urgency, and whether it is the currently active
/// (chosen) desire.
#[derive(Clone, Debug)]
pub struct DesireScore {
    /// The candidate desire, as a stable label.
    pub desire: String,
    /// Its scored urgency this evaluation (`0.0..=1.0`).
    pub score: f32,
    /// Whether this is the desire the BDI layer is currently acting on.
    pub chosen: bool,
}

/// The BDI (belief-desire-intention) layer, projected.
///
/// Mirrors the bot-relevant fields of `playerbot`'s `BdiState`/`Intention`
/// (the active desire, the committed intention, whether a player command has
/// forced it), as stable labels and primitives.
#[derive(Clone, Debug)]
pub struct BdiView {
    /// The currently active desire (forced command or autonomous), as a label.
    pub active_desire: String,
    /// The committed autonomous intention's desire, as a label.
    pub intention: String,
    /// Whether the intention changed on the tick this snapshot was taken.
    pub intention_changed: bool,
    /// Whether a player command is currently forcing the intention.
    pub forced: bool,
    /// The urgency score the committed intention was adopted at (`0.0..=1.0`).
    pub urgency: f32,
    /// Server time (ms) when BDI last re-scored desires.
    pub last_eval_ms: u64,
    /// Every candidate desire considered at the last BDI evaluation, with its
    /// score and the chosen one flagged — the *losing* options included.
    ///
    /// Sourced from the bot's last `DesireScores` table (every `DesireKind` is
    /// scored each evaluation, not just the winner), so all candidates are
    /// genuinely present. Reflects the most recent autonomous evaluation; while
    /// a player command forces the intention this table is the pre-force scores
    /// and `chosen` flags the forced desire (which may itself be a non-winner).
    pub candidates: Vec<DesireScore>,
}

/// The GOAP (goal-oriented action planning) layer, projected.
///
/// Mirrors the live `GoapPlan`/`PlanCache`: the current plan step and the BT
/// strategy flags that step drives.
#[derive(Clone, Debug)]
pub struct GoapView {
    /// The action being executed this step, as a label (`"none"` when the plan
    /// is empty or complete).
    pub current_action: String,
    /// Index of the step currently being executed.
    pub plan_step: u8,
    /// Number of valid steps in the plan (`0` = no plan).
    pub plan_len: u8,
    /// The goal the plan was built to satisfy, as a label.
    pub goal: String,
    /// The `StrategyFlags` bitmask the current step writes for the BT.
    pub strategy_flags: u32,
    /// The full ordered plan — every action label in execution order, not just
    /// the current step. `plan_step` indexes into this (so a UI can highlight
    /// the active step and grey out the completed/pending ones). Empty when
    /// there is no plan; its length equals `plan_len`.
    pub steps: Vec<String>,
}

/// One scored child of an active `UtilitySelector` composite — the per-option
/// utility the selector computed when it picked a child this tick.
///
/// Mirrors a `(score, node)` pair of `playerbot`'s `UtilitySelector`: the
/// child's label, its utility score, and whether it is the child the selector
/// ran (the winner).
#[derive(Clone, Debug)]
pub struct NodeScore {
    /// The child node, as a label.
    pub node: String,
    /// The utility score the selector ranked it by.
    pub score: f32,
    /// Whether this is the child the selector ran (highest-scoring success).
    pub chosen: bool,
}

/// The live behavior-tree trace for one tick.
///
/// This is the *repurposed* disk-monitor capture: the same BT-path build and
/// `ctx.monitor()` diagnostic lines that used to be flushed to
/// `playerbot-data/monitor_<hex>`, now drained into a snapshot instead of a
/// file. `BT_TRACE` capture is enabled per-bot by an active subscription.
#[derive(Clone, Debug)]
pub struct BtTraceView {
    /// The active leaf of the tree this tick (the node that ran), as a path string.
    pub active_leaf: String,
    /// The full active-path string from root to leaf.
    pub path: String,
    /// The diagnostic lines emitted via `ctx.monitor()` during the tick.
    pub lines: Vec<String>,
    /// The scored children of every `UtilitySelector` evaluated on the active
    /// path this tick, with the winner flagged — the *losing* BT options.
    ///
    /// Captured into the BT-trace path when tracing is active. The current bot
    /// trees are built from the hand-written `Bt` enum (plain `Seq`/`Sel`
    /// composites with no per-child utility scoring), so no `UtilitySelector`
    /// is on a live tree today and this is empty in practice; the capture is
    /// wired so that any `UtilitySelector` placed on a traced path will record
    /// its children's scores here without further plumbing.
    pub utility_scores: Vec<NodeScore>,
    /// The decision trace of the last traced tick (design D32): every behaviour-tree node the tick
    /// visited, in visit order (pre-order, `depth` gives the nesting), with its result, its stated
    /// reason and whether it is on the winning path. Each tree the tick ran (primary, encounter
    /// overlay, maintenance) is a depth-0 root. Empty until a traced tick has run.
    pub decisions: Vec<DecisionNodeView>,
    /// Whether the tick visited more nodes than the trace keeps (the rest were dropped).
    pub decisions_truncated: bool,
    /// Server time of the traced tick the decisions and arbiter log come from, ms (`0` = none yet).
    pub traced_at_ms: u64,
    /// The movement arbiter's decision log for that tick: every movement request offered, which
    /// won and why the others were dropped.
    pub arbiter: Vec<ArbiterEntryView>,
}

/// What a behaviour-tree node returned, in a decision trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionResult {
    /// The node succeeded.
    Success,
    /// The node failed (its gate was shut / it could not act).
    Failure,
    /// The node started or continued a long-running action.
    Running,
}

/// One visited behaviour-tree node of a decision trace (design D32).
#[derive(Clone, Debug)]
pub struct DecisionNodeView {
    /// Nesting depth (`0` = a tree root).
    pub depth: u16,
    /// The node's label (variant or leaf name plus its key parameter).
    pub label: String,
    /// What it returned.
    pub result: DecisionResult,
    /// Why it decided that, when it said so; empty otherwise.
    pub reason: String,
    /// Whether it is on the winning path (returned non-failure under non-failing ancestors).
    pub on_path: bool,
}

/// One row of the movement arbiter's decision log (design D32).
#[derive(Clone, Debug)]
pub struct ArbiterEntryView {
    /// The requester's movement class (`"Follow"`, `"Combat"`, `"Coordinator"` …).
    pub class: String,
    /// The requested goal, as a short phrase.
    pub goal: String,
    /// Who asked: the behaviour-tree node or tick phase that issued it (empty when unknown).
    pub source: String,
    /// What the arbiter did with it: `"applied"`, `"already in effect"`, `"held by commitment"`,
    /// `"outranked"`, `"superseded"`.
    pub outcome: String,
    /// The outcome's detail (`"by Coordinator"`, `"Combat goal held 400ms"`); empty when none.
    pub detail: String,
    /// Whether this request is the tick's winner (applied or not).
    pub won: bool,
}

/// One row of a bot's threat table: an attacker and the threat it holds.
///
/// upstream: an entry of `Unit::GetThreatManager`'s ordered list (the head is
/// the current tank).
#[derive(Clone, Copy, Debug)]
pub struct ThreatEntry {
    /// The attacking unit's raw guid.
    pub attacker: u64,
    /// The threat value `attacker` holds against the bot.
    pub threat: f32,
}

/// The active raid/dungeon encounter FSM, projected.
///
/// Mirrors the bot-relevant accessors of `playerbot`'s `EncounterFsm` plus the
/// shared encounter coordination state.
#[derive(Clone, Debug)]
pub struct EncounterView {
    /// NPC entry id of the primary boss this FSM tracks (`0` if none).
    pub boss_entry: u32,
    /// Current phase id (interpretation is per-encounter; `0` = pre-pull).
    pub phase_id: u32,
    /// Whether the encounter has been pulled (boss engaged).
    pub active: bool,
    /// Whether the encounter is finished (boss dead or reset).
    pub done: bool,
    /// Heigan-style safe-zone hint (`1..=4`; `0` = not applicable).
    pub safe_zone_hint: u8,
}

/// The bot's group/raid coordination state, projected.
///
/// Mirrors the bot-relevant fields of `playerbot`'s `GroupState` /
/// `GroupCoordination` / `EncounterAssignments`.
#[derive(Clone, Debug)]
pub struct GroupView {
    /// The shared group registry key (`0` when the bot is solo).
    pub group_key: u64,
    /// Number of members in the group.
    pub member_count: u8,
    /// The main tank's raw guid (`0` if unassigned).
    pub main_tank: u64,
    /// The off-tank's raw guid (`0` if unassigned).
    pub off_tank: u64,
    /// The currently active tank (for tank swaps; `0` if unassigned).
    pub active_tank: u64,
    /// The group's main-assist target — the mob all DPS focus (`0` if none).
    pub main_assist_target: u64,
    /// Whether the group is in an active encounter (boss pulled).
    pub encounter_active: bool,
    /// The human this bot currently serves — its master's raw guid, or `0` when the bot is
    /// solo/autonomous. Set by the host's per-tick master resolution; a `MasterChanged` event fires on
    /// every edge. Surfaces the coordinator→bot channel: which human directs this bot.
    pub master: u64,
    /// The coordinator-assigned role/slot as a `BotRole` bitmask (TANK 1 / HEAL 2 / DPS 4; `0` when
    /// unassigned), distinct from the always-present intrinsic `role`. A `RoleAssigned` event set it.
    pub assigned_role: u8,
}

/// A sectioned, point-in-time snapshot of one bot's "brain".
///
/// The top-level identity, macro-FSM, current-target, active-BT-leaf and
/// [`Vitals`] fields are always present (the [`BotSections::CORE`] tier). Each
/// `Option` section is `Some` iff its matching [`BotSections`] bit was
/// requested when the snapshot was built.
#[derive(Clone, Debug)]
pub struct BotBrainSnapshot {
    /// The bot's raw player guid (its inspection handle).
    pub handle: u64,
    /// Display name.
    pub name: String,
    /// Class id (`Player.class`): Warrior 1 … Druid 11.
    pub class: u8,
    /// Role bitmask (`BotRole`): TANK 1 / HEAL 2 / DPS 4.
    pub role: u8,
    /// The active macro-FSM state, as a stable label (`"World"`/`"Combat"`/`"Dead"`).
    pub active_fsm: String,
    /// The World FSM sub-state, as a label (`"Follow"`/`"Grind"`/…); empty when
    /// the bot is not in the World macro-state.
    pub world_sub: String,
    /// The bot's current out-of-combat PURPOSE, as a label (`"quest_hub"`/`"gather"`/`"travel"`/`"town"`)
    /// — what an autonomous bot is pursuing between fights (see `playerbot::bot::purpose`). Always
    /// present (core tier); empty/`"town"` for a grouped bot, which serves its master instead.
    pub purpose: String,
    /// The bot's current melee/attack target (`0` if none) — part of the core tier.
    pub current_target: u64,
    /// The active behavior-tree leaf this tick, as a label — part of the core tier.
    pub active_leaf: String,
    /// The plain-language "why" line (design D32) — part of the core tier. See
    /// [`BotSummary::why`].
    pub why: String,
    /// Vitals — always present (the cheap core).
    pub vitals: Vitals,
    /// BDI layer; `Some` iff [`BotSections::BDI`] was requested.
    pub bdi: Option<BdiView>,
    /// GOAP layer; `Some` iff [`BotSections::GOAP`] was requested.
    pub goap: Option<GoapView>,
    /// Blackboard as `(key, value)` string pairs; `Some` iff
    /// [`BotSections::BLACKBOARD`] was requested.
    pub blackboard: Option<Vec<(String, String)>>,
    /// Live BT trace; `Some` iff [`BotSections::BT_TRACE`] was requested.
    pub bt_trace: Option<BtTraceView>,
    /// Threat table; `Some` iff [`BotSections::THREAT`] was requested.
    pub threat: Option<Vec<ThreatEntry>>,
    /// Encounter FSM; `Some` iff [`BotSections::ENCOUNTER`] was requested.
    pub encounter: Option<EncounterView>,
    /// Group coordination; `Some` iff [`BotSections::GROUP`] was requested.
    pub group: Option<GroupView>,
    /// Spatial overlay view; `Some` iff [`BotSections::SPATIAL`] was requested.
    pub spatial: Option<SpatialView>,
}

/// A world-space point (server frame: x north, y west, z up).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point3 {
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
}

impl Point3 {
    /// Build from an `(x, y, z)` tuple.
    #[must_use]
    pub const fn from_tuple((x, y, z): (f32, f32, f32)) -> Self {
        Self { x, y, z }
    }
}

/// Another unit the bot relates to (its target, master, focus …) and where that unit stood when
/// the view was captured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialUnit {
    /// The unit's raw guid.
    pub guid: u64,
    /// Its world position.
    pub pos: Point3,
}

/// The movement arbiter's winning (committed) goal — the one movement op the bot is executing.
#[derive(Clone, Debug, PartialEq)]
pub struct SpatialMoveGoal {
    /// The requester's authority, as a label (`"Idle"`/`"Loot"`/`"Follow"`/`"Combat"`/
    /// `"Coordinator"`/`"Flee"`/`"Commanded"`).
    pub class: String,
    /// The op, as a label (`"MoveTo"`/`"MoveAvoiding"`/`"Follow"`/`"Chase"`/`"Stop"`/`"Travel"`).
    pub kind: String,
    /// The destination point of a point/travel goal; for a follow/chase goal the resolved heel
    /// point (target position + offset); `None` for a stop or an uncaptured target.
    pub point: Option<Point3>,
    /// The followed/chased unit (`0` for a point goal).
    pub target: u64,
    /// The follow/chase offset distance, yards (`0` for a point goal).
    pub dist: f32,
    /// The follow/chase offset angle relative to the target's facing, radians.
    pub angle: f32,
    /// The destination map of a travel goal (`0` otherwise).
    pub map: u32,
}

/// The core travel executor's planned route (cross-zone / cross-map travel).
#[derive(Clone, Debug, PartialEq)]
pub struct SpatialTravel {
    /// The destination map.
    pub dest_map: u32,
    /// The destination point.
    pub dest: Point3,
    /// The point each planned leg heads for, in leg order.
    pub waypoints: Vec<Point3>,
    /// The leg being executed (index into `waypoints`).
    pub leg: u32,
}

/// The combat leash around the master (`Bt::CombatLeash`, `max_combat_range`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialLeash {
    /// The leash centre — the master's position.
    pub center: Point3,
    /// Beyond this many yards the bot breaks off and runs back.
    pub radius: f32,
    /// A returning bot stops returning inside this radius (the hysteresis, half the leash).
    pub return_radius: f32,
    /// Whether the bot is running back right now.
    pub returning: bool,
}

/// An active `pull` command (the blackboard's typed pull record).
#[derive(Clone, Debug, PartialEq)]
pub struct SpatialPull {
    /// The mob being pulled.
    pub target: SpatialUnit,
    /// Where a returning pull walks back to (`None` when the pull does not record one).
    pub return_pos: Option<Point3>,
    /// Whether the bot walks back to `return_pos` once the mob is coming.
    pub return_after: bool,
    /// How far the pull has got, as a label.
    pub phase: String,
}

/// A hostile unit near the bot, with an aggro hint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialHostile {
    /// The unit's raw guid.
    pub guid: u64,
    /// Its world position.
    pub pos: Point3,
    /// The bot's threat on it (`0.0` when none).
    pub threat: f32,
    /// Whether its current target is this bot (it has aggro on the bot).
    pub targets_me: bool,
    /// Whether it is in combat.
    pub in_combat: bool,
}

/// The bot's spatial intent, for the live 3D overlay (design D32 — own tooling, not a port).
///
/// Live map reads (other units' positions, the spline, the travel route, nearby hostiles) are
/// captured during the bot's tick while a spatial lease is held: the first request for this
/// section starts the lease, so the very first answer may carry `captured == false` and only the
/// bot-owned fields; the next tick fills the rest.
#[derive(Clone, Debug, PartialEq)]
pub struct SpatialView {
    /// Whether the map-read fields below were captured on a tick (false until the first tick after
    /// the spatial lease started).
    pub captured: bool,
    /// The map the bot is on.
    pub map_id: u32,
    /// The bot's position.
    pub position: Point3,
    /// The bot's facing, radians.
    pub orientation: f32,
    /// The bot's current attack target.
    pub target: Option<SpatialUnit>,
    /// The human (or leader) this bot serves.
    pub master: Option<SpatialUnit>,
    /// The group's focus — the coordinator's main-assist target.
    pub focus: Option<SpatialUnit>,
    /// An active pull.
    pub pull: Option<SpatialPull>,
    /// The movement arbiter's winning goal.
    pub move_goal: Option<SpatialMoveGoal>,
    /// The remaining waypoints of the in-flight movement spline (live position first).
    pub path: Vec<Point3>,
    /// The core travel route, when a travel job is active.
    pub travel: Option<SpatialTravel>,
    /// The combat leash, for a bot with a master on its map.
    pub leash: Option<SpatialLeash>,
    /// The formation slot the bot is following into (the heel point of its follow goal).
    pub formation_slot: Option<Point3>,
    /// The committed flee destination while it is live.
    pub flee_dest: Option<Point3>,
    /// The coordinator's hold-behind-the-tank spot.
    pub hold_spot: Option<Point3>,
    /// Hostile units near the bot, nearest first.
    pub hostiles: Vec<SpatialHostile>,
}

/// A one-line listing of a live map, for the `ListMaps` directory.
#[derive(Clone, Debug)]
pub struct MapSummary {
    /// The map id.
    pub map_id: u32,
    /// The instance id (`0` for the open-world/continent map).
    pub instance_id: u32,
    /// Whether this is an open-world (non-instanced) map.
    pub is_overworld: bool,
    /// The map's internal name, lowercased (e.g. `"azeroth"`); empty if unknown.
    pub name: String,
    /// Number of players currently resident on the map.
    pub player_count: u32,
    /// Number of creatures currently resident on the map.
    pub creature_count: u32,
    /// Number of server-side bots ticking on the map.
    pub bot_count: u32,
}

/// A detailed census of one live map: entity counts by kind, tick latency and
/// the command-queue backlog — the per-map health line a tool charts.
#[derive(Clone, Debug)]
pub struct MapDetail {
    /// The map id.
    pub map_id: u32,
    /// The instance id (`0` for the open-world/continent map).
    pub instance_id: u32,
    /// Number of players resident on the map.
    pub player_count: u32,
    /// Number of creatures resident on the map.
    pub creature_count: u32,
    /// Number of gameobjects resident on the map.
    pub gameobject_count: u32,
    /// Number of dynamic objects (spell areas, etc.) resident on the map.
    pub dynobject_count: u32,
    /// Number of corpses resident on the map.
    pub corpse_count: u32,
    /// Number of server-side bots ticking on the map.
    pub bot_count: u32,
    /// 50th-percentile tick time, milliseconds.
    pub tick_p50_ms: f64,
    /// 99th-percentile tick time, milliseconds.
    pub tick_p99_ms: f64,
    /// Worst observed tick time, milliseconds.
    pub tick_max_ms: f64,
    /// Pending entries in the map task's command queue (its backlog depth).
    pub queue_depth: u32,
    /// Creatures parked dormant (pool-, event- or condition-gated spawns not currently in the
    /// world), each held as a full `Creature`. A memory-heft signal: a heavy instance keeps many.
    pub dormant_creatures: u32,
    /// Gameobjects parked dormant, each held as a full `GameObject`. Memory-heft signal.
    pub dormant_objects: u32,
    /// Backup spawn candidates for random-entry creature spawn points (the pool re-roll pool),
    /// summed across all spawn points — each candidate is a full `Creature`. Memory-heft signal.
    pub creature_variants: u32,
    /// Backup spawn candidates for random-entry gameobject spawn points, summed. Memory-heft signal.
    pub gameobject_variants: u32,
    /// Live per-corpse/-object loot tables currently held. Should plateau with the live unlooted
    /// corpse count; a monotonic climb on a stable-population map flags a loot leak.
    pub loot_entries: u32,
}

/// One active aura on an entity, projected for [`EntityView`].
///
/// The wire-facing projection of [`AuraInfo`](crate::bot_host::AuraInfo) — kept
/// separate so the inspection surface does not couple to the bot-host read type.
#[derive(Clone, Copy, Debug)]
pub struct AuraView {
    /// The spell that applied the aura.
    pub spell_id: u32,
    /// Milliseconds until it wears off (`0` = permanent).
    pub duration_ms: u32,
    /// Stack count (≥ 1).
    pub stacks: u8,
    /// The raw guid of the caster.
    pub caster: u64,
    /// Whether the source spell is hostile (a debuff). Orthogonal to
    /// [`is_passive`](Self::is_passive) — read the two together.
    pub is_harmful: bool,
    /// Whether the aura holds no visible aura slot — a passive (a talent, a worn item's proc), or
    /// an aura that arrived with its half of the visible range full. It has neither a buff nor a
    /// debuff row on the client, so a viewer must render it as neither rather than as a debuff.
    pub is_passive: bool,
}

/// A full read-only view of one live entity (player, creature, …) — vitals,
/// position, auras, threat and the in-flight cast.
///
/// Assembled from the existing [`MapAccess`](crate::bot_host::MapAccess) reads.
#[derive(Clone, Debug)]
pub struct EntityView {
    /// The entity's raw guid.
    pub guid: u64,
    /// Display name (player name or creature template name); empty if unknown.
    pub name: String,
    /// Entity kind discriminant: `0` player, `1` creature, `2` gameobject,
    /// `3` dynamic object, `4` corpse.
    pub kind: u8,
    /// Class id (`0` for non-units).
    pub class: u8,
    /// Level.
    pub level: u8,
    /// Current health.
    pub health: u32,
    /// Maximum health.
    pub max_health: u32,
    /// Current active power.
    pub power: u32,
    /// Maximum active power.
    pub max_power: u32,
    /// Wire power type: `0` mana, `1` rage, `3` energy.
    pub power_type: u8,
    /// Whether the entity is alive.
    pub alive: bool,
    /// Whether the entity is in combat.
    pub in_combat: bool,
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
    /// Facing orientation, radians.
    pub orientation: f32,
    /// The map id the entity is on.
    pub map_id: u32,
    /// The entity's current melee/attack target (`0` if none).
    pub target: u64,
    /// The spell id of the entity's in-flight (non-channel) cast (`0` if none).
    pub cast_spell_id: u32,
    /// Progress of that cast, `0.0..=1.0` (`0.0` when not casting).
    pub cast_progress: f32,
    /// Whether the entity is channeling a spell.
    pub channeling: bool,
    /// The entity's active auras.
    pub auras: Vec<AuraView>,
    /// The entity's threat table (living attackers, highest threat first).
    pub threat: Vec<ThreatEntry>,
}

/// A lightweight entry from a spatial `EntitiesNear` query — cheaper than a
/// full [`EntityView`], for browsing what is around a point.
#[derive(Clone, Debug)]
pub struct NearbyEntity {
    /// The entity's raw guid.
    pub guid: u64,
    /// Display name; empty if unknown.
    pub name: String,
    /// Entity kind discriminant (see [`EntityView::kind`]).
    pub kind: u8,
    /// Distance from the query origin, world units.
    pub distance: f32,
    /// Health as a percentage `0..=100`.
    pub health_pct: u8,
    /// Whether the entity is alive.
    pub alive: bool,
    /// Whether the entity is hostile to the query's reference unit.
    pub hostile: bool,
}

#[cfg(test)]
mod tests {
    use super::BotSections;

    #[test]
    fn core_is_fsm_plus_vitals() {
        let core = BotSections::CORE;
        assert!(core.contains(BotSections::FSM));
        assert!(core.contains(BotSections::VITALS));
        assert!(!core.contains(BotSections::GOAP));
    }

    #[test]
    fn insert_and_remove_round_trip() {
        let mut s = BotSections::CORE;
        s.insert(BotSections::GOAP | BotSections::THREAT);
        assert!(s.contains(BotSections::GOAP));
        assert!(s.contains(BotSections::THREAT));
        s.remove(BotSections::GOAP);
        assert!(!s.contains(BotSections::GOAP));
        assert!(s.contains(BotSections::THREAT));
    }

    #[test]
    fn from_bits_truncate_drops_unknown_bits() {
        // Bit 9 and above are unused — they must not survive the round-trip.
        let s = BotSections::from_bits_truncate(0xFFFF);
        assert_eq!(s, BotSections::ALL);
        assert_eq!(BotSections::ALL.bits() & !0x09FF, 0);
        assert!(BotSections::ALL.contains(BotSections::SPATIAL));
    }

    #[test]
    fn empty_and_intersects() {
        assert!(BotSections::NONE.is_empty());
        assert!(BotSections::CORE.intersects(BotSections::FSM));
        assert!(!BotSections::CORE.intersects(BotSections::BDI));
    }

    #[test]
    fn default_is_core() {
        assert_eq!(BotSections::default(), BotSections::CORE);
    }
}
