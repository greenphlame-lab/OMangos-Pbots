//! Bot-brain inspection: project a live [`BotState`] into the neutral
//! [`world_core::inspect`] DTOs.
//!
//! This is the read-only snapshot builder the [`world_core::bot_host::BotHost`]
//! seam calls (via `playerbot-host`). It lives here, next to the fields it
//! reads, because most of those fields and their projections — the blackboard
//! walk, the GOAP registry, the threat log, the BDI/encounter/group internals —
//! are crate-private to `playerbot`.
//!
//! The whole module is gated behind the `bot-debug` feature (default OFF): a
//! production build compiles no brain capture at all — not this projection, not
//! the per-tick [`refresh_cache`] — and the AI crate stays `world-core`-free.
//!
//! ## Why a cache
//!
//! [`BotHost::snapshot_bot`](world_core::bot_host::BotHost::snapshot_bot) is
//! `&self` and carries no live map, so it runs *between* ticks when the bot's
//! `World` interface is unbound (and would panic on any live read). The cheap,
//! always-present core fields — name, vitals, current target — are therefore
//! captured into [`InspectCache`] each tick (while the map *is* bound) by
//! [`refresh_cache`], and the snapshot reads the cache. The cognitive layers
//! (BDI/GOAP/blackboard/threat/encounter/group) are bot-owned state that needs
//! no map, so the snapshot projects those live.

use playerbot_world::World;
use playerbot_world::{ArbiterLogEntry, ArbiterOutcome};
use world_core::inspect::{
    ArbiterEntryView, BotBrainSnapshot, BotSections, BotSummary, BtTraceView, DecisionNodeView,
    DecisionResult, EncounterView, GroupView, NodeScore, ThreatEntry, Vitals,
};

use crate::bot::state::BotState;
use crate::engine::blackboard::Value;

/// Per-tick cache of the cheap core fields a between-ticks snapshot can't read
/// live (the `World` interface is unbound outside a tick). Filled by
/// [`refresh_cache`] while the map is bound; read by [`snapshot`] / [`summary`].
#[derive(Debug, Default, Clone)]
pub struct InspectCache {
    /// Display name, resolved once (it does not change over a bot's life).
    pub name: String,
    /// Current health.
    pub health: u32,
    /// Maximum health.
    pub max_health: u32,
    /// Current active power.
    pub power: u32,
    /// Maximum active power.
    pub max_power: u32,
    /// Wire power type (`0` mana, `1` rage, `3` energy).
    pub power_type: u8,
    /// Level.
    pub level: u8,
    /// Whether the bot is alive.
    pub alive: bool,
    /// Whether the bot is in combat.
    pub in_combat: bool,
    /// World position.
    pub x: f32,
    /// World position.
    pub y: f32,
    /// World position.
    pub z: f32,
    /// The bot's current melee/attack target (`0` if none).
    pub current_target: u64,
    /// The diagnostic lines emitted via `ctx.monitor()` on the last traced tick
    /// (the repurposed disk-monitor capture). Drained into [`BtTraceView`].
    pub trace_lines: Vec<String>,
    /// The per-child `UtilitySelector` scores captured on the last traced tick
    /// (the BT decision rationale). Drained into [`BtTraceView::utility_scores`].
    pub utility_scores: Vec<crate::engine::blackboard::UtilityScore>,
    /// The spatial-overlay capture (lease + last view, design D32); see
    /// [`crate::bot::inspect_spatial`].
    pub spatial: crate::bot::inspect_spatial::SpatialCapture,
    /// The last traced tick's decision trace and its server time (design D32). Drained into
    /// [`BtTraceView::decisions`].
    pub decisions: Option<(u64, crate::engine::decision::DecisionTrace)>,
    /// The movement arbiter's decision log of the last traced tick. Drained into
    /// [`BtTraceView::arbiter`].
    pub arbiter_log: Vec<ArbiterLogEntry>,
    /// The "why" line's facts, gathered on the last tick (design D32); rendered on demand into
    /// [`BotSummary::why`] / [`BotBrainSnapshot::why`].
    pub why: Option<crate::bot::why::WhyFacts>,
}

/// Refresh the per-tick [`InspectCache`] from live `self_*` reads. Must be
/// called inside the bound-map window of a tick.
pub fn refresh_cache<W: World + 'static>(bot: &mut BotState<W>) {
    if bot.inspect.name.is_empty() {
        bot.inspect.name = bot.interface.unit_name(bot.handle);
    }
    let pos = bot.self_pos();
    bot.inspect.health = bot.self_health();
    bot.inspect.max_health = bot.self_max_health();
    bot.inspect.power = bot.self_mana();
    bot.inspect.max_power = bot.self_max_mana();
    bot.inspect.power_type = bot.self_power_type();
    bot.inspect.level = bot.self_level();
    bot.inspect.alive = bot.self_is_alive();
    bot.inspect.in_combat = bot.self_in_combat();
    bot.inspect.x = pos.x;
    bot.inspect.y = pos.y;
    bot.inspect.z = pos.z;
    bot.inspect.current_target = bot.self_current_target();
    crate::bot::inspect_spatial::capture(bot);
    bot.inspect.why = Some(crate::bot::why::gather(bot));
}

