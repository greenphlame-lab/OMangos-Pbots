//! The plain-language **"why" line** (design D32): one sentence per bot saying what it is doing and
//! what holds it back — `"Following Mira (12y) — DPS gate shut on Defias Thug; holding behind the
//! tank (Tankbot)"`.
//!
//! The line is built in two cheap steps so it can be current for every bot, traced or not:
//!
//! * [`gather`] reads a handful of live facts inside a tick, while the bot's `World` is bound
//!   ([`WhyFacts`]): FSM / sub-state, master and target (their names resolved only when the guid
//!   changes, into [`WhyState`]'s caches), the coordinator's hold on the target, the pull, and the
//!   movement arbiter's committed goal. A bot under inspection also has its last decision trace's
//!   winning leaf and first refused gate ([`WhyState::note_decisions`]).
//! * [`render`] turns those facts into the sentence. It is pure, so the inspection snapshot can
//!   render cached facts between ticks and the in-game `why` whisper can render fresh ones.
//!
//! Gathering allocates nothing on a steady state (names are cached per guid; the facts are `Copy`),
//! so it runs every tick for every bot; only rendering formats a string, on demand.
//!
//! All of it is debug capture, compiled only with the `bot-debug` feature (default OFF — a production
//! build gathers nothing).

use playerbot_world::{MoveClass, MoveGoal, MoveRequest, UnitHandle, World};

use crate::bot::state::BotState;
use crate::engine::decision::DecisionTrace;
use crate::engine::macro_fsm::{ActiveFsm, WorldSub};

/// A traced tick's decision summary is shown in the line for this long after it was taken.
const TRACE_FRESH_MS: u64 = 2_000;

/// A display name resolved once per guid: re-resolved only when the guid changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NameCache {
    guid: UnitHandle,
    name: String,
}

impl NameCache {
    /// Make sure the cache holds `guid`'s name, resolving it through `resolve` only on a change of
    /// guid (or while it is still unknown).
    fn refresh(&mut self, guid: UnitHandle, resolve: impl FnOnce() -> String) {
        if self.guid != guid || self.name.is_empty() {
            self.guid = guid;
            self.name = resolve();
        }
    }

    /// The cached name of `guid`, when this cache holds it.
    fn name(&self, guid: UnitHandle) -> Option<&str> {
        (self.guid == guid && !self.name.is_empty()).then_some(self.name.as_str())
    }
}

/// The decision trace's summary of the last traced tick (design D32).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TracedDecision {
    /// Server time of the traced tick, ms.
    pub at_ms: u64,
    /// The winning leaf's label, and the reason it stated.
    pub winner: Option<(String, Option<String>)>,
    /// The first gate that failed with a reason: its label and the reason.
    pub refusal: Option<(String, String)>,
}

/// Per-bot state the "why" line keeps between ticks: the arbiter's committed goal, the last traced
/// decision, and the name caches. `bot-debug` builds only (without it the `why` whisper answers that
/// the debug info is not available).
#[derive(Debug, Clone, Default)]
pub struct WhyState {
    /// The movement arbiter's committed goal after the last tick's flush.
    pub committed_move: Option<MoveRequest>,
    /// The last traced tick's decision summary (only a bot under inspection has one).
    pub traced: Option<TracedDecision>,
    /// The engagement policy branch that set this tick's focus (`bot::policy::apply`).
    pub engage: Option<crate::bot::policy::EngageWhy>,
    master_name: NameCache,
    target_name: NameCache,
    anchor_name: NameCache,
    /// The meet-up's stone, keyed by its `areaID` (design D26).
    stone_name: NameCache,
}

impl WhyState {
    /// Record the summary of a traced tick's finished decision trace.
    pub fn note_decisions(&mut self, trace: &DecisionTrace, now_ms: u64) {
        let winner = trace
            .winner()
            .map(|node| (node.label.clone(), node.reason.clone()));
        let refusal = trace.first_refusal().and_then(|node| {
            node.reason
                .as_ref()
                .map(|reason| (node.label.clone(), reason.clone()))
        });
        self.traced = Some(TracedDecision {
            at_ms: now_ms,
            winner,
            refusal,
        });
    }

