//! Serde-serializable projections of the `WorldInspectService` protobuf responses.
//!
//! The generated `admin_proto` (prost) types are not `serde::Serialize`, and their `uint64` guid
//! fields would lose precision if emitted as JSON numbers (high-guid creatures set the upper bits,
//! exceeding 2^53). These DTOs mirror the proto messages one-for-one but render every guid as a
//! decimal string, so an MCP client receives lossless, self-describing JSON. Each `From<pb::T>`
//! conversion is the single mapping point from the wire type to the tool result.

use admin_proto::v1 as pb;
use serde::Serialize;

/// Render a protobuf `uint64` guid as a lossless decimal string (0 stays `"0"`).
fn guid(value: u64) -> String {
    value.to_string()
}

/// One live map's one-line summary (mirrors `pb::MapSummary`).
#[derive(Debug, Clone, Serialize)]
pub struct MapSummary {
    pub map_id: u32,
    pub instance_id: u32,
    pub is_overworld: bool,
    pub name: String,
    pub player_count: u32,
    pub creature_count: u32,
    pub bot_count: u32,
}

impl From<pb::MapSummary> for MapSummary {
    fn from(m: pb::MapSummary) -> Self {
        Self {
            map_id: m.map_id,
            instance_id: m.instance_id,
            is_overworld: m.is_overworld,
            name: m.name,
            player_count: m.player_count,
            creature_count: m.creature_count,
            bot_count: m.bot_count,
        }
    }
}

/// A detailed census of one live map (mirrors `pb::MapDetail`).
#[derive(Debug, Clone, Serialize)]
pub struct MapDetail {
    pub map_id: u32,
    pub instance_id: u32,
    pub player_count: u32,
    pub creature_count: u32,
    pub gameobject_count: u32,
    pub dynobject_count: u32,
    pub corpse_count: u32,
    pub bot_count: u32,
    pub tick_p50_ms: f64,
    pub tick_p99_ms: f64,
    pub tick_max_ms: f64,
    pub queue_depth: u32,
}

impl From<pb::MapDetail> for MapDetail {
    fn from(d: pb::MapDetail) -> Self {
        Self {
            map_id: d.map_id,
            instance_id: d.instance_id,
            player_count: d.player_count,
            creature_count: d.creature_count,
            gameobject_count: d.gameobject_count,
            dynobject_count: d.dynobject_count,
            corpse_count: d.corpse_count,
            bot_count: d.bot_count,
            tick_p50_ms: d.tick_p50_ms,
            tick_p99_ms: d.tick_p99_ms,
            tick_max_ms: d.tick_max_ms,
            queue_depth: d.queue_depth,
        }
    }
}

/// One active aura on an entity (mirrors `pb::AuraView`).
#[derive(Debug, Clone, Serialize)]
pub struct AuraView {
    pub spell_id: u32,
    pub duration_ms: u32,
    pub stacks: u32,
    pub caster: String,
    pub is_harmful: bool,
    /// No visible aura slot at all — a passive (talent, worn-item proc), or an aura that arrived
    /// with its half of the visible range full. Neither a buff nor a debuff row on the client.
    pub is_passive: bool,
}

impl From<pb::AuraView> for AuraView {
    fn from(a: pb::AuraView) -> Self {
        Self {
            spell_id: a.spell_id,
            duration_ms: a.duration_ms,
            stacks: a.stacks,
            caster: guid(a.caster),
            is_harmful: a.is_harmful,
            is_passive: a.is_passive,
        }
    }
}

/// One row of a threat table (mirrors `pb::ThreatEntry`).
#[derive(Debug, Clone, Serialize)]
pub struct ThreatEntry {
    pub attacker: String,
    pub threat: f32,
}

impl From<pb::ThreatEntry> for ThreatEntry {
    fn from(t: pb::ThreatEntry) -> Self {
        Self {
            attacker: guid(t.attacker),
            threat: t.threat,
        }
    }
}

/// A full read-only view of one live entity (mirrors `pb::EntityView`).
#[derive(Debug, Clone, Serialize)]
pub struct EntityView {
    pub guid: String,
    pub name: String,
    pub kind: u32,
    pub class: u32,
    pub level: u32,
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub power_type: u32,
    pub alive: bool,
    pub in_combat: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub map_id: u32,
    pub target: String,
    pub cast_spell_id: u32,
    pub cast_progress: f32,
    pub channeling: bool,
    pub auras: Vec<AuraView>,
    pub threat: Vec<ThreatEntry>,
}

