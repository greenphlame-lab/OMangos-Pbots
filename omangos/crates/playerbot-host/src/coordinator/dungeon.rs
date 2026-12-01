//! The `MapKind::Dungeon` coordinator's trash tactics — the "puppet-master" half of the dungeon
//! coordinator (design D2): it reads the whole group's fight and writes each bot's standing orders
//! ([`CoordinatorOrders`]) plus the leader voice's calls. It decides; the bots' own trees execute
//! (D1 — an input layer, never a second execution engine).
//!
//! design: `docs/design/bot-role-and-raid-coordination.md` §4 (leader voice), §8 (threat gating),
//! D5 (two-layer threat), D12 (narration), D13 (humans in a slot), D14 (trash is ad-hoc + generic).
//!
//! Everything here is pure over a [`TacticsView`] of the map, so the tactics are unit-tested
//! against a fake view instead of a live map.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use playerbot::bot::coordination::{
    CcKind, CcOrder, CoordinatorOrders, HoldBehind, ThreatGate, over_threat_line,
};
use playerbot::commands::LeadCommand;
use playerbot::config::toml::Dungeon;
use playerbot_world::RaidSlot;
use world_core::bot_host::MapAccess;

mod lead;

use lead::LeadPlan;
pub(crate) use lead::LeadRoute;

/// The read-only map facts the tactics need, over raw guids.
pub(crate) trait TacticsView {
    /// The map's tick clock, ms.
    fn now_ms(&self) -> u64;
    /// Whether `unit` is alive on this map.
    fn alive(&self, unit: u64) -> bool;
    /// `unit`'s position, `None` when it is not on this map.
    fn position(&self, unit: u64) -> Option<(f32, f32, f32)>;
    /// The living units fighting `unit` (its victim-side attacker set + threat holders).
    fn attackers_of(&self, unit: u64) -> Vec<u64>;
    /// `mob`'s threat list, highest first.
    fn threat_list(&self, mob: u64) -> Vec<(u64, f32)>;
    /// `unit`'s threat on `mob`.
    fn threat_from(&self, mob: u64, unit: u64) -> f32;
    /// `unit`'s display name.
    fn name(&self, unit: u64) -> String;
    /// `unit`'s class id.
    fn class(&self, unit: u64) -> u8;
    /// `unit`'s shapeshift form id.
    fn form(&self, unit: u64) -> u8;
    /// Whether `unit` carries an aura of `spell`.
    fn has_aura(&self, unit: u64, spell: u32) -> bool;
    /// `unit`'s current target (`0` for none).
    fn target_of(&self, unit: u64) -> u64;
    /// `unit`'s current health.
    fn health(&self, unit: u64) -> u32;
    /// The unit in raid-target slot `slot` (0..=7) of `member`'s group (`0` for none).
    fn raid_marker(&self, member: u64, slot: u8) -> u64;
    /// `unit`'s maximum health.
    fn max_health(&self, unit: u64) -> u32;
    /// Whether `unit` is in combat.
    fn in_combat(&self, unit: u64) -> bool;
    /// Whether `unit` is held by a loss-of-control effect (any caster's).
    fn is_cc(&self, unit: u64) -> bool;
    /// `unit`'s creature type (`0` for a player).
    fn creature_type(&self, unit: u64) -> u8;
    /// Whether `unit` is a creature (not a player).
    fn is_creature(&self, unit: u64) -> bool;
    /// `unit`'s mana in percent (100 for a unit without mana).
    fn mana_pct(&self, unit: u64) -> u32;
    /// The hostile units within `range` yards of `unit`.
    fn hostiles_near(&self, unit: u64, range: f32) -> Vec<u64>;
    /// Whether bot `bot` may pick `target` to attack on its own (hostile, not a critter, …).
    fn attackable_by(&self, bot: u64, target: u64) -> bool;
    /// The live creature of `creature.guid` `spawn` on this map (dead or alive), if it is here.
    fn spawn_unit(&self, spawn: u32) -> Option<u64>;
    /// Whether `unit` sits — eating, drinking, or just seated.
    fn sitting(&self, unit: u64) -> bool;
    /// Whether an item `unit` wears is broken (zero durability): no armour, stats or weapon damage.
    fn gear_broken(&self, unit: u64) -> bool;
    /// Whether `unit` is moving (a patrol walking its path).
    /// Whether `unit` runs in fear or flight — a mob fleeing at low health to bring help.
    fn fleeing(&self, unit: u64) -> bool;
    fn moving(&self, unit: u64) -> bool;
    /// The live game object of `gameobject.guid` `spawn` on this map, if it is here.
    fn spawn_object(&self, spawn: u32) -> Option<u64>;
    /// Game object `go`'s state (`0` open, `1` closed, `2` destroyed) and position.
    fn object_state(&self, go: u64) -> Option<(u8, (f32, f32, f32))>;
}

/// [`TacticsView`] over the live map seam.
pub(crate) struct MapView<'a>(pub &'a dyn MapAccess);

impl TacticsView for MapView<'_> {
    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }
    fn alive(&self, unit: u64) -> bool {
        self.0.unit_is_alive(unit)
    }
    fn position(&self, unit: u64) -> Option<(f32, f32, f32)> {
        self.0.unit_position(unit).map(|(x, y, z, _)| (x, y, z))
    }
    fn attackers_of(&self, unit: u64) -> Vec<u64> {
        self.0.bot_attackers(unit)
    }
    fn threat_list(&self, mob: u64) -> Vec<(u64, f32)> {
        self.0.unit_threat_list(mob)
    }
    fn threat_from(&self, mob: u64, unit: u64) -> f32 {
        self.0.unit_threat_from(mob, unit)
    }
    fn name(&self, unit: u64) -> String {
        self.0.unit_name(unit)
    }
    fn class(&self, unit: u64) -> u8 {
        self.0.unit_state(unit).map_or(0, |s| s.class)
    }
    fn form(&self, unit: u64) -> u8 {
        self.0.unit_state(unit).map_or(0, |s| s.shapeshift_form)
    }
    fn has_aura(&self, unit: u64, spell: u32) -> bool {
        self.0.unit_aura(unit, spell).is_some()
    }
    fn target_of(&self, unit: u64) -> u64 {
        self.0.unit_target(unit)
    }
    fn health(&self, unit: u64) -> u32 {
        self.0.unit_state(unit).map_or(0, |s| s.health)
    }
    fn raid_marker(&self, member: u64, slot: u8) -> u64 {
        self.0.bot_raid_target(member, slot)
    }
    fn max_health(&self, unit: u64) -> u32 {
        self.0.unit_state(unit).map_or(0, |s| s.max_health)
    }
    fn in_combat(&self, unit: u64) -> bool {
        self.0.unit_in_combat(unit)
    }
    fn is_cc(&self, unit: u64) -> bool {
        self.0.bot_unit_is_cc(unit)
    }
    fn creature_type(&self, unit: u64) -> u8 {
        self.0.unit_state(unit).map_or(0, |s| s.creature_type)
    }
    fn is_creature(&self, unit: u64) -> bool {
        self.0.unit_state(unit).is_some_and(|s| s.npc_entry != 0)
    }
    fn mana_pct(&self, unit: u64) -> u32 {
        self.0.unit_state(unit).map_or(100, |s| {
            if s.power_type != 0 || s.max_power == 0 {
                100
            } else {
                u32::try_from(u64::from(s.power) * 100 / u64::from(s.max_power)).unwrap_or(100)
            }
        })
    }
    fn hostiles_near(&self, unit: u64, range: f32) -> Vec<u64> {
        self.0.units_near(unit, range, true)
    }
    fn attackable_by(&self, bot: u64, target: u64) -> bool {
        self.0.bot_is_attackable(bot, target)
    }
    fn spawn_unit(&self, spawn: u32) -> Option<u64> {
        self.0.creature_for_spawn(spawn)
    }
    fn sitting(&self, unit: u64) -> bool {
        self.0.unit_is_sitting(unit)
    }
    fn gear_broken(&self, unit: u64) -> bool {
        self.0.bot_lowest_item_durability_pct(unit) == 0
    }
    fn moving(&self, unit: u64) -> bool {
        self.0.unit_is_moving(unit)
    }
    fn fleeing(&self, unit: u64) -> bool {
        self.0.unit_is_fleeing(unit)
    }
    fn spawn_object(&self, spawn: u32) -> Option<u64> {
        self.0.gameobject_for_spawn(spawn)
    }
    fn object_state(&self, go: u64) -> Option<(u8, (f32, f32, f32))> {
        self.0.gameobject_state(go)
    }
}

/// One member of a coordinated group present on this map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterMember {
    pub guid: u64,
    /// Whether this host drives the member (a bot) — otherwise it is a human.
    pub is_bot: bool,
    /// The raid slot the coordinator bound the bot to (`None` for a human).
    pub slot: Option<RaidSlot>,
}

/// A coordinated group as the tactics see it.
#[derive(Debug, Clone)]
pub(crate) struct Roster {
    pub group_id: u32,
    pub leader: u64,
    /// The members on this map, in raid order.
    pub members: Vec<RosterMember>,
    /// The members who are not on this map (outside the instance — a released ghost running back).
    pub absent: Vec<u64>,
}

/// One line the leader voice should speak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    /// The bot that speaks it.
    pub voice: u64,
    pub line: String,
    /// A critical call: spoken at every verbosity, as a raid warning where possible (D12).
    pub critical: bool,
}

/// A raid-target mark to place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// The bot that places it (D14: the tank, or the leader voice when a human tanks).
    pub marker: u64,
    pub target: u64,
    /// The icon, 1..=8 (star..skull).
    pub icon: u8,
}

/// What the tactics want done this tick.
#[derive(Debug, Default)]
pub(crate) struct Directives {
    /// The full standing orders for every bot in the group.
    pub orders: Vec<(u64, CoordinatorOrders)>,
    /// Calls for the leader voice.
    pub calls: Vec<Call>,
    /// Kill-order marks to place.
    pub marks: Vec<Mark>,
    /// `(bot main tank, mob)`: the paced pull to make now.
    pub pulls: Vec<(u64, u64)>,
    /// Bot leaders to start a ready check.
    pub ready_checks: Vec<u64>,
    /// `(bot, game object)`: a route step's object to use now (a door, the cannon — design D28).
    pub uses: Vec<(u64, u64)>,
}

/// The health bands of the bot config the tactics read (upstream `mediumHealth` /
/// `almostFullHealth`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bands {
    /// A mob below this health % is not worth crowd-controlling.
    pub medium_health_pct: u32,
    /// A bot-led pull waits until every member has at least this much health (%).
    pub almost_full_health_pct: u32,
}