    /// The display name of `guid` from the caches [`gather`] keeps (its hex guid when unknown).
    #[must_use]
    pub fn name_of(&self, guid: UnitHandle) -> String {
        [&self.master_name, &self.target_name, &self.anchor_name]
            .into_iter()
            .find_map(|cache| cache.name(guid))
            .map_or_else(|| format!("0x{guid:X}"), str::to_string)
    }

    /// The name of the meeting stone of dungeon area `area_id`, when [`gather`] has cached it.
    #[must_use]
    pub fn stone_of(&self, area_id: u32) -> Option<&str> {
        self.stone_name.name(UnitHandle::from(area_id))
    }

    /// The last traced decision, if it is fresh at `now_ms`.
    #[must_use]
    pub fn fresh_trace(&self, now_ms: u64) -> Option<&TracedDecision> {
        self.traced
            .as_ref()
            .filter(|traced| now_ms.saturating_sub(traced.at_ms) <= TRACE_FRESH_MS)
    }
}

/// Why the coordinator keeps the bot off its target (the shapes of the D5 / D10 / D14 holds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldWhy {
    /// The tank has no safe lead on the mob yet (D5).
    ThreatGate,
    /// The bot's threat reached its cap under the tank (D5 self-throttle).
    ThreatCapped,
    /// The mob is held for crowd control (D10).
    CcReserved,
    /// Nobody in the group is fighting the mob yet — the pull is the leader's (D14).
    Unpulled,
}

impl HoldWhy {
    /// The hold as a phrase about `target`.
    #[must_use]
    pub fn phrase(self, target: &str) -> String {
        match self {
            Self::ThreatGate => format!("DPS gate shut on {target}"),
            Self::ThreatCapped => format!("threat capped under the tank on {target}"),
            Self::CcReserved => format!("{target} is held for crowd control"),
            Self::Unpulled => format!("waiting for the pull on {target}"),
        }
    }
}

/// The facts the "why" line is rendered from (see the module docs). Units are guids; their names
/// come from [`WhyState`]'s caches at render time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhyFacts {
    /// Server time the facts were read at, ms.
    pub at_ms: u64,
    /// Alive?
    pub alive: bool,
    /// A ghost (released spirit)?
    pub ghost: bool,
    /// The macro-FSM state.
    pub fsm: ActiveFsm,
    /// The World sub-state (meaningful in the World FSM).
    pub world_sub: WorldSub,
    /// The out-of-combat purpose label of an autonomous bot; `None` for a grouped one.
    pub purpose: Option<&'static str>,
    /// The master and its distance (yards; `None` when it is not on this map).
    pub master: Option<(UnitHandle, Option<f32>)>,
    /// The current target and its health percent.
    pub target: Option<(UnitHandle, u8)>,
    /// The coordinator's hold on the target.
    pub hold: Option<HoldWhy>,
    /// The tank this bot waits behind out of combat (D14).
    pub hold_behind: Option<UnitHandle>,
    /// The pull in progress, as its phase phrase.
    pub pull: Option<&'static str>,
    /// Casting or channeling.
    pub casting: bool,
    /// Moving, and the arbiter's committed request (what it is moving for).
    pub moving: Option<MoveRequest>,
    /// The engagement policy branch that set the focus this tick.
    pub engage: Option<crate::bot::policy::EngageWhy>,
    /// This bot leads a bot-led dungeon run: where it heads and what it waits for (design §16 D27).
    pub lead: Option<crate::bot::coordination::LeadOrder>,
    /// This dead bot's order in a bot-led run (design §16 D27).
    pub death: Option<crate::bot::coordination::DeathOrder>,
    /// The meet-up this bot is on: the `areaID` of the dungeon whose meeting stone it gathers at
    /// (design D26).
    pub meet_up: Option<u32>,
}