/// The bot's "why" line from the facts its last tick gathered (empty before its first tick).
#[must_use]
pub fn why_line<W: World + 'static>(bot: &BotState<W>) -> String {
    bot.inspect
        .why
        .as_ref()
        .map(|facts| crate::bot::why::render(facts, &bot.why))
        .unwrap_or_default()
}

/// Project the cheap [`BotSummary`] directory row. `map_id`/`instance_id` come
/// from the owning host (the bot does not carry its map identity).
#[must_use]
pub fn summary<W: World + 'static>(bot: &BotState<W>, map_id: u32, instance_id: u32) -> BotSummary {
    BotSummary {
        handle: bot.handle,
        name: bot.inspect.name.clone(),
        map_id,
        instance_id,
        class: bot.class as u8,
        role: bot.role.0,
        active_fsm: fsm_label(bot),
        why: why_line(bot),
    }
}

/// Build a sectioned [`BotBrainSnapshot`] honouring `sections`. The identity,
/// macro-FSM, current-target, active-leaf and vitals core is always present;
/// each `Option` is `Some` iff its [`BotSections`] bit is set.
#[must_use]
pub fn snapshot<W: World + 'static>(bot: &BotState<W>, sections: BotSections) -> BotBrainSnapshot {
    let c = &bot.inspect;
    BotBrainSnapshot {
        handle: bot.handle,
        name: c.name.clone(),
        class: bot.class as u8,
        role: bot.role.0,
        active_fsm: fsm_label(bot),
        world_sub: world_sub_label(bot),
        purpose: bot.purpose.as_str().to_string(),
        current_target: c.current_target,
        active_leaf: active_leaf(&bot.last_bt_path).to_string(),
        why: why_line(bot),
        vitals: Vitals {
            health: c.health,
            max_health: c.max_health,
            power: c.power,
            max_power: c.max_power,
            power_type: c.power_type,
            level: c.level,
            alive: c.alive,
            in_combat: c.in_combat,
            x: c.x,
            y: c.y,
            z: c.z,
        },
        // BDI/GOAP are retired — the bot no longer scores desires or plans (see `bot::policy` +
        // `bot::purpose`). The snapshot fields remain for wire compatibility but are always empty; the
        // meaningful state is now `purpose` (out-of-combat intent), `current_target` (combat focus),
        // and `active_fsm`/`world_sub`. Requesting the BDI/GOAP sections yields `None`.
        bdi: None,
        goap: None,
        blackboard: sections
            .contains(BotSections::BLACKBOARD)
            .then(|| blackboard_view(bot)),
        bt_trace: sections
            .contains(BotSections::BT_TRACE)
            .then(|| bt_trace_view(bot)),
        threat: sections
            .contains(BotSections::THREAT)
            .then(|| threat_view(bot)),
        encounter: sections
            .contains(BotSections::ENCOUNTER)
            .then(|| encounter_view(bot)),
        group: sections
            .contains(BotSections::GROUP)
            .then(|| group_view(bot)),
        spatial: sections
            .contains(BotSections::SPATIAL)
            .then(|| crate::bot::inspect_spatial::view(bot)),
    }
}

/// The macro-FSM label (`"World"`/`"Combat"`/`"Dead"`).
fn fsm_label<W: World + 'static>(bot: &BotState<W>) -> String {
    format!("{:?}", bot.active_fsm)
}

/// The World sub-state label, or empty when the bot is not in the World macro-state.
fn world_sub_label<W: World + 'static>(bot: &BotState<W>) -> String {
    use crate::engine::macro_fsm::ActiveFsm;
    if bot.active_fsm == ActiveFsm::World {
        // `prev_world_sub` is reconciled to the current sub-state at the end of each tick.
        format!("{:?}", bot.prev_world_sub)
    } else {
        String::new()
    }
}

/// The leaf segment of a `" > "`-joined behavior-tree path (`""` when empty).
fn active_leaf(path: &str) -> &str {
    path.rsplit(" > ").next().unwrap_or("")
}

fn blackboard_view<W: World + 'static>(bot: &BotState<W>) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = bot
        .blackboard
        .iter_set()
        .map(|(key, value)| (format!("{key:?}"), format_value(value)))
        .collect();
    rows.extend(pull_view(bot.blackboard.pull.as_ref()));
    rows
}