/// The coordinator's per-group trash state.
// Independent once-per-fight latches (calls made, marks foreign, ready check passed).
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
struct GroupTactics {
    /// The threat gate's bookkeeping on every mob the group is fighting.
    gates: BTreeMap<u64, MobGate>,
    /// "Start DPS!" has been called for the fight in progress.
    dps_called: bool,
    /// When each member was last told to back off (ms).
    warned: HashMap<u64, u64>,
    /// The fight's kill order (D14), first = skull. A mob keeps its place once marked, and the
    /// order closes up when one dies — the "re-mark on death".
    kill_order: Vec<u64>,
    /// The mobs seen fleeing this run (each one put at skull when it ran), for the run's tally.
    fled: BTreeSet<u64>,
    /// The unit this coordinator last put in each raid-target slot (0..=7).
    marks: [u64; 8],
    /// Every unit this coordinator has marked in the fight in progress.
    marked: BTreeSet<u64>,
    /// Someone else (a human) is marking this fight: the coordinator leaves the marks to them.
    foreign_marks: bool,
    /// The kill order has been called for the fight in progress.
    order_called: bool,
    /// The crowd controls assigned in the fight in progress, by mob (D10).
    cc: BTreeMap<u64, CcAssign>,
    /// Crowd-controlled mobs released for the kill — the post-pull order.
    released: BTreeSet<u64>,
    /// `(mob, CC)` pairs given up this fight: the CC would not land (immune, resisted, never in
    /// range), so the mob is not offered that CC again.
    given_up: BTreeSet<(u64, CcKind)>,
    /// A ready check has passed since the group formed or last wiped (bot-led pulls only).
    ready_done: bool,
    /// When the ready check in flight was asked (ms).
    ready_asked_ms: Option<u64>,
    /// When the bot tank was last cleared to pull (ms).
    last_pull_ms: Option<u64>,
    /// Tactical lines waiting for the narration gap (D12).
    pending_lines: Vec<String>,
    /// When the leader voice last spoke a tactical line (ms).
    last_tactical_ms: Option<u64>,
    /// The bot-led run through the dungeon's route (design §16 D27).
    lead: lead::LeadState,
}

/// One crowd-control assignment.
#[derive(Debug, Clone, Copy)]
struct CcAssign {
    /// The bot holding the mob.
    caster: u64,
    kind: CcKind,
    /// When it was assigned (ms).
    since_ms: u64,
    /// When the CC was last seen holding the mob (ms).
    held_ms: Option<u64>,
}

/// The gate's state on one mob.
#[derive(Debug, Clone, Copy)]
struct MobGate {
    /// When the group first fought it (ms).
    first_seen_ms: u64,
    /// Since when the tank has held the top of its threat list (ms), if it does now.
    top_since_ms: Option<u64>,
    /// The gate is open — latched for the rest of the fight on this mob.
    open: bool,
}

/// The dungeon trash tactics for every coordinated group on the map.
#[derive(Debug, Default)]
pub(crate) struct DungeonTactics {
    groups: HashMap<u32, GroupTactics>,
    /// Ready-check answers by bot leader, then member (`true` = ready), since its last check.
    answers: HashMap<u64, BTreeMap<u64, bool>>,
    /// The map's dungeon route, when it has one: then the group's pulls are the bot-led run's
    /// (design §16 D27), never the nearest-pack pacer's.
    route: Option<LeadRoute>,
}

/// One tick's view of a group's fight, shared by the tactics' steps.
struct Fight<'a> {
    view: &'a dyn TacticsView,
    roster: &'a Roster,
    cfg: &'a Dungeon,
    now: u64,
    /// The group's tanks, main tank first.
    tanks: Vec<u64>,
    /// The bot that speaks for the group.
    voice: Option<u64>,
    /// The living mobs the group is fighting.
    engaged: BTreeSet<u64>,
    /// The bot config's health bands.
    bands: Bands,
}

impl Fight<'_> {
    /// Speak `line` in the leader voice.
    fn call(&self, out: &mut Directives, line: String, critical: bool) {
        if let Some(voice) = self.voice {
            out.calls.push(Call {
                voice,
                line,
                critical,
            });
        }
    }
}

/// The icons the kill order is marked with, first to die first: skull, cross, square, moon,
/// triangle, diamond, circle, star (the `RTI_KILL_ORDER` the bots' targeting walks).
const KILL_ICONS: [u8; 8] = [8, 7, 6, 5, 4, 3, 2, 1];
/// Icons a crowd control falls back to when its own is taken — never skull or cross.
const CC_FALLBACK_ICONS: [u8; 6] = [1, 2, 3, 4, 5, 6];

/// `FORM_DEFENSIVESTANCE`, `FORM_BEAR`, `FORM_DIREBEAR`. upstream: SharedDefines.h `ShapeshiftForm`.
const FORM_DEFENSIVE_STANCE: u8 = 18;
const FORM_BEAR: u8 = 5;
const FORM_DIRE_BEAR: u8 = 8;
/// Righteous Fury — the paladin's tanking aura.
const RIGHTEOUS_FURY: u32 = 25_780;
/// `CLASS_WARRIOR`, `CLASS_PALADIN`, `CLASS_DRUID`.
const CLASS_WARRIOR: u8 = 1;
const CLASS_PALADIN: u8 = 2;
const CLASS_DRUID: u8 = 11;

impl DungeonTactics {
    /// Plan one tick for `roster`: every bot's standing orders, the marks and the leader's calls.
    pub(crate) fn plan(
        &mut self,
        view: &dyn TacticsView,
        roster: &Roster,
        cfg: &Dungeon,
        bands: Bands,
    ) -> Directives {
        if !cfg.enabled {
            self.groups.remove(&roster.group_id);
            return Directives {
                orders: roster
                    .members
                    .iter()
                    .filter(|m| m.is_bot)
                    .map(|m| (m.guid, CoordinatorOrders::default()))
                    .collect(),
                ..Directives::default()
            };
        }
        let state = self.groups.entry(roster.group_id).or_default();
        let answers = self.answers.entry(roster.leader).or_default();
        let mut engaged = engaged_mobs(view, roster);
        // A mob under the group's own crowd control is still part of the fight even once it stops
        // showing up as anyone's attacker.
        engaged.extend(
            state
                .cc
                .keys()
                .copied()
                .filter(|&mob| view.alive(mob) && view.in_combat(mob)),
        );
        let fight = Fight {
            view,
            roster,
            cfg,
            now: view.now_ms(),
            tanks: tanks(view, roster),
            voice: leader_voice(roster),
            engaged,
            bands,
        };

        // A fight that ended (nothing on the group any more) starts the next one fresh.
        state.gates.retain(|mob, _| fight.engaged.contains(mob));
        if fight.engaged.is_empty() {
            state.end_fight();
        }

        let mut out = Directives::default();
        if self.route.is_some() {
            lead::decide(&fight, &mut state.lead, &mut out);
        }
        crowd_control(&fight, state, &mut out);
        let gates = threat_gates(&fight, state);
        go_signal(&fight, state, &gates, &mut out);
        backstop(&fight, &gates, state, &mut out);
        mark_kill_order(&fight, state, &mut out);
        let (pacer, lead_plan) = match self.route.as_ref() {
            // With a route the pulls are the bot-led run's alone (design §16 D27).
            Some(route) if state.lead.leading() => {
                let plan = lead::step(&fight, state, answers, route, &mut out);
                (
                    plan.order
                        .map(|(tank, _)| tank)
                        .or_else(|| lead_tank(&fight))
                        .or(state.lead.leader),
                    Some(plan),
                )
            }
            Some(_) => (None, None),
            None => {
                let pacer = pull_pacer(&fight);
                if let Some(tank) = pacer {
                    pace_pull(&fight, state, answers, tank, &mut out);
                }
                (pacer, None)
            }
        };
        out.orders = standing_orders(&fight, state, &gates, pacer, lead_plan.as_ref());
        pace_narration(&fight, state, &mut out);
        out
    }

    /// The map's dungeon route (design §16 D28), `None` for a map without one.
    pub(crate) fn set_route(&mut self, route: Option<LeadRoute>) {
        self.route = route;
    }

    /// Whether this map has a route the bot tank can lead.
    pub(crate) fn has_route(&self) -> bool {
        self.route.is_some()
    }

    /// A word of the bot-led run (`lead` / `stop leading` / `wait` / `go`, or the answer to the
    /// offer) heard from `speaker` in group `group_id`; it is acted on at the next plan.
    pub(crate) fn hear_lead_word(&mut self, group_id: u32, speaker: u64, word: LeadCommand) {
        self.groups
            .entry(group_id)
            .or_default()
            .lead
            .hear(speaker, word);
    }

    /// Whether group `group_id`'s bot tank has asked "Want me to lead?" and waits for the answer.
    pub(crate) fn lead_offered(&self, group_id: u32) -> bool {
        self.groups
            .get(&group_id)
            .is_some_and(|state| state.lead.offered())
    }

    /// Record a member's answer to the ready check the bot `leader` started.
    pub(crate) fn note_ready_answer(&mut self, leader: u64, member: u64, ready: bool) {
        self.answers
            .entry(leader)
            .or_default()
            .insert(member, ready);
    }

    /// Drop the state of a group that no longer exists on this map.
    pub(crate) fn retain_groups(&mut self, live: &BTreeSet<u32>) {
        self.groups.retain(|id, _| live.contains(id));
    }
}

impl GroupTactics {
    /// Forget the fight that just ended.
    fn end_fight(&mut self) {
        self.dps_called = false;
        self.kill_order.clear();
        self.marks = [0; 8];
        self.marked.clear();
        self.foreign_marks = false;
        self.order_called = false;
        // A pre-pull Sap belongs to the next fight, not the last one.
        self.cc.retain(|_, assign| assign.kind == CcKind::Sap);
        self.released.clear();
        self.given_up.clear();
    }

    /// Whether `mob` is out of the fight under crowd control the group must not break: one the
    /// coordinator assigned, or any other CC on it (a human's sheep) it has not released.
    fn controlled(&self, view: &dyn TacticsView, mob: u64) -> bool {
        self.cc.contains_key(&mob) || (view.is_cc(mob) && !self.released.contains(&mob))
    }
}