/// Read the facts for `bot`'s "why" line. Must run inside a tick (the `World` is bound).
pub fn gather<W: World + 'static>(bot: &mut BotState<W>) -> WhyFacts {
    // A bot-led run's leader is the bot's master while it leads (D27), so the line names it.
    let master = bot
        .settings
        .coordinator
        .follow_leader
        .map_or(bot.master_guid, |leader| {
            (leader != bot.handle).then_some(leader)
        })
        .filter(|&m| m != 0 && m != bot.handle)
        .map(|m| {
            let interface = &bot.interface;
            bot.why.master_name.refresh(m, || interface.unit_name(m));
            let dist = bot.interface.unit_distance(m);
            (m, (dist < f32::MAX).then_some(dist))
        });
    let target_guid = bot.self_current_target();
    let (target, hold) = if target_guid == 0 {
        (None, None)
    } else {
        let interface = &bot.interface;
        bot.why
            .target_name
            .refresh(target_guid, || interface.unit_name(target_guid));
        let health = bot.interface.unit_health(target_guid);
        let max = bot.interface.unit_max_health(target_guid).max(1);
        let pct = u8::try_from(u64::from(health) * 100 / u64::from(max)).unwrap_or(100);
        (Some((target_guid, pct)), hold_on(bot, target_guid))
    };
    let hold_behind = bot
        .settings
        .coordinator
        .hold_behind
        .map(|hold| hold.anchor)
        .filter(|&anchor| anchor != bot.handle);
    if let Some(anchor) = hold_behind {
        let interface = &bot.interface;
        bot.why
            .anchor_name
            .refresh(anchor, || interface.unit_name(anchor));
    }
    let pull = bot.blackboard.pull.as_ref().map(|pull| match pull.phase {
        crate::combat::pull::PullPhase::Approach => "approaching",
        crate::combat::pull::PullPhase::Pulled => "pulled, holding for it",
        crate::combat::pull::PullPhase::Returning => "pulled, walking back",
    });
    let meet_up = bot
        .blackboard
        .group_finder
        .meet_up
        .as_ref()
        .map(|meet| meet.area_id);
    if let Some(area_id) = meet_up {
        let interface = &bot.interface;
        bot.why.stone_name.refresh(UnitHandle::from(area_id), || {
            crate::lfg::stone_for(&interface.meeting_stones(), area_id)
                .map(|stone| stone.name.clone())
                .unwrap_or_default()
        });
    }
    let moving = if bot.self_is_moving() {
        bot.why.committed_move
    } else {
        None
    };
    WhyFacts {
        at_ms: bot.server_time_ms,
        alive: bot.self_is_alive(),
        ghost: bot.self_is_ghost(),
        fsm: bot.active_fsm,
        world_sub: bot.prev_world_sub,
        purpose: crate::bot::policy::is_autonomous(bot).then(|| bot.purpose.phrase()),
        master,
        target,
        hold,
        hold_behind,
        pull,
        casting: bot.self_is_casting() || bot.self_is_channeling(),
        moving,
        engage: bot.why.engage,
        lead: bot.settings.coordinator.lead,
        death: bot.settings.coordinator.death,
        meet_up,
    }
}

/// Gather and render `bot`'s "why" line now (inside a tick) — the in-game `why` whisper.
pub fn line_now<W: World + 'static>(bot: &mut BotState<W>) -> String {
    let facts = gather(bot);
    render(&facts, &bot.why)
}

/// The coordinator's hold on `target`, mirroring [`TickContext::coordinator_holds`]'s two tests.
///
/// [`TickContext::coordinator_holds`]: crate::engine::context::TickContext::coordinator_holds
fn hold_on<W: World + 'static>(bot: &BotState<W>, target: UnitHandle) -> Option<HoldWhy> {
    use crate::bot::coordination::{AttackBlock, attack_block, threat_capped};
    if let Some(block) = attack_block(&bot.settings, bot.handle, &bot.interface, target) {
        return Some(match block {
            AttackBlock::ThreatGate => HoldWhy::ThreatGate,
            AttackBlock::CcReserved => HoldWhy::CcReserved,
            AttackBlock::Unpulled => HoldWhy::Unpulled,
        });
    }
    threat_capped(&bot.settings, bot.handle, &bot.interface, target)
        .then_some(HoldWhy::ThreatCapped)
}