/// The active pull record as `Pull.*` rows of the blackboard projection. The record is a typed
/// field beside the keyed blackboard, so `iter_set` never yields it; without these rows an
/// in-progress `pull` / `pull back` is invisible to the inspector and the MCP. Empty when no pull is
/// active.
fn pull_view(pull: Option<&crate::combat::pull::PullState>) -> Vec<(String, String)> {
    let Some(pull) = pull else {
        return Vec::new();
    };
    let row = |name: &str, value: String| (format!("Pull.{name}"), value);
    vec![
        row("target", format_value(Value::Handle(pull.target))),
        row("phase", format!("{:?}", pull.phase)),
        row("return_after", pull.return_after.to_string()),
        row(
            "position",
            pull.position.map_or_else(
                || "none".to_string(),
                |(x, y, z)| format_value(Value::Vec3(x, y, z)),
            ),
        ),
        row("timer_ms", pull.timer_ms.to_string()),
        row("started", pull.started.to_string()),
        row(
            "pet_react",
            pull.pet_react
                .map_or_else(|| "none".to_string(), |r| format!("{r:?}")),
        ),
    ]
}

/// Render a blackboard [`Value`] as a stable string for the generic map projection.
fn format_value(value: Value) -> String {
    match value {
        Value::None => "none".to_string(),
        Value::Handle(h) => format!("0x{h:X}"),
        Value::U32(v) => v.to_string(),
        Value::U64(v) => v.to_string(),
        Value::F32(v) => format!("{v:.3}"),
        Value::Bool(v) => v.to_string(),
        Value::Vec2(x, y) => format!("({x:.3}, {y:.3})"),
        Value::Vec3(x, y, z) => format!("({x:.3}, {y:.3}, {z:.3})"),
    }
}

fn bt_trace_view<W: World + 'static>(bot: &BotState<W>) -> BtTraceView {
    let utility_scores = bot
        .inspect
        .utility_scores
        .iter()
        .map(|score| NodeScore {
            node: score.node.clone(),
            score: score.score,
            chosen: score.chosen,
        })
        .collect();
    let (traced_at_ms, decisions, decisions_truncated) = match &bot.inspect.decisions {
        Some((at, trace)) => (
            *at,
            trace.nodes().iter().map(decision_node_view).collect(),
            trace.truncated(),
        ),
        None => (0, Vec::new(), false),
    };
    BtTraceView {
        active_leaf: active_leaf(&bot.last_bt_path).to_string(),
        path: bot.last_bt_path.clone(),
        lines: bot.inspect.trace_lines.clone(),
        utility_scores,
        decisions,
        decisions_truncated,
        traced_at_ms,
        arbiter: bot
            .inspect
            .arbiter_log
            .iter()
            .map(arbiter_entry_view)
            .collect(),
    }
}

/// One decision-trace node as its inspection DTO.
fn decision_node_view(node: &crate::engine::decision::DecisionNode) -> DecisionNodeView {
    use crate::engine::bt_nodes::BtResult;
    DecisionNodeView {
        depth: node.depth,
        label: node.label.clone(),
        // A node still open when the tick ended cannot happen (every enter has its exit); read
        // one as a failure rather than inventing a success.
        result: match node.result {
            Some(BtResult::Success) => DecisionResult::Success,
            Some(BtResult::Running) => DecisionResult::Running,
            Some(BtResult::Failure) | None => DecisionResult::Failure,
        },
        reason: node.reason.clone().unwrap_or_default(),
        on_path: node.on_path,
    }
}

/// One arbiter decision-log row as its inspection DTO.
fn arbiter_entry_view(entry: &ArbiterLogEntry) -> ArbiterEntryView {
    let detail = match entry.outcome {
        ArbiterOutcome::Outranked { by } => format!("by {by:?}"),
        ArbiterOutcome::HeldByCommitment {
            held_by,
            held_for_ms,
        } => format!("{held_by:?} goal held {held_for_ms}ms"),
        ArbiterOutcome::Applied
        | ArbiterOutcome::AlreadyInEffect
        | ArbiterOutcome::Superseded
        | ArbiterOutcome::Pending => String::new(),
    };
    ArbiterEntryView {
        class: format!("{:?}", entry.request.class),
        goal: crate::bot::why::goal_phrase(entry.request.goal),
        source: entry.source.to_string(),
        outcome: entry.outcome.label().to_string(),
        detail,
        won: entry.outcome.is_winner(),
    }
}

fn threat_view<W: World + 'static>(bot: &BotState<W>) -> Vec<ThreatEntry> {
    // The bot's `ThreatLog` tracks the bot's own threat on its current target (upstream
    // `MyThreatValue`), not a per-attacker table — that lives in the live map's `ThreatManager`,
    // unreachable between ticks. Surface the one reading available: the bot's threat on its target.
    let target = bot.threat_log.target();
    match (target, bot.threat_log.latest_threat()) {
        (t, Some(threat)) if t != 0 => vec![ThreatEntry {
            attacker: t,
            threat,
        }],
        _ => Vec::new(),
    }
}