/// Every bot's standing orders for this tick.
///
/// Every bot but a pacing bot main tank holds its pulls (D14): a human leads (or tanks), or the bot
/// tank paces them. Out of combat, when a human leads or tanks, the others wait in line behind the
/// tank.
fn standing_orders(
    fight: &Fight<'_>,
    state: &GroupTactics,
    gates: &[ThreatGate],
    pacer: Option<u64>,
    lead: Option<&LeadPlan>,
) -> Vec<(u64, CoordinatorOrders)> {
    let reserved: Vec<u64> = state.cc.keys().copied().collect();
    let released: Vec<u64> = state.released.iter().copied().collect();
    // A human-led group waits behind the tank between pulls; a bot-led run gathers behind its
    // leader as it walks (outside the loot window); a bot pacing on its own lets the others follow.
    let gather = lead.map_or(pacer.is_none(), |plan| plan.hold_behind);
    let anchor = fight
        .tanks
        .first()
        .copied()
        .filter(|_| gather && fight.engaged.is_empty());
    // In a bot-led run the leader is every other bot's one movement master (D27), whatever the
    // phase: walking, a fight, the loot window, a death.
    let leader = lead.and(pacer);
    let mut rank = 0u8;
    fight
        .roster
        .members
        .iter()
        .filter(|m| m.is_bot)
        .map(|m| {
            let hold_behind = anchor.filter(|&a| a != m.guid).map(|anchor| {
                let hold = HoldBehind {
                    anchor,
                    index: rank,
                    facing: lead.and_then(|plan| plan.facing),
                };
                rank = rank.saturating_add(1);
                hold
            });
            let is_dps = matches!(m.slot, Some(RaidSlot::Dps(_))) && !fight.tanks.contains(&m.guid);
            let cc = state
                .cc
                .iter()
                .find(|(_, a)| a.caster == m.guid)
                .map(|(&target, a)| CcOrder {
                    target,
                    kind: a.kind,
                });
            let orders = CoordinatorOrders {
                directed: true,
                gates: if is_dps { gates.to_vec() } else { Vec::new() },
                cc,
                cc_reserved: reserved.clone(),
                cc_released: released.clone(),
                hold_pulls: pacer != Some(m.guid),
                hold_behind,
                follow_leader: leader,
                lead: lead
                    .and_then(|plan| plan.order)
                    .filter(|&(tank, _)| tank == m.guid)
                    .map(|(_, order)| order),
                death: lead.and_then(|plan| {
                    plan.deaths
                        .iter()
                        .find(|&&(dead, _)| dead == m.guid)
                        .map(|&(_, order)| order)
                }),
            };
            (m.guid, orders)
        })
        .collect()
}

/// The threat gate on every engaged mob (D5): the tank holding it, and whether that tank has held
/// the top of the mob's threat list for `dps_open_hold_ms` — or the mob has been fought for
/// `dps_open_timeout_ms` (the grace window, D13). An open gate stays open for the rest of the fight.
/// A crowd-controlled mob has no gate until it is released, and then a fresh one: the tank has to
/// take it before the DPS open. No tank in the group, no gates: there is nobody to wait for.
fn threat_gates(fight: &Fight<'_>, state: &mut GroupTactics) -> Vec<ThreatGate> {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    let mut gates = Vec::new();
    if fight.tanks.is_empty() {
        return gates;
    }
    for &mob in &fight.engaged {
        if state.controlled(view, mob) {
            state.gates.remove(&mob);
            continue;
        }
        let Some((tank, tank_threat)) = holding_tank(view, mob, &fight.tanks) else {
            continue;
        };
        let on_top = tank_threat > 0.0
            && view
                .threat_list(mob)
                .first()
                .is_some_and(|&(top, _)| top == tank);
        let gate = state.gates.entry(mob).or_insert(MobGate {
            first_seen_ms: now,
            top_since_ms: None,
            open: false,
        });
        gate.top_since_ms = if on_top {
            Some(gate.top_since_ms.unwrap_or(now))
        } else {
            None
        };
        let held = gate
            .top_since_ms
            .is_some_and(|since| now.saturating_sub(since) >= cfg.dps_open_hold_ms);
        let timed_out = now.saturating_sub(gate.first_seen_ms) >= cfg.dps_open_timeout_ms;
        gate.open = gate.open || held || timed_out;
        gates.push(ThreatGate {
            target: mob,
            tank,
            open: gate.open,
        });
    }
    gates
}

/// The go-signal (§8): "Start DPS!" as the fight's first gate opens.
fn go_signal(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    gates: &[ThreatGate],
    out: &mut Directives,
) {
    if !state.dps_called && gates.iter().any(|g| g.open) && fight.voice.is_some() {
        state.dps_called = true;
        fight.call(out, "Start DPS!".to_owned(), true);
    }
}

/// The crowd control of a pull (D10 / D14). A pull with more than `cc_max_uncontrolled` mobs
/// nobody controls gets its extra mobs assigned, one capable bot each, collision-free by
/// construction: the coordinator picks, the bots only read their duty. Which mobs: never the skull
/// or the tank's mob, none below `mediumHealth`, the ones farthest from the tanks first (upstream
/// `FindTargetForCcStrategy`). A CC that will not land within `cc_land_timeout_ms` is given up and
/// that mob fought instead. When nothing but crowd-controlled mobs is left, the coordinator
/// releases one for the kill — its post-pull order — and only then may it be attacked.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/CcTargetValue.cpp
/// `FindTargetForCcStrategy::CheckAttacker` (the health floor, the distance-from-tanks pick).
fn crowd_control(fight: &Fight<'_>, state: &mut GroupTactics, out: &mut Directives) {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    if !cfg.cc_enabled {
        state.cc.clear();
        state.released.clear();
        return;
    }
    // Keep the assignments that still stand; give up the ones that will not land.
    let members: BTreeSet<u64> = fight.roster.members.iter().map(|m| m.guid).collect();
    let given_up = &mut state.given_up;
    state.cc.retain(|&mob, assign| {
        if assign
            .kind
            .auras()
            .iter()
            .any(|&aura| view.has_aura(mob, aura))
        {
            assign.held_ms = Some(now);
        }
        let last = assign.held_ms.unwrap_or(assign.since_ms);
        let lapsed = now.saturating_sub(last) >= cfg.cc_land_timeout_ms;
        if lapsed {
            given_up.insert((mob, assign.kind));
        }
        (fight.engaged.contains(&mob) || (assign.kind == CcKind::Sap && !view.in_combat(mob)))
            && members.contains(&assign.caster)
            && view.alive(assign.caster)
            && !lapsed
    });
    state.released.retain(|mob| fight.engaged.contains(mob));

    assign_crowd_control(fight, state, out);

    // The post-pull order: nothing left but crowd-controlled mobs → release the weakest for the
    // kill. Its gate starts afresh (a held mob keeps none — see `threat_gates`), so the tank takes
    // it before the DPS open on it.
    let kill_left = fight
        .engaged
        .iter()
        .any(|&mob| !state.controlled(view, mob));
    if !kill_left
        && let Some(mob) = state
            .cc
            .keys()
            .copied()
            .filter(|mob| fight.engaged.contains(mob))
            .min_by_key(|&mob| (view.health(mob), mob))
    {
        state.cc.remove(&mob);
        state.released.insert(mob);
        fight.call(
            out,
            format!("Breaking {} — kill it next.", view.name(mob)),
            false,
        );
    }
}

/// Hand out new crowd-control duties for the extra mobs of the fight (see [`crowd_control`]).
fn assign_crowd_control(fight: &Fight<'_>, state: &mut GroupTactics, out: &mut Directives) {
    let view = fight.view;
    let uncontrolled: Vec<u64> = fight
        .engaged
        .iter()
        .copied()
        .filter(|&mob| !state.controlled(view, mob))
        .collect();
    let max = usize::try_from(fight.cfg.cc_max_uncontrolled).unwrap_or(usize::MAX);
    let mut excess = uncontrolled.len().saturating_sub(max);
    if excess == 0 {
        return;
    }
    let tank_target = fight.tanks.first().map(|&tank| view.target_of(tank));
    let skull = state.kill_order.first().copied();
    let tank_positions: Vec<(f32, f32, f32)> = fight
        .tanks
        .iter()
        .filter_map(|&tank| view.position(tank))
        .collect();
    // Farthest from the tanks first (upstream keeps the add with the greatest distance to its
    // nearest tank), in whole yards so the order is stable.
    let mut candidates: Vec<(u64, u32)> = uncontrolled
        .into_iter()
        .filter(|&mob| {
            Some(mob) != tank_target
                && Some(mob) != skull
                && !state.released.contains(&mob)
                && health_pct(view, mob) >= fight.bands.medium_health_pct
        })
        .map(|mob| {
            let near = view.position(mob).map_or(0.0, |at| {
                tank_positions
                    .iter()
                    .map(|&tank| distance(at, tank))
                    .fold(f32::MAX, f32::min)
            });
            (mob, playerbot::num::trunc_f32_u32(near))
        })
        .collect();
    candidates.sort_by_key(|&(mob, near)| (std::cmp::Reverse(near), mob));

    let mut casters = cc_casters(fight, state);
    for (mob, _) in candidates {
        if excess == 0 {
            break;
        }
        let creature_type = view.creature_type(mob);
        let pick = casters.iter().enumerate().find_map(|(at, &caster)| {
            CcKind::for_class(view.class(caster))
                .iter()
                .copied()
                .find(|&kind| {
                    kind.fits(creature_type)
                        && kind.works_in_combat()
                        && (kind != CcKind::Fear || fight.cfg.cc_allow_fear)
                        && !state.given_up.contains(&(mob, kind))
                })
                .map(|kind| (at, caster, kind))
        });
        let Some((at, caster, kind)) = pick else {
            continue;
        };
        casters.remove(at);
        excess -= 1;
        state.cc.insert(
            mob,
            CcAssign {
                caster,
                kind,
                since_ms: fight.now,
                held_ms: None,
            },
        );
        fight.call(
            out,
            format!(
                "{}: {} {} ({}).",
                view.name(caster),
                kind.verb(),
                view.name(mob),
                icon_name(kind.icon())
            ),
            false,
        );
    }
}

/// The bots free to take a crowd-control duty, in the order they are asked: DPS first, healers
/// last (they have a group to heal), each in raid order; never a tank, never a bot already on one.
fn cc_casters(fight: &Fight<'_>, state: &GroupTactics) -> Vec<u64> {
    let busy: BTreeSet<u64> = state.cc.values().map(|a| a.caster).collect();
    let mut casters: Vec<(bool, usize, u64)> = fight
        .roster
        .members
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.is_bot
                && !fight.tanks.contains(&m.guid)
                && !busy.contains(&m.guid)
                && fight.view.alive(m.guid)
        })
        .map(|(order, m)| (matches!(m.slot, Some(RaidSlot::Healer(_))), order, m.guid))
        .collect();
    casters.sort_unstable();
    casters.into_iter().map(|(_, _, guid)| guid).collect()
}

/// The bot main tank of a bot-led run (design §16 D27) — the only one who pulls while it leads.
fn lead_tank(fight: &Fight<'_>) -> Option<u64> {
    fight
        .roster
        .members
        .iter()
        .find(|m| m.is_bot && m.slot == Some(RaidSlot::MainTank))
        .map(|m| m.guid)
}