/// The facts as one plain-language sentence, naming units from `state`'s caches and adding its
/// fresh traced decision (see the module docs).
#[must_use]
pub fn render(facts: &WhyFacts, state: &WhyState) -> String {
    render_full(
        facts,
        |guid| state.name_of(guid),
        |area_id| state.stone_of(area_id).map(str::to_string),
        state.fresh_trace(facts.at_ms),
    )
}

/// [`render`] with an explicit name lookup and traced decision (no meeting-stone names).
#[must_use]
pub fn render_with(
    facts: &WhyFacts,
    name_of: impl Fn(UnitHandle) -> String,
    traced: Option<&TracedDecision>,
) -> String {
    render_full(facts, name_of, |_| None, traced)
}

/// [`render`] with explicit unit and meeting-stone name lookups and traced decision.
#[must_use]
pub fn render_full(
    facts: &WhyFacts,
    name_of: impl Fn(UnitHandle) -> String,
    stone_of: impl Fn(u32) -> Option<String>,
    traced: Option<&TracedDecision>,
) -> String {
    let target_name = facts.target.map(|(guid, _)| name_of(guid));
    let target_name = target_name.as_deref();
    let head = if !facts.alive {
        use crate::bot::coordination::DeathOrder;
        match (facts.ghost, facts.death) {
            (true, _) => "Dead — running back to the corpse as a ghost".to_string(),
            (false, Some(DeathOrder::WaitForRez)) => {
                "Dead — waiting for a groupmate's rez (led run)".to_string()
            }
            (false, Some(DeathOrder::Release)) => {
                "Dead — releasing to run back in (led run)".to_string()
            }
            (false, None) => "Dead — waiting to release or be resurrected".to_string(),
        }
    } else if let (Some(lead), true) = (facts.lead, facts.fsm != ActiveFsm::Combat) {
        format!(
            "Leading the run to pack {} — {}",
            lead.pack,
            lead_phrase(lead.waiting, &name_of)
        )
    } else if let (Some(phase), Some(target)) = (facts.pull, target_name) {
        format!("Pulling {target} ({phase})")
    } else if facts.fsm == ActiveFsm::Combat {
        match (target_name, facts.target, facts.hold) {
            (Some(name), _, Some(_)) => format!("Holding off {name}"),
            (Some(name), Some((_, pct)), None) => format!("Fighting {name} ({pct}%)"),
            _ => "In combat, choosing a target".to_string(),
        }
    } else {
        world_head(facts, &name_of)
    };

    let mut details: Vec<String> = Vec::new();
    if let (Some(hold), Some(target)) = (facts.hold, target_name) {
        details.push(hold.phrase(target));
    }
    // In a fight, say which policy branch put the bot on its target (defending itself, assisting…).
    if facts.alive
        && facts.fsm == ActiveFsm::Combat
        && facts.pull.is_none()
        && let Some(engage) = facts.engage
    {
        use crate::bot::policy::EngageWhy;
        if matches!(
            engage,
            EngageWhy::Commanded
                | EngageWhy::DefendSelf
                | EngageWhy::DefendGroup
                | EngageWhy::AssistMaster
                | EngageWhy::OwnPull
                | EngageWhy::EnemyPlayer
        ) {
            details.push(engage.phrase().to_string());
        }
    }
    if let Some(anchor) = facts.hold_behind
        && facts.fsm != ActiveFsm::Combat
        && facts.alive
    {
        details.push(format!("holding behind the tank ({})", name_of(anchor)));
    }
    // A meet-up outlasts the fights, meals and walks on the way: say where the bot is bound, whatever
    // it is doing right now (design D26 — the meet-up is the reason it is not following).
    if facts.alive
        && let Some(area_id) = facts.meet_up
    {
        details.push(match stone_of(area_id) {
            Some(name) => format!("bound for the meeting stone of {name}"),
            None => "bound for a dungeon's meeting stone".to_string(),
        });
    }
    if facts.casting {
        details.push("casting".to_string());
    }
    if let Some(request) = facts.moving {
        details.push(format!(
            "moving: {} {}",
            class_phrase(request.class),
            goal_phrase(request.goal)
        ));
    }
    if let Some(traced) = traced {
        if let Some((leaf, reason)) = &traced.winner {
            details.push(match reason {
                Some(reason) => format!("via {leaf}: {reason}"),
                None => format!("via {leaf}"),
            });
        }
        if let Some((gate, reason)) = &traced.refusal {
            details.push(format!("{gate} refused: {reason}"));
        }
    }
    if details.is_empty() {
        head
    } else {
        format!("{head} — {}", details.join("; "))
    }
}