impl From<pb::EntityView> for EntityView {
    fn from(ev: pb::EntityView) -> Self {
        Self {
            guid: guid(ev.guid),
            name: ev.name,
            kind: ev.kind,
            class: ev.class,
            level: ev.level,
            health: ev.health,
            max_health: ev.max_health,
            power: ev.power,
            max_power: ev.max_power,
            power_type: ev.power_type,
            alive: ev.alive,
            in_combat: ev.in_combat,
            x: ev.x,
            y: ev.y,
            z: ev.z,
            orientation: ev.orientation,
            map_id: ev.map_id,
            target: guid(ev.target),
            cast_spell_id: ev.cast_spell_id,
            cast_progress: ev.cast_progress,
            channeling: ev.channeling,
            auras: ev.auras.into_iter().map(AuraView::from).collect(),
            threat: ev.threat.into_iter().map(ThreatEntry::from).collect(),
        }
    }
}

/// A lightweight spatial-query entry (mirrors `pb::NearbyEntity`).
#[derive(Debug, Clone, Serialize)]
pub struct NearbyEntity {
    pub guid: String,
    pub name: String,
    pub kind: u32,
    pub distance: f32,
    pub health_pct: u32,
    pub alive: bool,
    pub hostile: bool,
}

impl From<pb::NearbyEntity> for NearbyEntity {
    fn from(n: pb::NearbyEntity) -> Self {
        Self {
            guid: guid(n.guid),
            name: n.name,
            kind: n.kind,
            distance: n.distance,
            health_pct: n.health_pct,
            alive: n.alive,
            hostile: n.hostile,
        }
    }
}

/// A one-line bot directory row (mirrors `pb::BotSummary`).
#[derive(Debug, Clone, Serialize)]
pub struct BotSummary {
    pub handle: String,
    pub name: String,
    pub map_id: u32,
    pub instance_id: u32,
    pub class: u32,
    pub role: u32,
    pub active_fsm: String,
    /// The plain-language "why" line: what the bot is doing and what holds it back.
    pub why: String,
}

impl From<pb::BotSummary> for BotSummary {
    fn from(b: pb::BotSummary) -> Self {
        Self {
            handle: guid(b.handle),
            name: b.name,
            map_id: b.map_id,
            instance_id: b.instance_id,
            class: b.class,
            role: b.role,
            active_fsm: b.active_fsm,
            why: b.why,
        }
    }
}