/// The bot that paces the group's pulls (D14) on a map without a dungeon route: the bot main tank,
/// when a bot leads the group and no human tanks. `None` when a human leads or tanks — then no bot
/// ever pulls.
fn pull_pacer(fight: &Fight<'_>) -> Option<u64> {
    let roster = fight.roster;
    let bot_led = roster
        .members
        .iter()
        .any(|m| m.is_bot && m.guid == roster.leader);
    let human_tank = fight
        .tanks
        .iter()
        .any(|t| roster.members.iter().any(|m| m.guid == *t && !m.is_bot));
    let main_tank = roster
        .members
        .iter()
        .find(|m| m.is_bot && m.slot == Some(RaidSlot::MainTank))
        .map(|m| m.guid);
    main_tank.filter(|_| bot_led && !human_tank && fight.cfg.pull_auto)
}

/// The bot main tank's paced pull (D14). It pulls only when the group is out of combat, every
/// member is alive, gathered within `pull_regroup_range` of it and healthy (upstream's ready
/// checker: `almostFullHealth`), every bot healer has `pull_min_healer_mana_pct` mana, and a ready
/// check has passed since the group formed or wiped — every human answered ready. Then it takes
/// the nearest pack in `pull_search_range`; a pack bigger than `cc_max_uncontrolled` with a rogue
/// in the group has one humanoid sapped first, and the pull waits for the Sap.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/ReadyCheckAction.cpp
/// (`HealthChecker` / `ManaChecker` / `DistanceChecker`).
fn pace_pull(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    answers: &mut BTreeMap<u64, bool>,
    tank: u64,
    out: &mut Directives,
) {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    let members = &fight.roster.members;
    if members.iter().all(|m| !view.alive(m.guid)) {
        // A wipe: the next pull needs a fresh ready check.
        state.ready_done = false;
        state.ready_asked_ms = None;
        return;
    }
    if !fight.engaged.is_empty() {
        return;
    }
    let Some(at) = view.position(tank) else {
        return;
    };
    let gathered = members.iter().all(|m| {
        view.alive(m.guid)
            && view
                .position(m.guid)
                .is_some_and(|p| distance(p, at) <= cfg.pull_regroup_range)
            && health_pct(view, m.guid) >= fight.bands.almost_full_health_pct
    });
    let healers_ready = members
        .iter()
        .filter(|m| matches!(m.slot, Some(RaidSlot::Healer(_))))
        .all(|m| view.mana_pct(m.guid) >= cfg.pull_min_healer_mana_pct);
    if !gathered || !healers_ready {
        return;
    }
    if !ready_check(fight, state, answers, out) {
        return;
    }
    if state
        .last_pull_ms
        .is_some_and(|at| now.saturating_sub(at) < cfg.pull_retry_ms)
    {
        return;
    }
    let pullable = |mob: u64| {
        view.alive(mob)
            && view.is_creature(mob)
            && !view.in_combat(mob)
            && view.attackable_by(tank, mob)
    };
    let Some(target) = view
        .hostiles_near(tank, cfg.pull_search_range)
        .into_iter()
        .filter(|&mob| pullable(mob) && !state.cc.contains_key(&mob))
        .min_by_key(|&mob| {
            let d = view.position(mob).map_or(f32::MAX, |p| distance(p, at));
            (playerbot::num::trunc_f32_u32(d * 10.0), mob)
        })
    else {
        return;
    };
    if pre_pull_sap(fight, state, tank, target, &pullable, out) {
        return;
    }
    state.last_pull_ms = Some(now);
    out.pulls.push((tank, target));
    fight.call(out, format!("Pulling {}.", view.name(target)), false);
}

/// The ready check before the first pull and after a wipe (D12 / D14): asked through the bot
/// leader, passed once every human member answered ready (bots need no asking), asked again when
/// it times out unanswered. `true` once it has passed.
fn ready_check(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    answers: &mut BTreeMap<u64, bool>,
    out: &mut Directives,
) -> bool {
    if state.ready_done {
        return true;
    }
    let humans: Vec<u64> = fight
        .roster
        .members
        .iter()
        .filter(|m| !m.is_bot)
        .map(|m| m.guid)
        .collect();
    if humans.is_empty() {
        state.ready_done = true;
        return true;
    }
    match state.ready_asked_ms {
        Some(_) if humans.iter().all(|h| answers.get(h) == Some(&true)) => {
            state.ready_done = true;
            state.ready_asked_ms = None;
            true
        }
        Some(at) if fight.now.saturating_sub(at) >= fight.cfg.ready_check_timeout_ms => {
            state.ready_asked_ms = None;
            false
        }
        Some(_) => false,
        None => {
            answers.clear();
            state.ready_asked_ms = Some(fight.now);
            out.ready_checks.push(fight.roster.leader);
            fight.call(
                out,
                "Ready check — pulling once everyone is ready.".to_owned(),
                true,
            );
            false
        }
    }
}

/// How far around a pull target its pack reaches (yards) — the social-aggro radius a pull drags.
const PACK_RADIUS: f32 = 10.0;

/// The pre-pull Sap (D14): a pack bigger than `cc_max_uncontrolled` gets one humanoid sapped by a
/// free rogue before the pull. Returns whether the pull must wait for it (a Sap assigned and not
/// yet holding).
fn pre_pull_sap(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    tank: u64,
    target: u64,
    pullable: &dyn Fn(u64) -> bool,
    out: &mut Directives,
) -> bool {
    let view = fight.view;
    let pending = |state: &GroupTactics| {
        state.cc.iter().any(|(&mob, a)| {
            a.kind == CcKind::Sap && a.held_ms.is_none() && view.alive(mob) && !view.in_combat(mob)
        })
    };
    if !fight.cfg.cc_enabled {
        return false;
    }
    if pending(state) {
        return true;
    }
    let mut pack: Vec<u64> = view
        .hostiles_near(target, PACK_RADIUS)
        .into_iter()
        .filter(|&mob| pullable(mob))
        .collect();
    if !pack.contains(&target) {
        pack.push(target);
    }
    let max = usize::try_from(fight.cfg.cc_max_uncontrolled).unwrap_or(usize::MAX);
    if pack.len() <= max || pack.iter().any(|mob| state.cc.contains_key(mob)) {
        return false;
    }
    let busy: BTreeSet<u64> = state.cc.values().map(|a| a.caster).collect();
    let Some(rogue) = fight
        .roster
        .members
        .iter()
        .find(|m| {
            m.is_bot
                && m.guid != tank
                && !busy.contains(&m.guid)
                && view.alive(m.guid)
                && CcKind::for_class(view.class(m.guid)).contains(&CcKind::Sap)
        })
        .map(|m| m.guid)
    else {
        return false;
    };
    let tank_at = view.position(tank).unwrap_or((0.0, 0.0, 0.0));
    let Some(mob) = pack
        .into_iter()
        .filter(|&mob| {
            mob != target
                && CcKind::Sap.fits(view.creature_type(mob))
                && !state.given_up.contains(&(mob, CcKind::Sap))
        })
        .max_by_key(|&mob| {
            let d = view.position(mob).map_or(0.0, |p| distance(p, tank_at));
            (
                playerbot::num::trunc_f32_u32(d * 10.0),
                std::cmp::Reverse(mob),
            )
        })
    else {
        return false;
    };
    state.cc.insert(
        mob,
        CcAssign {
            caster: rogue,
            kind: CcKind::Sap,
            since_ms: fight.now,
            held_ms: None,
        },
    );
    fight.call(
        out,
        format!(
            "{}: sap {} ({}).",
            view.name(rogue),
            view.name(mob),
            icon_name(CcKind::Sap.icon())
        ),
        false,
    );
    true
}

/// `mob`'s health in percent of its maximum (100 when unknown).
fn health_pct(view: &dyn TacticsView, mob: u64) -> u32 {
    let max = view.max_health(mob);
    if max == 0 {
        return 100;
    }
    u32::try_from(u64::from(view.health(mob)) * 100 / u64::from(max)).unwrap_or(100)
}

/// The group's tanks, main tank first: the bots bound to the MT / OT slots, then any human in a
/// tanking posture (Defensive Stance, Bear / Dire Bear Form, Righteous Fury). When no bot holds
/// the MT slot a tanking human leads the list — gate on the human's threat (design D13).
fn tanks(view: &dyn TacticsView, roster: &Roster) -> Vec<u64> {
    let mut bot_tanks: Vec<(u8, u64)> = roster
        .members
        .iter()
        .filter_map(|m| match m.slot {
            Some(RaidSlot::MainTank) => Some((0, m.guid)),
            Some(RaidSlot::OffTank(n)) => Some((n, m.guid)),
            _ => None,
        })
        .filter(|&(_, guid)| view.alive(guid))
        .collect();
    bot_tanks.sort_unstable();
    let humans = roster
        .members
        .iter()
        .filter(|m| !m.is_bot && view.alive(m.guid) && human_is_tanking(view, m.guid))
        .map(|m| m.guid);
    let has_bot_mt = bot_tanks.first().is_some_and(|&(n, _)| n == 0);
    if has_bot_mt {
        bot_tanks
            .into_iter()
            .map(|(_, g)| g)
            .chain(humans)
            .collect()
    } else {
        humans
            .chain(bot_tanks.into_iter().map(|(_, g)| g))
            .collect()
    }
}

/// Whether a human member stands in a tanking posture.
fn human_is_tanking(view: &dyn TacticsView, guid: u64) -> bool {
    match view.class(guid) {
        CLASS_WARRIOR => view.form(guid) == FORM_DEFENSIVE_STANCE,
        CLASS_DRUID => matches!(view.form(guid), FORM_BEAR | FORM_DIRE_BEAR),
        CLASS_PALADIN => view.has_aura(guid, RIGHTEOUS_FURY),
        _ => false,
    }
}

/// The bot that speaks for the group (§4 / D12): the leader when a bot leads; when a human leads,
/// the bot main tank, else the first bot off-tank, else the first bot in raid order.
fn leader_voice(roster: &Roster) -> Option<u64> {
    let bot = |pred: &dyn Fn(&RosterMember) -> bool| {
        roster
            .members
            .iter()
            .find(|m| m.is_bot && pred(m))
            .map(|m| m.guid)
    };
    bot(&|m| m.guid == roster.leader)
        .or_else(|| bot(&|m| m.slot == Some(RaidSlot::MainTank)))
        .or_else(|| bot(&|m| matches!(m.slot, Some(RaidSlot::OffTank(_)))))
        .or_else(|| bot(&|_| true))
}

/// The bot that marks the kill order (D14): the bot main tank, else the leader voice (the bot that
/// leads, or that speaks for a human-led group when a human tanks).
fn marker(roster: &Roster) -> Option<u64> {
    roster
        .members
        .iter()
        .find(|m| m.is_bot && m.slot == Some(RaidSlot::MainTank))
        .map(|m| m.guid)
        .or_else(|| leader_voice(roster))
}