/// What the leader of a bot-led run waits for, naming the member it waits on (design §16 D27).
fn lead_phrase(
    wait: crate::bot::coordination::LeadWait,
    name_of: &impl Fn(UnitHandle) -> String,
) -> String {
    use crate::bot::coordination::LeadWait;
    match wait {
        LeadWait::Walking => "walking to the pull spot".to_string(),
        LeadWait::Straggler(unit) => format!("waiting for {} to catch up", name_of(unit)),
        LeadWait::Dead(unit) => format!("waiting for {} (dead)", name_of(unit)),
        LeadWait::Away(unit) => format!("waiting for {} to come back in", name_of(unit)),
        LeadWait::Health(unit) => format!("waiting for {}'s health", name_of(unit)),
        LeadWait::Mana(unit) => format!("waiting for {}'s mana", name_of(unit)),
        LeadWait::Seated(unit) => {
            format!("waiting for {} to finish eating/drinking", name_of(unit))
        }
        LeadWait::BrokenGear(unit) => {
            format!("{}'s gear is broken — waiting for a repair", name_of(unit))
        }
        LeadWait::Sick(unit) => {
            format!("waiting out {}'s resurrection sickness", name_of(unit))
        }
        LeadWait::Rebuff { .. } => "waiting for the group to rebuff".to_string(),
        LeadWait::Loot { .. } => "loot window".to_string(),
        LeadWait::RouteWait { .. } => "the route's wait before this pack".to_string(),
        LeadWait::ReadyCheck => "waiting for the ready check".to_string(),
        LeadWait::Sap => "waiting for the sap".to_string(),
        LeadWait::UseObject(_) => "using the way ahead (a door, a lever)".to_string(),
        LeadWait::Door(_) => "waiting for the door to open".to_string(),
        LeadWait::Patrol(unit) => format!("waiting out the patrol ({})", name_of(unit)),
        LeadWait::Held => "held — waiting for go".to_string(),
        LeadWait::Pulling => "pulling".to_string(),
        LeadWait::Done => "route cleared".to_string(),
    }
}

/// The head clause outside combat, by World sub-state.
fn world_head(facts: &WhyFacts, name_of: &impl Fn(UnitHandle) -> String) -> String {
    let master = facts.master.map(|(guid, dist)| match dist {
        Some(d) => format!("{} ({d:.0}y)", name_of(guid)),
        None => format!("{} (not on this map)", name_of(guid)),
    });
    match facts.world_sub {
        WorldSub::Follow => master.map_or_else(
            || match facts.purpose {
                Some(purpose) => format!("On its own: {purpose}"),
                None => "Idle — nobody to follow".to_string(),
            },
            |m| format!("Following {m}"),
        ),
        WorldSub::Stay => "Staying put".to_string(),
        WorldSub::Guard => "Guarding its post".to_string(),
        WorldSub::Rest => "Resting (eating / drinking)".to_string(),
        WorldSub::Travel => "Travelling".to_string(),
        WorldSub::Grind => "Grinding".to_string(),
        WorldSub::Quest => "Questing".to_string(),
        WorldSub::Rpg => "Wandering town".to_string(),
        WorldSub::Bg => "Playing the battleground".to_string(),
    }
}