fn encounter_view<W: World + 'static>(bot: &BotState<W>) -> EncounterView {
    match &bot.encounter {
        Some(enc) => EncounterView {
            boss_entry: enc.boss_entry(),
            phase_id: enc.phase_id(),
            active: enc.is_active(),
            done: enc.is_done(),
            safe_zone_hint: enc.safe_zone_hint(),
        },
        None => EncounterView {
            boss_entry: 0,
            phase_id: 0,
            active: false,
            done: false,
            safe_zone_hint: 0,
        },
    }
}

fn group_view<W: World + 'static>(bot: &BotState<W>) -> GroupView {
    // The bot-sourced fields (independent of the shared group state) — the coordinator→bot channel:
    // which human directs this bot, and the slot the coordinator assigned it.
    let master = bot.master_guid.unwrap_or(0);
    let assigned_role = bot.assigned_role.map_or(0, |r| r.0);
    let Some(handle) = bot.group_state.as_ref() else {
        // Solo: no shared group state.
        return GroupView {
            group_key: 0,
            member_count: 0,
            main_tank: 0,
            off_tank: 0,
            active_tank: 0,
            main_assist_target: 0,
            encounter_active: false,
            master,
            assigned_role,
        };
    };
    let group_key = handle.key();
    // `try_read` keeps the snapshot non-blocking; a momentarily-locked group reports just its key.
    let Some(state) = handle.state().try_read() else {
        return GroupView {
            group_key,
            member_count: 0,
            main_tank: 0,
            off_tank: 0,
            active_tank: 0,
            main_assist_target: 0,
            encounter_active: false,
            master,
            assigned_role,
        };
    };
    let roster = &state.assignments;
    let member_count = usize::from(roster.main_tank.is_some())
        + usize::from(roster.off_tank.is_some())
        + roster.healers.len()
        + roster.ranged_dps.len()
        + roster.melee_dps.len();
    let coord = &state.coordination;
    GroupView {
        group_key,
        member_count: u8::try_from(member_count).unwrap_or(u8::MAX),
        main_tank: coord.main_tank().unwrap_or(0),
        off_tank: coord.off_tanks().next().unwrap_or(0),
        active_tank: coord.active_tank().unwrap_or(0),
        main_assist_target: coord.main_assist_target.unwrap_or(0),
        encounter_active: state.encounter_active,
        master,
        assigned_role,
    }
}

#[cfg(test)]
mod tests {
    use super::{active_leaf, pull_view};
    use crate::combat::pull::{PullPhase, PullState};

    /// An active pull shows up in the blackboard projection; none adds no rows.
    #[test]
    fn an_active_pull_is_projected_as_pull_rows() {
        assert!(pull_view(None).is_empty());

        let mut pull = PullState::new(0xF130_0000_0000_002A, true, (1.0, 2.0, 3.0), 5_000);
        pull.phase = PullPhase::Pulled;
        let rows = pull_view(Some(&pull));
        let get = |name: &str| {
            rows.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
                .expect("row present")
        };
        assert_eq!(get("Pull.target"), "0xF13000000000002A");
        assert_eq!(get("Pull.phase"), "Pulled");
        assert_eq!(get("Pull.return_after"), "true");
        assert_eq!(get("Pull.position"), "(1.000, 2.000, 3.000)");
        assert_eq!(get("Pull.timer_ms"), "5000");
        assert_eq!(get("Pull.started"), "false");
        assert_eq!(get("Pull.pet_react"), "none");
    }

    /// The snapshot's blackboard section carries the pull rows of a bot that is pulling.
    #[test]
    fn a_pulling_bots_blackboard_snapshot_includes_the_pull() {
        use crate::bot::init::create_bot;
        use crate::bot::state::{PlayerClass, PlayerSpec};
        use world_core::inspect::BotSections;

        let mut bot = create_bot(
            1,
            playerbot_world::MockWorld::default(),
            PlayerClass::Warrior,
            PlayerSpec::WarriorProtection,
        );
        bot.blackboard.pull = Some(PullState::new(0x2A, false, (0.0, 0.0, 0.0), 0));
        let rows = super::snapshot(&bot, BotSections::BLACKBOARD)
            .blackboard
            .expect("blackboard section requested");
        assert!(
            rows.iter().any(|(k, v)| k == "Pull.target" && v == "0x2A"),
            "the pull record must appear in the blackboard projection: {rows:?}"
        );
    }

    #[test]
    fn active_leaf_is_the_last_path_segment() {
        assert_eq!(active_leaf("Root > Combat > CastFireball"), "CastFireball");
        assert_eq!(active_leaf("Solo"), "Solo");
        assert_eq!(active_leaf(""), "");
    }
}