/// Keep the fight's marks up (D14). Every crowd-controlled mob wears its CC's icon (moon for a
/// sheep, …); the kill order takes the rest: the mob the main tank is on gets skull, the others
/// follow by lowest health (upstream `MarkRtiAction`'s pick), each keeps its mark once given, and
/// when a marked mob dies the order closes up — the next one becomes skull. Marks somebody else
/// placed this fight (a human marking the pull) win: the coordinator then leaves the marks alone.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/RtiAction.cpp
/// `MarkRtiAction::Execute` (the lowest-health unmarked attacker).
fn mark_kill_order(fight: &Fight<'_>, state: &mut GroupTactics, out: &mut Directives) {
    let view = fight.view;
    let Some(marker) = marker(fight.roster) else {
        return;
    };
    if fight.engaged.is_empty() {
        return;
    }
    if !state.foreign_marks {
        state.foreign_marks = (0..8u8).any(|slot| {
            let unit = view.raid_marker(marker, slot);
            unit != 0 && !state.marked.contains(&unit) && view.alive(unit)
        });
    }
    if state.foreign_marks {
        return;
    }

    // The crowd controls' icons first, each its own (or a free one if two share it).
    let (mut desired, used) = cc_icons(state);

    // The kill order over the mobs that may be fought.
    let skull_before = state.kill_order.first().copied();
    let eligible: BTreeSet<u64> = fight
        .engaged
        .iter()
        .copied()
        .filter(|&mob| !state.controlled(view, mob))
        .collect();
    state
        .kill_order
        .retain(|mob| eligible.contains(mob) && view.alive(*mob));
    // A mob running away at low health goes to the head of the order: let it go and it comes back
    // with the room behind it (design §16 D40, R13: "a fleeing mob must be stopped before it brings
    // back others"). Upstream's bots have no such priority — its threat value only stops counting a
    // fleeing mob's threat (`ThreatValue::Calculate`); this is the coordinator's call.
    if let Some(runner) = eligible
        .iter()
        .copied()
        .filter(|&mob| view.fleeing(mob))
        .min_by_key(|&mob| (view.health(mob), mob))
        && state.kill_order.first() != Some(&runner)
    {
        state.kill_order.retain(|&mob| mob != runner);
        state.kill_order.insert(0, runner);
        if state.fled.insert(runner) {
            tracing::info!(
                group = fight.roster.group_id,
                mob = runner,
                "dungeon: a mob flees — skull on it"
            );
        }
    }
    let mut fresh: Vec<u64> = eligible
        .iter()
        .copied()
        .filter(|mob| !state.kill_order.contains(mob))
        .collect();
    if state.kill_order.is_empty() {
        // A new order: the main tank's mob — or a released one, the post-pull kill — leads it.
        let tank_target = fight.tanks.first().map(|&tank| view.target_of(tank));
        fresh.sort_by_key(|&mob| {
            (
                !state.released.contains(&mob) && Some(mob) != tank_target,
                view.health(mob),
                mob,
            )
        });
    } else {
        // Late adds join behind the marks already called.
        fresh.sort_by_key(|&mob| (view.health(mob), mob));
    }
    state.kill_order.extend(fresh);
    let kill_icons = KILL_ICONS
        .iter()
        .copied()
        .filter(|&icon| used.get(usize::from(icon)) == Some(&false));
    let kill: Vec<(u8, u64)> = kill_icons.zip(state.kill_order.iter().copied()).collect();
    desired.extend(kill.iter().copied());

    let mut changed = false;
    for (icon, mob) in desired {
        let slot = usize::from(icon - 1);
        if state.marks.get(slot).copied() != Some(mob) {
            if let Some(entry) = state.marks.get_mut(slot) {
                *entry = mob;
            }
            state.marked.insert(mob);
            out.marks.push(Mark {
                marker,
                target: mob,
                icon,
            });
            changed = true;
        }
    }
    if !changed || kill.is_empty() {
        return;
    }
    if !state.order_called {
        state.order_called = true;
        let names: Vec<String> = kill
            .iter()
            .take(3)
            .map(|&(icon, mob)| format!("{} {}", icon_name(icon), view.name(mob)))
            .collect();
        fight.call(out, format!("Kill order: {}.", names.join(", ")), false);
    } else if let Some(&skull) = state.kill_order.first()
        && skull_before != Some(skull)
    {
        fight.call(out, format!("Skull on {}.", view.name(skull)), false);
    }
}

/// The icon each crowd-controlled mob wears — its CC's own, or a free fallback when two share it
/// — and which icons (indexed 1..=8) that leaves taken.
fn cc_icons(state: &GroupTactics) -> (Vec<(u8, u64)>, [bool; 9]) {
    let mut used = [false; 9];
    let mut desired = Vec::new();
    for (&mob, assign) in &state.cc {
        let free = |icon: u8| used.get(usize::from(icon)) == Some(&false);
        let preferred = assign.kind.icon();
        let icon = if free(preferred) {
            Some(preferred)
        } else {
            CC_FALLBACK_ICONS.iter().copied().find(|&icon| free(icon))
        };
        if let Some(icon) = icon {
            if let Some(slot) = used.get_mut(usize::from(icon)) {
                *slot = true;
            }
            desired.push((icon, mob));
        }
    }
    (desired, used)
}

/// At most this many tactical lines wait for the narration gap; older ones are dropped (they
/// describe a fight that has already moved on).
const MAX_PENDING_LINES: usize = 4;

/// Pace the leader voice (D12: event-driven and throttled). Critical calls go out at once, one
/// line each. A tick's tactical calls are joined into one line, and the voice speaks a tactical
/// line at most once per `narration_gap_ms` — what comes in between waits and goes out together
/// with the next one, so a busy pull reads as a few clear calls rather than a flood.
fn pace_narration(fight: &Fight<'_>, state: &mut GroupTactics, out: &mut Directives) {
    let Some(voice) = fight.voice else {
        out.calls.clear();
        return;
    };
    let (critical, tactical): (Vec<Call>, Vec<Call>) = std::mem::take(&mut out.calls)
        .into_iter()
        .partition(|c| c.critical);
    out.calls = critical;
    state
        .pending_lines
        .extend(tactical.into_iter().map(|c| c.line));
    let overflow = state.pending_lines.len().saturating_sub(MAX_PENDING_LINES);
    state.pending_lines.drain(..overflow);
    if state.pending_lines.is_empty() {
        return;
    }
    let now = fight.now;
    if state
        .last_tactical_ms
        .is_some_and(|at| now.saturating_sub(at) < fight.cfg.narration_gap_ms)
    {
        return;
    }
    state.last_tactical_ms = Some(now);
    out.calls.push(Call {
        voice,
        line: std::mem::take(&mut state.pending_lines).join(" "),
        critical: false,
    });
}

/// The chat name of raid icon `icon` (1..=8).
fn icon_name(icon: u8) -> &'static str {
    match icon {
        1 => "star",
        2 => "circle",
        3 => "diamond",
        4 => "triangle",
        5 => "moon",
        6 => "square",
        7 => "cross",
        _ => "skull",
    }
}

/// The living mobs fighting any member, in guid order.
fn engaged_mobs(view: &dyn TacticsView, roster: &Roster) -> BTreeSet<u64> {
    let members: BTreeSet<u64> = roster.members.iter().map(|m| m.guid).collect();
    roster
        .members
        .iter()
        .flat_map(|m| view.attackers_of(m.guid))
        .filter(|&mob| !members.contains(&mob) && view.alive(mob))
        .collect()
}

/// The tank holding `mob` — the group tank with the most threat on it (so the gate follows a tank
/// swap), with that threat. `None` only for a tankless group.
fn holding_tank(view: &dyn TacticsView, mob: u64, tanks: &[u64]) -> Option<(u64, f32)> {
    tanks
        .iter()
        .map(|&tank| (tank, view.threat_from(mob, tank)))
        .fold(None::<(u64, f32)>, |best, cand| match best {
            Some(b) if b.1 >= cand.1 => Some(b),
            _ => Some(cand),
        })
}

/// The backstop warning (D5): a member at the threat line under the tank holding an open mob is
/// told to back off, at most once per `backoff_warn_cooldown_ms`. A human is warned (a critical
/// call) as they reach the bots' own hold line; a bot only once it is past the cap itself — it
/// throttles at the hold line on its own.
fn backstop(
    fight: &Fight<'_>,
    gates: &[ThreatGate],
    state: &mut GroupTactics,
    out: &mut Directives,
) {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    let full_cap = Dungeon {
        threat_cap_margin_pct: 100,
        ..cfg.clone()
    };
    for member in &fight.roster.members {
        if fight.tanks.contains(&member.guid)
            || matches!(member.slot, Some(RaidSlot::Healer(_)))
            || !view.alive(member.guid)
        {
            continue;
        }
        let Some(me) = view.position(member.guid) else {
            continue;
        };
        let over = gates.iter().filter(|g| g.open).any(|gate| {
            let Some(mob) = view.position(gate.target) else {
                return false;
            };
            let my = view.threat_from(gate.target, member.guid);
            let tank = view.threat_from(gate.target, gate.tank);
            let line = if member.is_bot { &full_cap } else { cfg };
            over_threat_line(line, my, tank, distance(me, mob))
        });
        if !over {
            continue;
        }
        let last = state.warned.get(&member.guid).copied();
        if last.is_some_and(|at| now.saturating_sub(at) < cfg.backoff_warn_cooldown_ms) {
            continue;
        }
        state.warned.insert(member.guid, now);
        fight.call(
            out,
            format!("Back off, {}!", view.name(member.guid)),
            !member.is_bot,
        );
    }
}