/// A movement class as a short phrase.
#[must_use]
pub const fn class_phrase(class: MoveClass) -> &'static str {
    match class {
        MoveClass::Idle => "idle",
        MoveClass::Loot => "loot",
        MoveClass::Follow => "follow",
        MoveClass::Combat => "combat",
        MoveClass::Coordinator => "coordinator",
        MoveClass::Flee => "flee",
        MoveClass::Commanded => "command",
    }
}

/// A movement goal as a short phrase.
#[must_use]
pub fn goal_phrase(goal: MoveGoal) -> String {
    match goal {
        MoveGoal::MoveTo { x, y, .. } => format!("to ({x:.0}, {y:.0})"),
        MoveGoal::MoveAvoiding { x, y, .. } => format!("to ({x:.0}, {y:.0}) around mobs"),
        MoveGoal::Follow { target, dist, .. } => format!("follow 0x{target:X} at {dist:.0}y"),
        MoveGoal::Chase { target, dist, .. } => format!("chase 0x{target:X} at {dist:.0}y"),
        MoveGoal::Stop => "stop".to_string(),
        MoveGoal::Travel { map, x, y, .. } => format!("travel to map {map} ({x:.0}, {y:.0})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIRA: UnitHandle = 1;
    const THUG: UnitHandle = 0xF130_0000_0000_0042;
    const TANK: UnitHandle = 3;

    fn names(guid: UnitHandle) -> String {
        match guid {
            MIRA => "Mira".into(),
            THUG => "Defias Thug".into(),
            TANK => "Tankbot".into(),
            other => format!("0x{other:X}"),
        }
    }

    fn facts() -> WhyFacts {
        WhyFacts {
            at_ms: 0,
            alive: true,
            ghost: false,
            fsm: ActiveFsm::World,
            world_sub: WorldSub::Follow,
            purpose: None,
            master: None,
            target: None,
            hold: None,
            hold_behind: None,
            pull: None,
            casting: false,
            moving: None,
            engage: None,
            lead: None,
            death: None,
            meet_up: None,
        }
    }

    /// D26/D32: a bot on a meet-up says which stone it is bound for — following, fighting or
    /// eating on the way (live R10: a healer walking to the Deadmines stone only ever said
    /// "Following Fakehuman (500y)").
    #[test]
    fn a_bot_on_a_meet_up_says_which_stone_it_is_bound_for() {
        let stone = |area: u32| (area == 1581).then(|| "The Deadmines".to_string());
        let following = WhyFacts {
            master: Some((MIRA, Some(500.0))),
            meet_up: Some(1581),
            ..facts()
        };
        assert_eq!(
            render_full(&following, names, stone, None),
            "Following Mira (500y) — bound for the meeting stone of The Deadmines"
        );
        let fighting = WhyFacts {
            fsm: ActiveFsm::Combat,
            target: Some((THUG, 80)),
            meet_up: Some(1581),
            ..facts()
        };
        assert!(render_full(&fighting, names, stone, None).contains("meeting stone"));
    }

    /// D27/D32: the leader of a bot-led run says what it waits for, by name; a dead bot in the
    /// run says what it was told.
    #[test]
    fn the_leader_says_what_it_waits_for() {
        use crate::bot::coordination::{DeathOrder, LeadOrder, LeadWait};
        let leading = WhyFacts {
            lead: Some(LeadOrder {
                at: (0.0, 0.0, 0.0),
                pack: 3,
                waiting: LeadWait::Mana(MIRA),
            }),
            ..facts()
        };
        assert_eq!(
            render_with(&leading, names, None),
            "Leading the run to pack 3 — waiting for Mira's mana"
        );
        let waiting = WhyFacts {
            alive: false,
            death: Some(DeathOrder::WaitForRez),
            ..facts()
        };
        assert_eq!(
            render_with(&waiting, names, None),
            "Dead — waiting for a groupmate's rez (led run)"
        );
    }

    #[test]
    fn a_follower_behind_the_tank_with_a_gate_shut() {
        let f = WhyFacts {
            master: Some((MIRA, Some(12.3))),
            target: Some((THUG, 80)),
            hold: Some(HoldWhy::ThreatGate),
            hold_behind: Some(TANK),
            ..facts()
        };
        assert_eq!(
            render_with(&f, names, None),
            "Following Mira (12y) — DPS gate shut on Defias Thug; holding behind the tank \
             (Tankbot)"
        );
    }

    #[test]
    fn a_fighter_names_its_target_health_and_why_it_fights() {
        let f = WhyFacts {
            fsm: ActiveFsm::Combat,
            target: Some((THUG, 42)),
            ..facts()
        };
        assert_eq!(render_with(&f, names, None), "Fighting Defias Thug (42%)");
        let assisting = WhyFacts {
            engage: Some(crate::bot::policy::EngageWhy::AssistMaster),
            ..f
        };
        assert_eq!(
            render_with(&assisting, names, None),
            "Fighting Defias Thug (42%) — assisting the master's target"
        );
    }

    #[test]
    fn a_held_fighter_says_it_is_holding_and_why() {
        let f = WhyFacts {
            fsm: ActiveFsm::Combat,
            target: Some((THUG, 100)),
            hold: Some(HoldWhy::Unpulled),
            ..facts()
        };
        assert_eq!(
            render_with(&f, names, None),
            "Holding off Defias Thug — waiting for the pull on Defias Thug"
        );
    }

    #[test]
    fn a_dead_bot_and_a_ghost() {
        let dead = WhyFacts {
            alive: false,
            ..facts()
        };
        assert_eq!(
            render_with(&dead, names, None),
            "Dead — waiting to release or be resurrected"
        );
        let ghost = WhyFacts {
            ghost: true,
            ..dead
        };
        assert_eq!(
            render_with(&ghost, names, None),
            "Dead — running back to the corpse as a ghost"
        );
    }

    #[test]
    fn a_traced_bot_adds_the_winning_leaf_and_the_refused_gate() {
        let f = WhyFacts {
            master: Some((MIRA, None)),
            moving: Some(MoveRequest {
                class: MoveClass::Follow,
                goal: MoveGoal::Travel {
                    map: 1,
                    x: 10.0,
                    y: 20.0,
                    z: 0.0,
                },
            }),
            ..facts()
        };
        let traced = TracedDecision {
            at_ms: 0,
            winner: Some((
                "Follow".into(),
                Some("core executor travelling to master".into()),
            )),
            refusal: Some(("Loot".into(), "no corpse in 15y".into())),
        };
        assert_eq!(
            render_with(&f, names, Some(&traced)),
            "Following Mira (not on this map) — moving: follow travel to map 1 (10, 20); via \
             Follow: core executor travelling to master; Loot refused: no corpse in 15y"
        );
    }

    #[test]
    fn an_autonomous_bot_states_its_purpose_and_a_puller_its_phase() {
        let solo = WhyFacts {
            purpose: Some("questing"),
            ..facts()
        };
        assert_eq!(render_with(&solo, names, None), "On its own: questing");
        let pulling = WhyFacts {
            fsm: ActiveFsm::Combat,
            pull: Some("approaching"),
            target: Some((THUG, 100)),
            ..facts()
        };
        assert_eq!(
            render_with(&pulling, names, None),
            "Pulling Defias Thug (approaching)"
        );
    }

    #[test]
    fn a_name_cache_resolves_once_per_guid_and_falls_back_to_hex() {
        let mut state = WhyState::default();
        let mut calls = 0;
        state.master_name.refresh(7, || {
            calls += 1;
            "Mira".into()
        });
        state.master_name.refresh(7, || {
            calls += 1;
            "other".into()
        });
        assert_eq!(calls, 1);
        assert_eq!(state.name_of(7), "Mira");
        assert_eq!(state.name_of(0x2A), "0x2A");
    }

    #[test]
    fn a_stale_trace_is_left_out() {
        let state = WhyState {
            traced: Some(TracedDecision {
                at_ms: 1_000,
                winner: Some(("Follow".into(), None)),
                refusal: None,
            }),
            ..WhyState::default()
        };
        assert!(state.fresh_trace(1_000 + TRACE_FRESH_MS).is_some());
        assert!(state.fresh_trace(1_001 + TRACE_FRESH_MS).is_none());
    }
}