/// A bot's vitals — the always-present core of a brain snapshot (mirrors `pb::Vitals`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Vitals {
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub power_type: u32,
    pub level: u32,
    pub alive: bool,
    pub in_combat: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl From<pb::Vitals> for Vitals {
    fn from(v: pb::Vitals) -> Self {
        Self {
            health: v.health,
            max_health: v.max_health,
            power: v.power,
            max_power: v.max_power,
            power_type: v.power_type,
            level: v.level,
            alive: v.alive,
            in_combat: v.in_combat,
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

/// One candidate desire and its score from the last BDI evaluation (mirrors `pb::DesireScore`).
#[derive(Debug, Clone, Serialize)]
pub struct DesireScore {
    pub desire: String,
    pub score: f32,
    pub chosen: bool,
}

impl From<pb::DesireScore> for DesireScore {
    fn from(d: pb::DesireScore) -> Self {
        Self {
            desire: d.desire,
            score: d.score,
            chosen: d.chosen,
        }
    }
}

/// The BDI layer, projected (mirrors `pb::BdiView`).
#[derive(Debug, Clone, Serialize)]
pub struct BdiView {
    pub active_desire: String,
    pub intention: String,
    pub intention_changed: bool,
    pub forced: bool,
    pub urgency: f32,
    pub last_eval_ms: u64,
    /// Every candidate desire considered this evaluation with its score (the losing options too).
    pub candidates: Vec<DesireScore>,
}

impl From<pb::BdiView> for BdiView {
    fn from(b: pb::BdiView) -> Self {
        Self {
            active_desire: b.active_desire,
            intention: b.intention,
            intention_changed: b.intention_changed,
            forced: b.forced,
            urgency: b.urgency,
            last_eval_ms: b.last_eval_ms,
            candidates: b.candidates.into_iter().map(DesireScore::from).collect(),
        }
    }
}

/// The GOAP layer, projected (mirrors `pb::GoapView`).
#[derive(Debug, Clone, Serialize)]
pub struct GoapView {
    pub current_action: String,
    pub plan_step: u32,
    pub plan_len: u32,
    pub goal: String,
    pub strategy_flags: u32,
    /// The full ordered plan (action labels); `plan_step` indexes the active one.
    pub steps: Vec<String>,
}

impl From<pb::GoapView> for GoapView {
    fn from(g: pb::GoapView) -> Self {
        Self {
            current_action: g.current_action,
            plan_step: g.plan_step,
            plan_len: g.plan_len,
            goal: g.goal,
            strategy_flags: g.strategy_flags,
            steps: g.steps,
        }
    }
}

/// One scored child of a `UtilitySelector` on the active BT path (mirrors `pb::NodeScore`).
#[derive(Debug, Clone, Serialize)]
pub struct NodeScore {
    pub node: String,
    pub score: f32,
    pub chosen: bool,
}

impl From<pb::NodeScore> for NodeScore {
    fn from(n: pb::NodeScore) -> Self {
        Self {
            node: n.node,
            score: n.score,
            chosen: n.chosen,
        }
    }
}

/// The live behavior-tree trace for one tick (mirrors `pb::BtTraceView`).
#[derive(Debug, Clone, Serialize)]
pub struct BtTraceView {
    pub active_leaf: String,
    pub path: String,
    pub lines: Vec<String>,
    /// Scored children of any `UtilitySelector` on the active path (the winner flagged).
    pub utility_scores: Vec<NodeScore>,
    /// The decision trace of the last traced tick: every behaviour-tree node visited, pre-order
    /// (`depth` nests; depth 0 = a root: the engagement policy, then each tree), with its result,
    /// its stated reason and whether it is on the winning path.
    pub decisions: Vec<DecisionNode>,
    /// More nodes were visited than the trace keeps.
    pub decisions_truncated: bool,
    /// Server time of the traced tick (ms; 0 = no traced tick yet).
    pub traced_at_ms: u64,
    /// The movement arbiter's log for that tick: every request, which won and why the rest lost.
    pub arbiter: Vec<ArbiterEntry>,
}

impl From<pb::BtTraceView> for BtTraceView {
    fn from(t: pb::BtTraceView) -> Self {
        Self {
            active_leaf: t.active_leaf,
            path: t.path,
            lines: t.lines,
            utility_scores: t.utility_scores.into_iter().map(NodeScore::from).collect(),
            decisions: t.decisions.into_iter().map(DecisionNode::from).collect(),
            decisions_truncated: t.decisions_truncated,
            traced_at_ms: t.traced_at_ms,
            arbiter: t.arbiter.into_iter().map(ArbiterEntry::from).collect(),
        }
    }
}

/// One visited behaviour-tree node of a decision trace (mirrors `pb::DecisionNode`).
#[derive(Debug, Clone, Serialize)]
pub struct DecisionNode {
    pub depth: u32,
    pub label: String,
    /// `"success"` / `"failure"` / `"running"`.
    pub result: &'static str,
    /// Why the node decided that; empty when it stated nothing.
    pub reason: String,
    /// On the winning path.
    pub on_path: bool,
}

impl From<pb::DecisionNode> for DecisionNode {
    fn from(n: pb::DecisionNode) -> Self {
        let result = match n.result() {
            pb::DecisionResult::Success => "success",
            pb::DecisionResult::Failure => "failure",
            pb::DecisionResult::Running => "running",
            pb::DecisionResult::Unspecified => "unspecified",
        };
        Self {
            depth: n.depth,
            label: n.label,
            result,
            reason: n.reason,
            on_path: n.on_path,
        }
    }
}

/// One row of the movement arbiter's decision log (mirrors `pb::ArbiterEntry`).
#[derive(Debug, Clone, Serialize)]
pub struct ArbiterEntry {
    pub class: String,
    pub goal: String,
    /// The behaviour-tree node / tick phase that asked.
    pub source: String,
    /// `"applied"` / `"already in effect"` / `"held by commitment"` / `"outranked"` / `"superseded"`.
    pub outcome: String,
    pub detail: String,
    /// This request is the tick's winner.
    pub won: bool,
}

impl From<pb::ArbiterEntry> for ArbiterEntry {
    fn from(entry: pb::ArbiterEntry) -> Self {
        Self {
            class: entry.class,
            goal: entry.goal,
            source: entry.source,
            outcome: entry.outcome,
            detail: entry.detail,
            won: entry.won,
        }
    }
}

/// The active encounter FSM, projected (mirrors `pb::EncounterView`).
#[derive(Debug, Clone, Serialize)]
pub struct EncounterView {
    pub boss_entry: u32,
    pub phase_id: u32,
    pub active: bool,
    pub done: bool,
    pub safe_zone_hint: u32,
}

impl From<pb::EncounterView> for EncounterView {
    fn from(enc: pb::EncounterView) -> Self {
        Self {
            boss_entry: enc.boss_entry,
            phase_id: enc.phase_id,
            active: enc.active,
            done: enc.done,
            safe_zone_hint: enc.safe_zone_hint,
        }
    }
}

/// The bot's group/raid coordination state, projected (mirrors `pb::GroupView`).
#[derive(Debug, Clone, Serialize)]
pub struct GroupView {
    pub group_key: String,
    pub member_count: u32,
    pub main_tank: String,
    pub off_tank: String,
    pub active_tank: String,
    pub main_assist_target: String,
    pub encounter_active: bool,
    /// The human this bot serves (guid string; empty when solo/autonomous).
    pub master: String,
    /// Coordinator-assigned role bitmask (TANK 1 / HEAL 2 / DPS 4; 0 when unassigned).
    pub assigned_role: u32,
}

impl From<pb::GroupView> for GroupView {
    fn from(g: pb::GroupView) -> Self {
        Self {
            group_key: guid(g.group_key),
            member_count: g.member_count,
            main_tank: guid(g.main_tank),
            off_tank: guid(g.off_tank),
            active_tank: guid(g.active_tank),
            main_assist_target: guid(g.main_assist_target),
            encounter_active: g.encounter_active,
            master: guid(g.master),
            assigned_role: g.assigned_role,
        }
    }
}

/// One `(key, value)` blackboard pair (mirrors `pb::BlackboardEntry`).
#[derive(Debug, Clone, Serialize)]
pub struct BlackboardEntry {
    pub key: String,
    pub value: String,
}

impl From<pb::BlackboardEntry> for BlackboardEntry {
    fn from(entry: pb::BlackboardEntry) -> Self {
        Self {
            key: entry.key,
            value: entry.value,
        }
    }
}

/// A sectioned, point-in-time snapshot of one bot's "brain" (mirrors `pb::BotBrainSnapshot`).
///
/// The core identity, FSM, current target, active leaf and vitals are always present; every other
/// section is `Some` iff its `BotSection` bit was requested, and serializes as `null` otherwise so
/// the consumer can tell "not requested" from "requested but empty".
#[derive(Debug, Clone, Serialize)]
pub struct BotBrainSnapshot {
    pub handle: String,
    pub name: String,
    pub class: u32,
    pub role: u32,
    pub active_fsm: String,
    pub world_sub: String,
    /// Out-of-combat purpose: `"quest_hub"`/`"gather"`/`"travel"`/`"town"`.
    pub purpose: String,
    pub current_target: String,
    pub active_leaf: String,
    /// The plain-language "why" line.
    pub why: String,
    pub vitals: Vitals,
    pub bdi: Option<BdiView>,
    pub goap: Option<GoapView>,
    pub blackboard: Option<Vec<BlackboardEntry>>,
    pub bt_trace: Option<BtTraceView>,
    pub threat: Option<Vec<ThreatEntry>>,
    pub encounter: Option<EncounterView>,
    pub group: Option<GroupView>,
}

impl From<pb::BotBrainSnapshot> for BotBrainSnapshot {
    fn from(s: pb::BotBrainSnapshot) -> Self {
        Self {
            handle: guid(s.handle),
            name: s.name,
            class: s.class,
            role: s.role,
            active_fsm: s.active_fsm,
            world_sub: s.world_sub,
            purpose: s.purpose,
            current_target: guid(s.current_target),
            active_leaf: s.active_leaf,
            why: s.why,
            vitals: Vitals::from(s.vitals.unwrap_or_default()),
            bdi: s.bdi.map(BdiView::from),
            goap: s.goap.map(GoapView::from),
            blackboard: s
                .blackboard
                .map(|b| b.entries.into_iter().map(BlackboardEntry::from).collect()),
            bt_trace: s.bt_trace.map(BtTraceView::from),
            threat: s
                .threat
                .map(|t| t.entries.into_iter().map(ThreatEntry::from).collect()),
            encounter: s.encounter.map(EncounterView::from),
            group: s.group.map(GroupView::from),
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::indexing_slicing,
        reason = "serde_json Value indexing yields Null, it never panics"
    )]
    use super::{BotBrainSnapshot, pb};

    /// The decision trace, arbiter log and why line reach the JSON an agent reads, results spelt out.
    #[test]
    fn the_decision_trace_and_why_line_serialize_for_the_agent() {
        let frame = pb::BotBrainSnapshot {
            handle: 7,
            why: "Fighting Defias Thug (42%)".into(),
            bt_trace: Some(pb::BtTraceView {
                decisions: vec![pb::DecisionNode {
                    depth: 2,
                    label: "Loot".into(),
                    result: pb::DecisionResult::Failure as i32,
                    reason: "no corpse in 15y".into(),
                    on_path: false,
                }],
                traced_at_ms: 5,
                arbiter: vec![pb::ArbiterEntry {
                    class: "Combat".into(),
                    outcome: "applied".into(),
                    won: true,
                    ..pb::ArbiterEntry::default()
                }],
                ..pb::BtTraceView::default()
            }),
            ..pb::BotBrainSnapshot::default()
        };
        let json = serde_json::to_value(BotBrainSnapshot::from(frame)).expect("serializes");
        assert_eq!(json["why"], "Fighting Defias Thug (42%)");
        assert_eq!(json["bt_trace"]["decisions"][0]["result"], "failure");
        assert_eq!(
            json["bt_trace"]["decisions"][0]["reason"],
            "no corpse in 15y"
        );
        assert_eq!(json["bt_trace"]["arbiter"][0]["won"], true);
    }
}