fn distance(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    let (dx, dy, dz) = (a.0 - b.0, a.1 - b.1, a.2 - b.2);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A scripted map for the tactics.
    #[derive(Default)]
    pub(crate) struct FakeView {
        pub now: u64,
        pub dead: BTreeSet<u64>,
        pub positions: HashMap<u64, (f32, f32, f32)>,
        pub attackers: HashMap<u64, Vec<u64>>,
        pub threat: HashMap<u64, Vec<(u64, f32)>>,
        pub classes: HashMap<u64, u8>,
        pub forms: HashMap<u64, u8>,
        pub auras: BTreeSet<(u64, u32)>,
        pub targets: HashMap<u64, u64>,
        pub health: HashMap<u64, u32>,
        pub markers: [u64; 8],
        pub max_health: HashMap<u64, u32>,
        pub out_of_combat: BTreeSet<u64>,
        pub ccd: BTreeSet<u64>,
        pub creature_types: HashMap<u64, u8>,
        pub mana: HashMap<u64, u32>,
        pub players: BTreeSet<u64>,
        /// Every unit this view lists as hostile to anyone (the pull search).
        pub hostiles: Vec<u64>,
        /// The live creature of each route spawn.
        pub spawn_units: HashMap<u32, u64>,
        /// The units that sit.
        pub seated: BTreeSet<u64>,
        pub broken_gear: BTreeSet<u64>,
        /// The units walking (patrols).
        pub walking: BTreeSet<u64>,
        pub fleeing: BTreeSet<u64>,
        /// The live game object of each route object spawn.
        pub spawn_objects: HashMap<u32, u64>,
        /// Each game object's state and position.
        pub objects: HashMap<u64, (u8, (f32, f32, f32))>,
        /// The units on another map: like the live seam's `unit_name`, the view names none of them.
        pub off_map: BTreeSet<u64>,
    }

    impl FakeView {
        /// `mob` is fighting `victim`, with the given threat table (sorted here, highest first).
        pub(crate) fn fight(&mut self, mob: u64, victim: u64, mut table: Vec<(u64, f32)>) {
            table.sort_by(|a, b| b.1.total_cmp(&a.1));
            self.attackers.entry(victim).or_default().push(mob);
            self.threat.insert(mob, table);
            self.positions.entry(mob).or_insert((0.0, 0.0, 0.0));
        }
    }

    impl TacticsView for FakeView {
        fn now_ms(&self) -> u64 {
            self.now
        }
        fn alive(&self, unit: u64) -> bool {
            !self.dead.contains(&unit)
        }
        fn position(&self, unit: u64) -> Option<(f32, f32, f32)> {
            Some(
                self.positions
                    .get(&unit)
                    .copied()
                    .unwrap_or((0.0, 0.0, 0.0)),
            )
        }
        fn attackers_of(&self, unit: u64) -> Vec<u64> {
            self.attackers.get(&unit).cloned().unwrap_or_default()
        }
        fn threat_list(&self, mob: u64) -> Vec<(u64, f32)> {
            self.threat.get(&mob).cloned().unwrap_or_default()
        }
        fn threat_from(&self, mob: u64, unit: u64) -> f32 {
            self.threat
                .get(&mob)
                .and_then(|t| t.iter().find(|e| e.0 == unit))
                .map_or(0.0, |e| e.1)
        }
        fn name(&self, unit: u64) -> String {
            if self.off_map.contains(&unit) {
                String::new()
            } else {
                format!("U{unit}")
            }
        }
        fn class(&self, unit: u64) -> u8 {
            self.classes.get(&unit).copied().unwrap_or(0)
        }
        fn form(&self, unit: u64) -> u8 {
            self.forms.get(&unit).copied().unwrap_or(0)
        }
        fn has_aura(&self, unit: u64, spell: u32) -> bool {
            self.auras.contains(&(unit, spell))
        }
        fn target_of(&self, unit: u64) -> u64 {
            self.targets.get(&unit).copied().unwrap_or(0)
        }
        fn health(&self, unit: u64) -> u32 {
            self.health.get(&unit).copied().unwrap_or(1_000)
        }
        fn raid_marker(&self, _member: u64, slot: u8) -> u64 {
            self.markers.get(usize::from(slot)).copied().unwrap_or(0)
        }
        fn max_health(&self, unit: u64) -> u32 {
            self.max_health.get(&unit).copied().unwrap_or(1_000)
        }
        fn in_combat(&self, unit: u64) -> bool {
            !self.out_of_combat.contains(&unit)
        }
        fn is_cc(&self, unit: u64) -> bool {
            self.ccd.contains(&unit)
        }
        fn creature_type(&self, unit: u64) -> u8 {
            self.creature_types.get(&unit).copied().unwrap_or(7)
        }
        fn is_creature(&self, unit: u64) -> bool {
            !self.players.contains(&unit)
        }
        fn mana_pct(&self, unit: u64) -> u32 {
            self.mana.get(&unit).copied().unwrap_or(100)
        }
        fn hostiles_near(&self, unit: u64, range: f32) -> Vec<u64> {
            let at = self.position(unit).unwrap_or((0.0, 0.0, 0.0));
            self.hostiles
                .iter()
                .copied()
                .filter(|&h| {
                    self.position(h)
                        .is_some_and(|p| super::distance(p, at) <= range)
                })
                .collect()
        }
        fn attackable_by(&self, _bot: u64, target: u64) -> bool {
            self.alive(target)
        }
        fn spawn_unit(&self, spawn: u32) -> Option<u64> {
            self.spawn_units.get(&spawn).copied()
        }
        fn sitting(&self, unit: u64) -> bool {
            self.seated.contains(&unit)
        }
        fn gear_broken(&self, unit: u64) -> bool {
            self.broken_gear.contains(&unit)
        }
        fn moving(&self, unit: u64) -> bool {
            self.walking.contains(&unit)
        }
        fn fleeing(&self, unit: u64) -> bool {
            self.fleeing.contains(&unit)
        }
        fn spawn_object(&self, spawn: u32) -> Option<u64> {
            self.spawn_objects.get(&spawn).copied()
        }
        fn object_state(&self, go: u64) -> Option<(u8, (f32, f32, f32))> {
            self.objects.get(&go).copied()
        }
    }

    impl FakeView {
        /// Apply the marks the tactics asked for, as the server would.
        pub(crate) fn place(&mut self, marks: &[Mark]) {
            for mark in marks {
                for slot in &mut self.markers {
                    if *slot == mark.target {
                        *slot = 0;
                    }
                }
                if let Some(slot) = self.markers.get_mut(usize::from(mark.icon - 1)) {
                    *slot = mark.target;
                }
            }
        }
    }

    pub(crate) const BANDS: Bands = Bands {
        medium_health_pct: 70,
        almost_full_health_pct: 85,
    };

    pub(crate) const TANK: u64 = 10;
    pub(crate) const HEALER: u64 = 11;
    pub(crate) const DPS: u64 = 12;
    pub(crate) const HUMAN: u64 = 1;
    pub(crate) const MOB: u64 = 100;

    pub(crate) fn bot(guid: u64, slot: RaidSlot) -> RosterMember {
        RosterMember {
            guid,
            is_bot: true,
            slot: Some(slot),
        }
    }
    pub(crate) fn human(guid: u64) -> RosterMember {
        RosterMember {
            guid,
            is_bot: false,
            slot: None,
        }
    }

    /// A human leader with a bot tank, healer and DPS.
    pub(crate) fn party() -> Roster {
        Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![
                human(HUMAN),
                bot(TANK, RaidSlot::MainTank),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        }
    }

    fn orders_of(d: &Directives, guid: u64) -> CoordinatorOrders {
        d.orders
            .iter()
            .find(|(g, _)| *g == guid)
            .map(|(_, o)| o.clone())
            .unwrap_or_default()
    }

    /// D5: the DPS gate on the tank's mob stays shut until the tank has held the top of the
    /// threat list for `dps_open_hold_ms`, then opens with one "Start DPS!".
    #[test]
    fn dps_open_waits_for_the_tank_to_hold_the_mob() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);

        let first = tactics.plan(&view, &party(), &cfg, BANDS);
        let gate = orders_of(&first, DPS).gate(MOB).copied();
        assert_eq!(
            gate,
            Some(ThreatGate {
                target: MOB,
                tank: TANK,
                open: false
            })
        );
        assert!(!first.calls.iter().any(|c| c.line == "Start DPS!"));

        view.now = cfg.dps_open_hold_ms - 1;
        let early = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(!orders_of(&early, DPS).gate(MOB).is_some_and(|g| g.open));

        view.now = cfg.dps_open_hold_ms;
        let open = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(orders_of(&open, DPS).gate(MOB).is_some_and(|g| g.open));
        assert_eq!(
            open.calls,
            vec![Call {
                voice: TANK,
                line: "Start DPS!".to_owned(),
                critical: true
            }]
        );
        // Said once per fight.
        view.now += 500;
        assert!(tactics.plan(&view, &party(), &cfg, BANDS).calls.is_empty());
    }

    /// The tank losing the top of the list restarts the hold window.
    #[test]
    fn losing_the_top_restarts_the_hold() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        tactics.plan(&view, &party(), &cfg, BANDS);
        view.now = 1_000;
        view.threat.insert(MOB, vec![(HEALER, 80.0), (TANK, 50.0)]);
        tactics.plan(&view, &party(), &cfg, BANDS);
        view.now = 2_500;
        view.threat.insert(MOB, vec![(TANK, 120.0), (HEALER, 80.0)]);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(!orders_of(&d, DPS).gate(MOB).is_some_and(|g| g.open));
        view.now = 2_500 + cfg.dps_open_hold_ms;
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(orders_of(&d, DPS).gate(MOB).is_some_and(|g| g.open));
    }

    /// The grace window (D13): a tank that never takes the mob does not hold the DPS forever.
    #[test]
    fn the_gate_opens_after_the_timeout() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, HEALER, vec![(HEALER, 300.0), (TANK, 10.0)]);
        tactics.plan(&view, &party(), &cfg, BANDS);
        view.now = cfg.dps_open_timeout_ms;
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(orders_of(&d, DPS).gate(MOB).is_some_and(|g| g.open));
    }

    /// Healers and tanks are never gated.
    #[test]
    fn only_the_dps_is_gated() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(orders_of(&d, TANK).gates.is_empty());
        assert!(orders_of(&d, HEALER).gates.is_empty());
        assert_eq!(orders_of(&d, DPS).gates.len(), 1);
    }

    /// A human in Defensive Stance with no bot tank is the tank the DPS gate on (D13).
    #[test]
    fn a_human_tank_is_gated_on() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.classes.insert(HUMAN, CLASS_WARRIOR);
        view.forms.insert(HUMAN, FORM_DEFENSIVE_STANCE);
        let roster = Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![
                human(HUMAN),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        view.fight(MOB, HUMAN, vec![(HUMAN, 40.0)]);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(
            orders_of(&d, DPS).gate(MOB).map(|g| g.tank),
            Some(HUMAN),
            "the DPS measure themselves against the human tank"
        );
        // A human mage is no tank: with nobody tanking, nothing is gated.
        view.forms.insert(HUMAN, 0);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(orders_of(&d, DPS).gates.is_empty());
    }

    /// The gate's tank follows a tank swap: the off-tank that out-threats the MT on a mob is the
    /// one the DPS measure against.
    #[test]
    fn the_gate_follows_the_tank_holding_the_mob() {
        const OT: u64 = 13;
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        let mut roster = party();
        roster.members.push(bot(OT, RaidSlot::OffTank(1)));
        view.fight(MOB, OT, vec![(OT, 900.0), (TANK, 100.0)]);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, DPS).gate(MOB).map(|g| g.tank), Some(OT));
    }

    /// The backstop (D5): a human DPS climbing to the line under the tank is told to back off —
    /// once per cooldown, as a critical call.
    #[test]
    fn the_leader_warns_a_human_about_to_pull_aggro() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        let roster = Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![
                human(HUMAN),
                bot(TANK, RaidSlot::MainTank),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        view.positions.insert(HUMAN, (25.0, 0.0, 0.0));
        view.fight(MOB, TANK, vec![(TANK, 1_000.0), (HUMAN, 100.0)]);
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.now = cfg.dps_open_hold_ms;
        tactics.plan(&view, &roster, &cfg, BANDS);
        // Ranged: the line is 1000 × 1.3 × 0.9 = 1170.
        view.threat
            .insert(MOB, vec![(HUMAN, 1_200.0), (TANK, 1_000.0)]);
        view.now += 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(d.calls.contains(&Call {
            voice: TANK,
            line: "Back off, U1!".to_owned(),
            critical: true
        }));
        view.now += 100;
        let again = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(
            !again.calls.iter().any(|c| c.line.starts_with("Back off")),
            "throttled"
        );
    }

    /// Switched off, the coordinator clears every order and stays silent.
    #[test]
    fn disabled_tactics_issue_no_orders() {
        let cfg = Dungeon {
            enabled: false,
            ..Dungeon::default()
        };
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(
            d.orders
                .iter()
                .all(|(_, o)| *o == CoordinatorOrders::default())
        );
        assert!(d.calls.is_empty());
    }

    const MOB_B: u64 = 101;
    const MOB_C: u64 = 102;

    /// D14: the pull is marked skull on the tank's mob, then cross on the next (lowest health
    /// first), placed by the bot tank, with one kill-order call.
    #[test]
    fn marks_are_assigned_skull_then_cross() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        view.fight(MOB_B, TANK, vec![(TANK, 30.0)]);
        view.fight(MOB_C, HEALER, vec![(HEALER, 30.0)]);
        view.targets.insert(TANK, MOB_B);
        view.health.insert(MOB, 900);
        view.health.insert(MOB_C, 400);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert_eq!(
            d.marks,
            vec![
                Mark {
                    marker: TANK,
                    target: MOB_B,
                    icon: 8
                },
                Mark {
                    marker: TANK,
                    target: MOB_C,
                    icon: 7
                },
                Mark {
                    marker: TANK,
                    target: MOB,
                    icon: 6
                },
            ]
        );
        assert!(
            d.calls
                .iter()
                .any(|c| c.line.starts_with("Kill order: skull U101, cross U102"))
        );
        view.place(&d.marks);
        // Stable: nothing re-marked while the order holds.
        view.now += 100;
        assert!(tactics.plan(&view, &party(), &cfg, BANDS).marks.is_empty());
    }

    /// D14: the skull dying closes the order up — cross becomes skull — and the leader says so.
    #[test]
    fn a_kill_re_marks_the_next_mob_skull() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        view.fight(MOB_B, TANK, vec![(TANK, 30.0)]);
        view.targets.insert(TANK, MOB);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        view.place(&d.marks);
        view.dead.insert(MOB);
        view.now += cfg.narration_gap_ms;
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert_eq!(
            d.marks,
            vec![Mark {
                marker: TANK,
                target: MOB_B,
                icon: 8
            }]
        );
        assert!(d.calls.iter().any(|c| c.line.contains("Skull on U101.")));
    }

    /// D40 (R13): a mob running away at low health takes the skull from the tank's mob, so the
    /// group stops it before it fetches the room behind it — and the leader says so.
    #[test]
    fn a_fleeing_mob_takes_the_skull_from_the_tanks_mob() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        view.fight(MOB_B, TANK, vec![(TANK, 30.0)]);
        view.targets.insert(TANK, MOB);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        view.place(&d.marks);
        assert_eq!(view.raid_marker(TANK, 7), MOB, "the tank's mob leads");
        view.fleeing.insert(MOB_B);
        view.now += cfg.narration_gap_ms;
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(
            d.marks.contains(&Mark {
                marker: TANK,
                target: MOB_B,
                icon: 8
            }),
            "{:?}",
            d.marks
        );
        assert!(d.calls.iter().any(|c| c.line.contains("Skull on U101.")));
    }

    /// A human who marks the pull keeps the marks: the coordinator places none that fight.
    #[test]
    fn a_humans_marks_win() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        view.fight(MOB_B, TANK, vec![(TANK, 30.0)]);
        view.markers[7] = MOB_B;
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(d.marks.is_empty());
    }

    /// When a human tanks, the leader voice bot marks.
    #[test]
    fn with_a_human_tank_the_voice_marks() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.classes.insert(HUMAN, CLASS_WARRIOR);
        view.forms.insert(HUMAN, FORM_DEFENSIVE_STANCE);
        let roster = Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![
                human(HUMAN),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        view.fight(MOB, HUMAN, vec![(HUMAN, 40.0)]);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.marks.first().map(|m| m.marker), Some(HEALER));
    }

    const MAGE: u64 = 14;
    const POLYMORPH: u32 = 12_826;

    /// A human-led party with a bot tank, healer and mage, fighting three humanoids — one more
    /// than `cc_max_uncontrolled` — `MOB` on the tank, `MOB_B` on the healer and `MOB_C` far out.
    fn three_mob_pull() -> (Roster, FakeView) {
        let roster = Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![
                human(HUMAN),
                bot(TANK, RaidSlot::MainTank),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(MAGE, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        let mut view = FakeView::default();
        view.classes.insert(MAGE, 8);
        view.fight(MOB, TANK, vec![(TANK, 50.0)]);
        view.fight(MOB_B, HEALER, vec![(HEALER, 30.0)]);
        view.fight(MOB_C, HEALER, vec![(HEALER, 10.0)]);
        view.positions.insert(MOB_C, (20.0, 0.0, 0.0));
        view.targets.insert(TANK, MOB);
        (roster, view)
    }

    /// D10/D14: the extra mob of a pull is assigned to the one bot that can CC it — the mage
    /// polymorphs the add farthest from the tank, never the tank's mob — every bot learns it is held,
    /// it wears moon, and the leader calls it.
    #[test]
    fn the_extra_mob_is_assigned_to_a_cc_bot() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, view) = three_mob_pull();
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(
            orders_of(&d, MAGE).cc,
            Some(CcOrder {
                target: MOB_C,
                kind: CcKind::Polymorph
            })
        );
        for bot in [TANK, HEALER, MAGE] {
            assert_eq!(orders_of(&d, bot).cc_reserved, vec![MOB_C]);
            assert!(orders_of(&d, bot).directed);
        }
        assert!(orders_of(&d, TANK).cc.is_none());
        assert!(d.marks.contains(&Mark {
            marker: TANK,
            target: MOB_C,
            icon: 5
        }));
        assert!(
            !d.marks.iter().any(|m| m.target == MOB_C && m.icon != 5),
            "the CC'd mob is not in the kill order"
        );
        assert!(
            d.calls
                .iter()
                .any(|c| c.line.contains("U14: sheep U102 (moon)."))
        );
        // The held mob has no threat gate: nobody may hit it at all.
        assert!(orders_of(&d, MAGE).gate(MOB_C).is_none());
    }

    /// The tank's own mob is never the one crowd-controlled, however far out it is.
    #[test]
    fn the_tanks_mob_is_never_ccd() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        view.positions.insert(MOB, (30.0, 0.0, 0.0));
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, MAGE).cc.map(|o| o.target), Some(MOB_C));
    }

    /// A mob CC'd after its gate already opened (the CC caster joined late) loses that gate: once
    /// released, the tank has to take it again before the DPS open.
    #[test]
    fn a_late_cc_resets_the_mobs_gate() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        view.dead.insert(MAGE);
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.now = cfg.dps_open_timeout_ms;
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.dead.remove(&MAGE);
        view.now += 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, MAGE).cc.map(|o| o.target), Some(MOB_C));
        view.auras.insert((MOB_C, POLYMORPH));
        view.ccd.insert(MOB_C);
        view.dead.insert(MOB);
        view.dead.insert(MOB_B);
        view.now += cfg.narration_gap_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, MAGE).cc_released, vec![MOB_C]);
        view.ccd.remove(&MOB_C);
        view.now += 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(
            !orders_of(&d, MAGE).gate(MOB_C).is_some_and(|g| g.open),
            "the old open gate must not carry over"
        );
    }

    /// A pull within `cc_max_uncontrolled` is just killed.
    #[test]
    fn a_small_pull_gets_no_cc() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        view.dead.insert(MOB_C);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(orders_of(&d, MAGE).cc.is_none());
    }

    /// No CC for a mob the class cannot take (a mage cannot sheep undead).
    #[test]
    fn a_cc_must_fit_the_creature_type() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        for mob in [MOB, MOB_B, MOB_C] {
            view.creature_types.insert(mob, 6);
        }
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(orders_of(&d, MAGE).cc.is_none());
    }

    /// D14: the sheep is not broken while anything else is left; once the rest are dead the
    /// coordinator releases it (its duty ends, it joins the kill order as skull) and its gate
    /// starts shut — the tank takes it before the DPS open.
    #[test]
    fn a_ccd_mob_is_released_only_when_nothing_else_is_left() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.auras.insert((MOB_C, POLYMORPH));
        view.ccd.insert(MOB_C);
        view.now = 20_000;
        view.dead.insert(MOB);
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(
            orders_of(&d, MAGE).cc_released.is_empty(),
            "MOB_B is still up"
        );
        assert_eq!(orders_of(&d, MAGE).cc_reserved, vec![MOB_C]);

        view.dead.insert(MOB_B);
        view.now += cfg.narration_gap_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, MAGE).cc_released, vec![MOB_C]);
        assert!(orders_of(&d, MAGE).cc.is_none());
        assert!(orders_of(&d, MAGE).cc_reserved.is_empty());
        assert!(d.marks.contains(&Mark {
            marker: TANK,
            target: MOB_C,
            icon: 8
        }));
        assert!(d.calls.iter().any(|c| c.line.contains("Breaking U102")));

        // The tank breaks the sheep and holds it: the gate opens only after the hold window.
        view.ccd.remove(&MOB_C);
        view.threat.insert(MOB_C, vec![(TANK, 100.0), (MAGE, 80.0)]);
        view.now += 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(!orders_of(&d, MAGE).gate(MOB_C).is_some_and(|g| g.open));
        view.now += cfg.dps_open_hold_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(orders_of(&d, MAGE).gate(MOB_C).is_some_and(|g| g.open));
    }

    /// A CC that never lands is given up after `cc_land_timeout_ms`: the mob is fought instead and
    /// not offered that CC again this fight.
    #[test]
    fn a_cc_that_never_lands_is_given_up() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.now = cfg.cc_land_timeout_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_ne!(orders_of(&d, MAGE).cc.map(|o| o.target), Some(MOB_C));
        assert!(!orders_of(&d, MAGE).cc_reserved.contains(&MOB_C));
    }

    /// A landed CC keeps its duty past the timeout: the clock runs from the last time it held.
    #[test]
    fn a_held_cc_keeps_its_duty() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = three_mob_pull();
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.auras.insert((MOB_C, POLYMORPH));
        view.ccd.insert(MOB_C);
        view.now = cfg.cc_land_timeout_ms * 3;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(orders_of(&d, MAGE).cc.map(|o| o.target), Some(MOB_C));
    }

    /// A warlock fears only when the operator allows it (a feared mob runs into the next pack).
    #[test]
    fn fear_needs_the_operator() {
        const LOCK: u64 = 15;
        let (mut roster, mut view) = three_mob_pull();
        if let Some(slot) = roster.members.iter_mut().find(|m| m.guid == MAGE) {
            slot.guid = LOCK;
        }
        view.classes.insert(LOCK, 9);
        let mut tactics = DungeonTactics::default();
        let d = tactics.plan(&view, &roster, &Dungeon::default(), BANDS);
        assert!(
            orders_of(&d, LOCK).cc.is_none(),
            "humanoids can't be banished"
        );
        let allow = Dungeon {
            cc_allow_fear: true,
            ..Dungeon::default()
        };
        let mut tactics = DungeonTactics::default();
        let d = tactics.plan(&view, &roster, &allow, BANDS);
        assert_eq!(orders_of(&d, LOCK).cc.map(|o| o.kind), Some(CcKind::Fear));
    }

    const PACK: u64 = 200;

    /// A bot-only party led by its bot main tank, idle, with a lone mob 15 yards out.
    fn bot_led() -> (Roster, FakeView) {
        let roster = Roster {
            group_id: 2,
            leader: TANK,
            members: vec![
                bot(TANK, RaidSlot::MainTank),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        let mut view = FakeView::default();
        view.hostiles.push(PACK);
        view.out_of_combat.insert(PACK);
        view.positions.insert(PACK, (15.0, 0.0, 0.0));
        (roster, view)
    }

    /// D14: with a human leading, no bot ever pulls — every bot holds its pulls, the coordinator
    /// issues no pull, and between pulls the bots wait in line behind the tank.
    #[test]
    fn a_bot_never_pulls_for_a_human_leader() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.hostiles.push(PACK);
        view.out_of_combat.insert(PACK);
        view.positions.insert(PACK, (15.0, 0.0, 0.0));
        for tick in 0..5 {
            view.now = tick * 1_000;
            let d = tactics.plan(&view, &party(), &cfg, BANDS);
            assert!(d.pulls.is_empty(), "a human leads: bots never pull");
            for bot in [TANK, HEALER, DPS] {
                assert!(orders_of(&d, bot).hold_pulls);
            }
            assert_eq!(
                orders_of(&d, TANK).hold_behind,
                None,
                "the tank is the anchor"
            );
            assert_eq!(
                orders_of(&d, HEALER).hold_behind,
                Some(HoldBehind {
                    anchor: TANK,
                    index: 0,
                    facing: None,
                })
            );
            assert_eq!(
                orders_of(&d, DPS).hold_behind,
                Some(HoldBehind {
                    anchor: TANK,
                    index: 1,
                    facing: None,
                })
            );
        }
    }

    /// In a fight nobody holds a spot behind the tank — combat positioning takes over.
    #[test]
    fn nobody_holds_behind_the_tank_in_a_fight() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let mut view = FakeView::default();
        view.fight(MOB, TANK, vec![(TANK, 10.0)]);
        let d = tactics.plan(&view, &party(), &cfg, BANDS);
        assert_eq!(orders_of(&d, DPS).hold_behind, None);
    }

    /// D14: a bot main tank that leads pulls the next pack itself — and only it may.
    #[test]
    fn a_bot_led_group_pulls_when_ready() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, view) = bot_led();
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.pulls, vec![(TANK, PACK)]);
        assert!(d.calls.iter().any(|c| c.line == "Pulling U200."));
        assert!(!orders_of(&d, TANK).hold_pulls);
        assert!(orders_of(&d, DPS).hold_pulls);
        assert!(orders_of(&d, HEALER).hold_pulls);
        // One pull at a time: no second order inside the retry window.
        let mut view = view;
        view.now = cfg.pull_retry_ms - 1;
        assert!(tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty());
    }

    /// D14: the bot tank waits for its healer's mana.
    #[test]
    fn the_bot_tank_waits_for_healer_mana() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = bot_led();
        view.mana.insert(HEALER, cfg.pull_min_healer_mana_pct - 1);
        assert!(tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty());
        view.mana.insert(HEALER, cfg.pull_min_healer_mana_pct);
        assert_eq!(
            tactics.plan(&view, &roster, &cfg, BANDS).pulls,
            vec![(TANK, PACK)]
        );
    }

    /// The bot tank waits for the group to gather and heal up, and never pulls mid-fight.
    #[test]
    fn the_bot_tank_waits_for_the_group() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, mut view) = bot_led();
        view.positions
            .insert(DPS, (cfg.pull_regroup_range + 5.0, 0.0, 0.0));
        assert!(
            tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty(),
            "straggler"
        );
        view.positions.insert(DPS, (0.0, 0.0, 0.0));
        view.health.insert(DPS, 500);
        assert!(
            tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty(),
            "hurt"
        );
        view.health.remove(&DPS);
        view.fight(MOB, TANK, vec![(TANK, 10.0)]);
        assert!(
            tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty(),
            "in combat"
        );
    }

    /// D14 / §8: with a human in a bot-led group, the first pull waits for a ready check every
    /// human answers ready; a wipe asks again.
    #[test]
    fn the_first_pull_waits_for_the_humans_ready_check() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (mut roster, mut view) = bot_led();
        roster.members.push(human(HUMAN));
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.ready_checks, vec![TANK]);
        assert!(d.pulls.is_empty());
        assert!(
            d.calls
                .iter()
                .any(|c| c.critical && c.line.starts_with("Ready check"))
        );
        view.now = 1_000;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(
            d.pulls.is_empty() && d.ready_checks.is_empty(),
            "still waiting"
        );
        tactics.note_ready_answer(TANK, HUMAN, true);
        view.now = 2_000;
        assert_eq!(
            tactics.plan(&view, &roster, &cfg, BANDS).pulls,
            vec![(TANK, PACK)]
        );

        // A wipe, then everyone back up: a fresh ready check before the next pull.
        for m in [TANK, HEALER, DPS, HUMAN] {
            view.dead.insert(m);
        }
        view.now = 3_000;
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.dead.clear();
        view.now = 60_000;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.ready_checks, vec![TANK]);
        assert!(d.pulls.is_empty());
    }

    /// An unanswered ready check is asked again after the timeout.
    #[test]
    fn an_unanswered_ready_check_is_asked_again() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (mut roster, mut view) = bot_led();
        roster.members.push(human(HUMAN));
        tactics.plan(&view, &roster, &cfg, BANDS);
        tactics.note_ready_answer(TANK, HUMAN, false);
        view.now = cfg.ready_check_timeout_ms;
        tactics.plan(&view, &roster, &cfg, BANDS);
        view.now += 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.ready_checks, vec![TANK]);
    }

    /// D14: a pack bigger than `cc_max_uncontrolled` gets a humanoid sapped by the rogue first,
    /// and the pull waits until the Sap holds.
    #[test]
    fn a_big_pack_is_sapped_before_the_pull() {
        const ROGUE: u64 = 16;
        const PACK_B: u64 = 201;
        const PACK_C: u64 = 202;
        const SAP: u32 = 11_297;
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (mut roster, mut view) = bot_led();
        roster.members.push(bot(ROGUE, RaidSlot::Dps(2)));
        view.classes.insert(ROGUE, 4);
        for (mob, x) in [(PACK_B, 17.0), (PACK_C, 22.0)] {
            view.hostiles.push(mob);
            view.out_of_combat.insert(mob);
            view.positions.insert(mob, (x, 0.0, 0.0));
        }
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(d.pulls.is_empty(), "the pull waits for the sap");
        assert_eq!(
            orders_of(&d, ROGUE).cc,
            Some(CcOrder {
                target: PACK_C,
                kind: CcKind::Sap
            })
        );
        view.now = 500;
        assert!(tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty());
        view.auras.insert((PACK_C, SAP));
        view.ccd.insert(PACK_C);
        view.now = 1_000;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert_eq!(d.pulls, vec![(TANK, PACK)]);
        assert!(orders_of(&d, DPS).cc_reserved.contains(&PACK_C));
    }

    /// A human tank keeps the bot leader from pulling too.
    #[test]
    fn a_human_tank_stops_a_bot_led_pull() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (mut roster, mut view) = bot_led();
        roster.members.push(human(HUMAN));
        view.classes.insert(HUMAN, CLASS_WARRIOR);
        view.forms.insert(HUMAN, FORM_DEFENSIVE_STANCE);
        tactics.note_ready_answer(TANK, HUMAN, true);
        for tick in 0..3 {
            view.now = tick * 1_000;
            assert!(tactics.plan(&view, &roster, &cfg, BANDS).pulls.is_empty());
        }
    }

    /// D12: a tick's tactical calls go out as one line, and the next one waits out the gap;
    /// critical calls are never held back.
    #[test]
    fn tactical_calls_are_throttled_and_critical_ones_are_not() {
        let cfg = Dungeon::default();
        let mut tactics = DungeonTactics::default();
        let (roster, view) = three_mob_pull();
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        let tactical: Vec<&Call> = d.calls.iter().filter(|c| !c.critical).collect();
        assert_eq!(tactical.len(), 1, "one line per tick: {:?}", d.calls);
        let line = &tactical.first().map(|c| c.line.clone()).unwrap_or_default();
        assert!(
            line.contains("sheep") && line.contains("Kill order"),
            "{line}"
        );

        // The tank's mob dies at once: "Skull on …" waits out the gap, then goes out.
        let mut view = view;
        view.dead.insert(MOB);
        view.now = 100;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(!d.calls.iter().any(|c| c.line.starts_with("Skull")), "held");
        view.now = cfg.narration_gap_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(d.calls.iter().any(|c| c.line.starts_with("Skull on")));

        // A critical call goes out even inside the gap.
        view.now += 100;
        view.threat.insert(MOB_B, vec![(TANK, 50.0)]);
        view.now += cfg.dps_open_timeout_ms;
        let d = tactics.plan(&view, &roster, &cfg, BANDS);
        assert!(d.calls.iter().any(|c| c.critical && c.line == "Start DPS!"));
    }

    /// The leader voice (§4): the leader when it is a bot, else the bot main tank.
    #[test]
    fn the_voice_is_the_bot_leader_or_the_main_tank() {
        assert_eq!(leader_voice(&party()), Some(TANK));
        let mut bot_led = party();
        bot_led.leader = DPS;
        assert_eq!(leader_voice(&bot_led), Some(DPS));
    }
}
