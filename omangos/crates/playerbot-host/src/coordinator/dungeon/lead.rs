//! The bot-led dungeon run (design §16 D27): the bot tank offers to lead, and on a yes walks the
//! dungeon's route pack by pack — to each pack's pull spot, waits there until the group is ready,
//! pulls, lets the fight and the loot happen, and moves on. Deaths and wipes stop it at the last
//! cleared pack until everyone is back in and rebuffed.
//!
//! This is one more step of the dungeon tactics' plan ([`super::DungeonTactics::plan`]), pure over
//! the same [`TacticsView`], so it is tested against the same fake map. It decides; the bots'
//! own trees act on its orders (D1): the tank's [`LeadOrder`] (`Bt::LeadTheWay`), the paced pull
//! (the existing `PullOrder`), the followers' hold behind the tank, and each dead bot's
//! [`DeathOrder`] (`Bt::DungeonDeathOrder`, then `Bt::RunBackToCorpse` for a released ghost).
//!
//! Who leads: with a route for the map, the group's pulls are the lead loop's, never the old
//! nearest-pack pacer's. A group with a human in it and no human tank is asked once; a bot-only
//! group is led without asking; a human tank is never asked and the human drives. `lead`,
//! `stop leading`, `wait` and `go` work at any time, from any human in the group.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use playerbot::bot::coordination::{DeathOrder, LeadOrder, LeadWait};
use playerbot::commands::LeadCommand;
use playerbot::dungeon_route::{DungeonRoute, RouteOverride};
use playerbot_world::RaidSlot;

use super::{Call, Directives, Fight, GroupTactics, TacticsView, distance, health_pct};

/// The leader is on its spot within this many yards.
const ARRIVE_RANGE: f32 = 3.0;
/// The leader uses a route object from within this many yards of it (inside the 5-yard
/// interaction distance, with room for a door's bulk).
const USE_RANGE: f32 = 4.5;
/// A door the leader used that is still shut after this long (ms) is used again.
const USE_RETRY_MS: u64 = 5_000;
/// `GO_STATE_READY`: a door that is shut. upstream: `GOState` (SharedDefines.h).
const GO_STATE_READY: u8 = 1;
/// A wandering hostile within this many yards of the pull (the target, or the tank) is a patrol
/// the pull would drag in.
const PATROL_DANGER: f32 = 20.0;
/// A patrolling pack is pulled once a member comes within this many yards of the pull spot.
const PATROL_COME: f32 = 30.0;
/// The leader waits out patrols at one pack for at most this long (ms) after reaching its spot,
/// then pulls anyway: a loop that never clears must not stall the run.
const PATROL_WAIT_MAX_MS: u64 = 120_000;

/// The leader waits at most this long (ms) for a member out of the instance — a ghost running back
/// in, or one who revived outside and walks back — then goes on without it. The run back itself
/// gives up to the spirit healer at five minutes (`Bt::RunBackToCorpse`) and the walk in after
/// that takes a few more; past this the member is not coming soon (it keeps dying on the way, has
/// logged out, or is stuck), and a whole group standing at the last pack for it is the stall.
/// The member is still in the group: it is waited for again when it next comes in and leaves.
const AWAY_GIVEUP_MS: u64 = 10 * 60 * 1000;

/// A member's combat flag outlasting every fight the group can see holds the next pull for at most
/// this long (ms). The flag of a mob walking home clears in seconds; one that never clears is a
/// stuck combat state (live, R10 dl4: a paladin flagged in combat for minutes with nothing on any
/// threat list) and must not stall the run.
const COMBAT_LINGER_MAX_MS: u64 = 10_000;

/// `CLASS_PALADIN`, `CLASS_PRIEST`, `CLASS_SHAMAN` — the classes whose out-of-combat resurrection
/// a dead bot waits for. (A druid's Rebirth is on a half-hour cooldown: not worth waiting on.)
const REZ_CLASSES: [u8; 3] = [2, 5, 7];

/// One pack of the route as the lead loop walks it: the planned pull, owned.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeadStep {
    /// The route's pack id.
    pub pack: u32,
    /// Where the tank stands to pull it.
    pub pull_spot: (f32, f32, f32),
    /// The authored wait before the pull (ms).
    pub wait_ms: u32,
    /// The pack's `creature.guid`s.
    pub spawns: Vec<u32>,
    /// The boss's name, when the pack holds one.
    pub boss: Option<String>,
    /// A member walks a waypoint path: the pack is not where its spawns say.
    pub patrol: bool,
    /// The `gameobject.guid`s to use before the pack (a door to click, the cannon), in order.
    pub use_objects: Vec<u32>,
    /// The door `gameobject.guid`s that must stand open before the leader goes on, in order.
    pub await_doors: Vec<u32>,
}

/// The planned route of the map's dungeon, in clearing order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeadRoute {
    /// Where the group gathers on zoning in — the regroup spot before the first pack is cleared.
    pub entrance: (f32, f32, f32),
    pub steps: Vec<LeadStep>,
}

impl LeadRoute {
    /// `route` with the dungeon's authored `overrides` applied (skipped packs dropped, moved pull
    /// spots, waits, objects to use and doors to await taken).
    pub(crate) fn from_plan(route: &DungeonRoute, overrides: &[RouteOverride]) -> Self {
        let point = |p: playerbot::dungeon_route::Point| (p.x, p.y, p.z);
        Self {
            entrance: point(route.entrance),
            steps: playerbot::dungeon_route::plan(route, overrides)
                .into_iter()
                .map(|pull| LeadStep {
                    pack: pull.pack.id,
                    pull_spot: point(pull.pull_spot),
                    wait_ms: pull.wait_ms,
                    spawns: pull.pack.spawns.clone(),
                    boss: pull.pack.boss.clone(),
                    patrol: pull.pack.patrol,
                    use_objects: pull.use_objects,
                    await_doors: pull.await_doors,
                })
                .collect(),
        }
    }

    /// The route of instance map `map_id`, when it has one, with the dungeon's authored
    /// overrides applied (design §16 D28).
    pub(crate) fn for_map(map_id: u32) -> Option<Self> {
        playerbot::dungeon_route::route_for_map(map_id).map(|route| {
            Self::from_plan(route, playerbot::dungeon_route::overrides_for_map(map_id))
        })
    }
}

/// Who drives the group through the dungeon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum LeadMode {
    /// Not decided yet: nobody has been asked.
    #[default]
    Unasked,
    /// The bot tank asked "Want me to lead?" and waits for the answer.
    Offered,
    /// A human drives (said no, said `stop leading`, or tanks): the bots follow and assist.
    HumanDrives,
    /// The bot tank leads.
    Leading,
    /// The route is cleared: the lead is over, the bots follow again.
    Finished,
}

/// One group's lead-loop state.
#[derive(Debug, Default)]
pub(super) struct LeadState {
    pub mode: LeadMode,
    /// Somebody said `wait`: hold where the leader stood, pull nothing.
    held: bool,
    /// Where the leader holds while `held` or waiting for a straggler — fixed when the hold
    /// began, so the standing order does not move every tick.
    hold_at: Option<(f32, f32, f32)>,
    /// The route packs found dead.
    cleared: BTreeSet<u32>,
    /// The pack the leader works on, and when it reached its pull spot (ms).
    arrived: Option<(u32, u64)>,
    /// `go` was said at this pack: skip its authored wait.
    skip_wait: Option<u32>,
    /// When each route object (by `gameobject.guid`) was last used (ms).
    used: HashMap<u32, u64>,
    /// Every live creature of the route's packs, and whether its pack patrols — read once, so a
    /// mob wandering about its own spot is told apart from a patrol.
    route_units: HashMap<u64, bool>,
    /// The group was fighting on the last plan.
    fighting: bool,
    /// The loot window after the last fight ends at this map time (ms).
    loot_until: Option<u64>,
    /// Somebody was dead or away on the last plan.
    someone_down: bool,
    /// The rebuff window after everyone came back ends at this map time (ms).
    rebuff_until: Option<u64>,
    /// Every member seen in the instance during the run — one who leaves (a ghost released out)
    /// is waited for until it is back.
    seen: BTreeSet<u64>,
    /// Since when (ms) each dead bot has lain dead out of combat — its rez wait.
    dead_since: HashMap<u64, u64>,
    /// Each member's name, read while it was on this map: a member out of the instance (a ghost
    /// on the continent) has no name the map can read, and the leader still names who it waits for.
    names: HashMap<u64, String>,
    /// Since when (ms) each member seen in the instance has been out of it.
    away_since: HashMap<u64, u64>,
    /// The members out past [`AWAY_GIVEUP_MS`] the leader has gone on without.
    gone_on_without: BTreeSet<u64>,
    /// Since when (ms) a member has been in combat with no fight on the group's list.
    combat_linger_since: Option<u64>,
    /// The wait reason last spoken about (narration fires on a change).
    spoken: Option<LeadWait>,
    /// When each wait was last said ([`WaitKey`], map ms): the same wait is not said again within
    /// [`WAIT_REPEAT_MS`], however often the leader flips between it and walking.
    said_at: Vec<(WaitKey, u64)>,
    /// The members the tank has said it waits for to arrive, before the offer.
    arrival_said: BTreeSet<u64>,
    /// The bot leading the run. It stays the group's one master while it is out of the instance (a
    /// ghost released out, running back in), when the roster of those here no longer names it.
    pub(super) leader: Option<u64>,
    /// The words heard since the last plan, in order: `(speaker, word)`.
    pending: Vec<(u64, LeadCommand)>,
}

/// What the lead loop wants done this tick, beyond the [`Directives`] it pushed.
#[derive(Debug, Default)]
pub(super) struct LeadPlan {
    /// The leading tank and its order.
    pub order: Option<(u64, LeadOrder)>,
    /// The dead bots' orders.
    pub deaths: Vec<(u64, DeathOrder)>,
    /// The group gathers behind the leader (out of combat, outside the loot window).
    pub hold_behind: bool,
    /// The way the group's line behind the leader faces (radians): from the leader's spot toward
    /// the pack it heads for, so the line stands on the side away from that pack. `None` with no
    /// pack ahead (a regroup at the entrance or the last cleared pack): the leader's own facing.
    pub facing: Option<f32>,
}

impl LeadPlan {
    /// No order for the tank and nobody held behind it — a fight, the loot window, a dead tank —
    /// only the dead bots' orders.
    fn idle(deaths: Vec<(u64, DeathOrder)>) -> Self {
        Self {
            order: None,
            deaths,
            hold_behind: false,
            facing: None,
        }
    }
}

impl LeadState {
    /// Whether the bot tank leads the group's pulls now.
    pub(crate) fn leading(&self) -> bool {
        self.mode == LeadMode::Leading
    }

    /// Whether the group's "Want me to lead?" is waiting for an answer.
    pub(crate) fn offered(&self) -> bool {
        self.mode == LeadMode::Offered
    }

    /// Queue a word for the next plan.
    pub(crate) fn hear(&mut self, speaker: u64, word: LeadCommand) {
        self.pending.push((speaker, word));
    }
}

/// The group's main tank, when it is a bot.
fn bot_main_tank(fight: &Fight<'_>) -> Option<u64> {
    fight
        .roster
        .members
        .iter()
        .find(|m| m.is_bot && m.slot == Some(RaidSlot::MainTank))
        .map(|m| m.guid)
}

/// Whether a human member tanks (a human leads the tanks list — see `super::tanks`).
fn human_tank(fight: &Fight<'_>) -> bool {
    fight.tanks.iter().any(|t| {
        fight
            .roster
            .members
            .iter()
            .any(|m| m.guid == *t && !m.is_bot)
    })
}

/// A call in `voice`'s name.
fn say(out: &mut Directives, voice: u64, line: &str, critical: bool) {
    out.calls.push(Call {
        voice,
        line: line.to_owned(),
        critical,
    });
}

/// Ask, and apply the words heard (design §16 D27). Called every plan on a map with a route.
pub(super) fn decide(fight: &Fight<'_>, lead: &mut LeadState, out: &mut Directives) {
    let tank = bot_main_tank(fight);
    let humans = fight.roster.members.iter().any(|m| !m.is_bot);
    let human_tanks = human_tank(fight);
    let before = lead.mode;
    // Asked once the whole group has zoned in: a human still outside would otherwise make it
    // look bot-only (led unasked), and a human tank still outside would be missed.
    // Until then the bot tank says who it is waiting for, once per member: a groupmate still on
    // its way in (a flight, the walk from the next zone) otherwise reads as the group standing at
    // the entrance for no reason (live R13: a minute and a half with nothing said).
    if lead.mode == LeadMode::Unasked
        && let Some(tank) = tank
    {
        for &away in &fight.roster.absent {
            if lead.arrival_said.insert(away) {
                let name = member_name(fight.view, lead, away);
                let line = if name.is_empty() {
                    "Waiting for the rest of the group to arrive.".to_owned()
                } else {
                    format!("Waiting for {name} to arrive.")
                };
                say(out, tank, &line, false);
            }
        }
    }
    if lead.mode == LeadMode::Unasked && fight.roster.absent.is_empty() {
        match tank {
            _ if human_tanks => lead.mode = LeadMode::HumanDrives,
            Some(tank) if humans && fight.cfg.lead_offer => {
                lead.mode = LeadMode::Offered;
                say(out, tank, "Want me to lead? Say yes or no.", true);
            }
            Some(_) if !humans => lead.mode = LeadMode::Leading,
            Some(_) => lead.mode = LeadMode::HumanDrives,
            None => {}
        }
    }
    for (_speaker, word) in std::mem::take(&mut lead.pending) {
        let Some(tank) = tank else {
            continue;
        };
        match word {
            LeadCommand::Lead | LeadCommand::Accept => {
                if word == LeadCommand::Accept && lead.mode != LeadMode::Offered {
                    continue;
                }
                if human_tanks {
                    say(out, tank, "You're tanking — you lead, I'll follow.", true);
                } else if lead.mode != LeadMode::Leading {
                    lead.mode = LeadMode::Leading;
                    lead.held = false;
                    lead.hold_at = None;
                    say(
                        out,
                        tank,
                        "I'll lead. Stay behind me — say wait to hold, stop leading to take over.",
                        true,
                    );
                }
            }
            LeadCommand::Decline | LeadCommand::StopLeading => {
                if word == LeadCommand::Decline && lead.mode != LeadMode::Offered {
                    continue;
                }
                if lead.mode != LeadMode::HumanDrives {
                    lead.mode = LeadMode::HumanDrives;
                    lead.held = false;
                    lead.hold_at = None;
                    say(out, tank, "OK — you lead, we'll follow.", true);
                }
            }
            LeadCommand::Wait => {
                if lead.leading() && !lead.held {
                    lead.held = true;
                    lead.hold_at = None;
                    say(out, tank, "Holding here. Say go when you're ready.", true);
                }
            }
            LeadCommand::Go => {
                if lead.leading() {
                    if lead.held {
                        lead.held = false;
                        lead.hold_at = None;
                        say(out, tank, "Moving on.", true);
                    }
                    lead.skip_wait = lead.arrived.map(|(pack, _)| pack);
                }
            }
        }
    }
    if lead.mode != before {
        tracing::info!(
            group = fight.roster.group_id,
            mode = ?lead.mode,
            "dungeon lead: who drives"
        );
    }
}

/// Whether every spawn of `step` is dead or gone (a corpse decayed away, a pool member that never
/// spawned): the pack is cleared.
fn pack_cleared(view: &dyn TacticsView, step: &LeadStep) -> bool {
    step.spawns
        .iter()
        .all(|&spawn| view.spawn_unit(spawn).is_none_or(|unit| !view.alive(unit)))
}

/// The pack's living members nobody is fighting yet, nearest to `at` first.
fn pullable_members(view: &dyn TacticsView, step: &LeadStep, tank: u64) -> Vec<u64> {
    let at = view.position(tank).unwrap_or((0.0, 0.0, 0.0));
    let mut mobs: Vec<(u32, u64)> = step
        .spawns
        .iter()
        .filter_map(|&spawn| view.spawn_unit(spawn))
        .filter(|&mob| view.alive(mob) && !view.in_combat(mob) && view.attackable_by(tank, mob))
        .map(|mob| {
            let d = view.position(mob).map_or(f32::MAX, |p| distance(p, at));
            (playerbot::num::trunc_f32_u32(d * 10.0), mob)
        })
        .collect();
    mobs.sort_unstable();
    mobs.into_iter().map(|(_, mob)| mob).collect()
}

/// The dead bots' orders (design §16 D27): with a groupmate up who can resurrect, wait for the rez
/// — for `lead_rez_wait_ms` after the fight — else release and run back in.
fn death_orders(fight: &Fight<'_>, lead: &mut LeadState) -> Vec<(u64, DeathOrder)> {
    let (view, now) = (fight.view, fight.now);
    let members = &fight.roster.members;
    let fighting = !fight.engaged.is_empty();
    lead.dead_since
        .retain(|guid, _| members.iter().any(|m| m.guid == *guid) && !view.alive(*guid));
    members
        .iter()
        .filter(|m| m.is_bot && !view.alive(m.guid))
        .map(|dead| {
            let rezzer = members.iter().any(|m| {
                m.guid != dead.guid
                    && view.alive(m.guid)
                    && REZ_CLASSES.contains(&view.class(m.guid))
            });
            let waited = if fighting {
                0
            } else {
                now.saturating_sub(*lead.dead_since.entry(dead.guid).or_insert(now))
            };
            let order = if rezzer && waited < fight.cfg.lead_rez_wait_ms {
                DeathOrder::WaitForRez
            } else {
                DeathOrder::Release
            };
            (dead.guid, order)
        })
        .collect()
}

/// Why the group is not ready to pull, at the leader's pull spot: the first member who trails,
/// is below the pull health, a healer below the pull mana, or sits eating or drinking.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/ReadyCheckAction.cpp
/// (`HealthChecker` / `ManaChecker` / `DistanceChecker`).
fn not_ready(fight: &Fight<'_>, tank: u64) -> Option<LeadWait> {
    let (view, cfg) = (fight.view, fight.cfg);
    let at = view.position(tank)?;
    for m in &fight.roster.members {
        let near = view
            .position(m.guid)
            .is_some_and(|p| distance(p, at) <= cfg.pull_regroup_range);
        if !near {
            return Some(LeadWait::Straggler(m.guid));
        }
        if health_pct(view, m.guid) < fight.bands.almost_full_health_pct {
            return Some(LeadWait::Health(m.guid));
        }
        if matches!(m.slot, Some(RaidSlot::Healer(_)))
            && view.mana_pct(m.guid) < cfg.pull_min_healer_mana_pct
        {
            return Some(LeadWait::Mana(m.guid));
        }
        if view.sitting(m.guid) {
            return Some(LeadWait::Seated(m.guid));
        }
        // Not upstream's: its ready check has no sickness checker. A member back from the spirit
        // healer fights at a quarter of its health, damage and healing — live (R10 dl3) the tank
        // pulled with 343 of its 913 health and the pack killed it, then the group. Its health
        // reads full, so the health checker above never holds it.
        // Only the tank's and the healer's sickness holds the pull: a sick tank cannot hold the
        // pack and a sick healer cannot keep it up (R10). A sick damage dealer fights on at a
        // quarter of itself and recovers on the way — waiting out up to ten minutes of it at the
        // entrance (live R13: "Waiting out Oriando's resurrection sickness.") is a stop no group
        // would make.
        if (fight.tanks.contains(&m.guid) || matches!(m.slot, Some(RaidSlot::Healer(_))))
            && view.has_aura(m.guid, playerbot::world::wild::RESURRECTION_SICKNESS.0)
        {
            return Some(LeadWait::Sick(m.guid));
        }
        // Not upstream's either: its ready check has no durability checker (its grouped bots go to
        // repair through the travel target's "should repair" instead, which a dungeon run never
        // reaches). A member on broken gear fights without that item's armour, stats or weapon
        // damage — live (R11) a tank with nine of fifteen items at zero hit for nothing, built no
        // rage, held nothing, and every pull wiped. Like low health, it holds the pull; unlike low
        // health it does not mend itself, so the leader says so for the human to act on.
        if view.gear_broken(m.guid) {
            return Some(LeadWait::BrokenGear(m.guid));
        }
    }
    None
}

/// The line the leader says when it starts waiting for `wait`, in words a new player follows (D12:
/// on a change, throttled as a tactical call), or `None` for a wait that is no standing: walking to
/// the spot, the pull going out, a `wait` the leader already answered.
fn wait_line(view: &dyn TacticsView, lead: &LeadState, wait: LeadWait) -> Option<String> {
    let name = |unit: u64| member_name(view, lead, unit);
    match wait {
        LeadWait::Straggler(unit) => Some(format!("Waiting for {} to catch up.", name(unit))),
        LeadWait::Dead(unit) => Some(format!(
            "Waiting for {} to be resurrected or run back.",
            name(unit)
        )),
        LeadWait::Away(unit) => Some(format!("Waiting for {} to come back in.", name(unit))),
        LeadWait::Health(unit) => Some(format!(
            "Waiting for {} to heal up ({}% health).",
            name(unit),
            health_pct(view, unit)
        )),
        LeadWait::Mana(unit) => Some(format!(
            "Waiting for {}'s mana ({}%).",
            name(unit),
            view.mana_pct(unit)
        )),
        LeadWait::Seated(unit) => Some(format!(
            "Waiting for {} to finish eating and drinking.",
            name(unit)
        )),
        LeadWait::Sick(unit) => Some(format!(
            "Waiting out {}'s resurrection sickness.",
            name(unit)
        )),
        LeadWait::BrokenGear(unit) => Some(format!(
            "{}'s gear is broken - I won't pull until it is repaired.",
            name(unit)
        )),
        LeadWait::Door(_) => Some("Waiting for the door to open.".to_owned()),
        LeadWait::UseObject(object) => {
            let what = view.name(object);
            Some(if what.is_empty() {
                "Opening the way on.".to_owned()
            } else {
                format!("Using the {what}.")
            })
        }
        LeadWait::Patrol(unit) => {
            Some(format!("Patrol — waiting for {} to pass.", view.name(unit)))
        }
        LeadWait::Rebuff { .. } => Some("Rebuff before we go on.".to_owned()),
        LeadWait::Loot { .. } => Some("Loot up, then we move on.".to_owned()),
        LeadWait::RouteWait { .. } => {
            Some("Holding here a moment before the next pull.".to_owned())
        }
        LeadWait::ReadyCheck => Some("Ready check — waiting for everyone to answer.".to_owned()),
        LeadWait::Sap => Some("Waiting for the sap before I pull.".to_owned()),
        LeadWait::Done => Some("That's the route cleared — you lead from here.".to_owned()),
        LeadWait::Walking | LeadWait::Held | LeadWait::Pulling => None,
    }
}

/// `member`'s name: read off the map while it is here, else the one it had when it was.
fn member_name(view: &dyn TacticsView, lead: &LeadState, member: u64) -> String {
    let here = view.name(member);
    if here.is_empty() {
        lead.names.get(&member).cloned().unwrap_or_default()
    } else {
        here
    }
}

/// Bring the run's bookkeeping up to date: who has been in the instance, the dead bots' orders,
/// the packs found dead, a wipe's fresh ready check, and whether anyone is down (dead or out).
fn take_stock(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    route: &LeadRoute,
) -> Vec<(u64, DeathOrder)> {
    let view = fight.view;
    let lead = &mut state.lead;
    lead.seen
        .extend(fight.roster.members.iter().map(|m| m.guid));
    for member in &fight.roster.members {
        let name = view.name(member.guid);
        if !name.is_empty() {
            lead.names.insert(member.guid, name);
        }
    }
    let deaths = death_orders(fight, lead);
    let absent = &fight.roster.absent;
    lead.away_since.retain(|guid, _| absent.contains(guid));
    lead.gone_on_without.retain(|guid| absent.contains(guid));
    for &guid in absent {
        if lead.seen.contains(&guid) {
            lead.away_since.entry(guid).or_insert(fight.now);
        }
    }

    if lead.route_units.is_empty() {
        lead.route_units = route
            .steps
            .iter()
            .flat_map(|step| {
                step.spawns
                    .iter()
                    .filter_map(|&spawn| view.spawn_unit(spawn))
                    .map(move |unit| (unit, step.patrol))
            })
            .collect();
    }
    // Packs found dead are cleared, whoever killed them.
    for step in &route.steps {
        if !lead.cleared.contains(&step.pack) && pack_cleared(view, step) {
            lead.cleared.insert(step.pack);
            tracing::debug!(pack = step.pack, "dungeon lead: pack cleared");
        }
    }

    // A wipe: nobody standing. The next pull needs a fresh ready check.
    if fight.roster.members.iter().all(|m| !view.alive(m.guid)) {
        state.ready_done = false;
        state.ready_asked_ms = None;
    }
    let lead = &mut state.lead;
    // Somebody dead or out of the instance: once they are all back, the group rebuffs.
    if fight.roster.members.iter().any(|m| !view.alive(m.guid))
        || fight
            .roster
            .absent
            .iter()
            .any(|g| lead.seen.contains(g) && !lead.gone_on_without.contains(g))
    {
        lead.someone_down = true;
    }

    deaths
}

/// One plan of the lead loop for a group the bot tank leads (`lead.leading()`): the tank's order,
/// the dead bots' orders and, when the group is ready at the next pack, the pull.
pub(super) fn step(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    answers: &mut BTreeMap<u64, bool>,
    route: &LeadRoute,
    out: &mut Directives,
) -> LeadPlan {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    let deaths = take_stock(fight, state, route);
    let Some(tank) = bot_main_tank(fight) else {
        return LeadPlan::idle(deaths);
    };
    let lead = &mut state.lead;
    lead.leader = Some(tank);

    // In a fight the bots fight; the loot window opens as it ends.
    if !fight.engaged.is_empty() {
        lead.fighting = true;
        lead.hold_at = None;
        lead.combat_linger_since = None;
        return LeadPlan::idle(deaths);
    }
    // A fight the tank came out of alive leaves loot; a wipe leaves only the run back.
    if std::mem::take(&mut lead.fighting) && view.alive(tank) {
        lead.loot_until = Some(now + cfg.lead_loot_ms);
    }
    if !view.alive(tank) {
        return LeadPlan::idle(deaths);
    }
    let Some(tank_at) = view.position(tank) else {
        return LeadPlan::default();
    };

    let next = route.steps.iter().find(|s| !lead.cleared.contains(&s.pack));
    let last_cleared = route
        .steps
        .iter()
        .rev()
        .find(|s| lead.cleared.contains(&s.pack));
    let regroup = last_cleared.map_or(route.entrance, |s| s.pull_spot);

    let down = who_is_down(fight, lead, out);
    if down.is_none() && std::mem::take(&mut lead.someone_down) {
        lead.rebuff_until = Some(now + cfg.lead_rebuff_ms);
    }
    let in_loot = lead.loot_until.is_some_and(|until| now < until);
    let in_rebuff = lead.rebuff_until.is_some_and(|until| now < until);

    let (at, pack, wait) = if lead.held {
        let at = *lead.hold_at.get_or_insert(tank_at);
        (at, next.map_or(0, |s| s.pack), LeadWait::Held)
    } else if let Some(down) = down {
        lead.someone_down = true;
        lead.arrived = None;
        (regroup, next.map_or(0, |s| s.pack), down)
    } else if in_loot {
        // Everyone loots: no order holds anybody still.
        let wait = LeadWait::Loot {
            until_ms: lead.loot_until.unwrap_or(now),
        };
        speak_wait(fight, lead, wait, out);
        return LeadPlan::idle(deaths);
    } else if in_rebuff {
        let until_ms = lead.rebuff_until.unwrap_or(now);
        (
            regroup,
            next.map_or(0, |s| s.pack),
            LeadWait::Rebuff { until_ms },
        )
    } else if let Some(next) = next {
        advance(fight, state, answers, tank, tank_at, next, out)
    } else {
        lead.mode = LeadMode::Finished;
        tracing::info!(group = fight.roster.group_id, "dungeon lead: route cleared");
        speak_wait(fight, lead, LeadWait::Done, out);
        return LeadPlan::idle(deaths);
    };
    let lead = &mut state.lead;
    if !matches!(wait, LeadWait::Held | LeadWait::Straggler(_)) {
        lead.hold_at = None;
    }
    speak_wait(fight, lead, wait, out);
    let facing = route
        .steps
        .iter()
        .find(|s| s.pack == pack)
        .and_then(|step| facing_toward(view, at, step));
    LeadPlan {
        order: Some((
            tank,
            LeadOrder {
                at,
                pack,
                waiting: wait,
            },
        )),
        deaths,
        hold_behind: true,
        facing,
    }
}

/// The bearing (radians) from `from` toward the living members of `step` — the pack ahead — or
/// `None` when none of them is on the map or `from` stands on top of them.
fn facing_toward(view: &dyn TacticsView, from: (f32, f32, f32), step: &LeadStep) -> Option<f32> {
    let mobs: Vec<(f32, f32, f32)> = step
        .spawns
        .iter()
        .filter_map(|&spawn| view.spawn_unit(spawn))
        .filter(|&mob| view.alive(mob))
        .filter_map(|mob| view.position(mob))
        .collect();
    if mobs.is_empty() {
        return None;
    }
    let n = playerbot::num::f32_from_u32(u32::try_from(mobs.len()).ok()?);
    let (sx, sy) = mobs.iter().fold((0.0, 0.0), |(x, y), p| (x + p.0, y + p.1));
    let (dx, dy) = (sx / n - from.0, sy / n - from.1);
    (dx.hypot(dy) > 1.0).then(|| dy.atan2(dx))
}

/// Toward the next pack: walk to its pull spot (stopping for stragglers), and there wait until the
/// group is ready, the authored wait is up and the ready check has passed — then pull it.
fn advance(
    fight: &Fight<'_>,
    state: &mut GroupTactics,
    answers: &mut BTreeMap<u64, bool>,
    tank: u64,
    tank_at: (f32, f32, f32),
    next: &LeadStep,
    out: &mut Directives,
) -> ((f32, f32, f32), u32, LeadWait) {
    let (view, cfg, now) = (fight.view, fight.cfg, fight.now);
    if let Some(gate) = clear_the_way(fight, &mut state.lead, tank, tank_at, next, out) {
        return gate;
    }
    let lead = &mut state.lead;
    let spot = next.pull_spot;
    if lead.arrived.is_some_and(|(pack, _)| pack != next.pack) {
        lead.arrived = None;
    }
    if distance(tank_at, spot) > ARRIVE_RANGE {
        // On the way: nobody falls more than `lead_max_spread` behind.
        let straggler = fight.roster.members.iter().find(|m| {
            view.position(m.guid)
                .is_none_or(|p| distance(p, tank_at) > cfg.lead_max_spread)
        });
        if let Some(m) = straggler {
            let at = *lead.hold_at.get_or_insert(tank_at);
            return (at, next.pack, LeadWait::Straggler(m.guid));
        }
        return (spot, next.pack, LeadWait::Walking);
    }
    let arrived_ms = lead.arrived.get_or_insert((next.pack, now)).1;
    if let Some(wait) = not_ready(fight, tank) {
        return (spot, next.pack, wait);
    }
    let until_ms = arrived_ms + u64::from(next.wait_ms);
    if now < until_ms && lead.skip_wait != Some(next.pack) {
        return (spot, next.pack, LeadWait::RouteWait { until_ms });
    }
    let members = pullable_members(view, next, tank);
    if now.saturating_sub(arrived_ms) < PATROL_WAIT_MAX_MS
        && let Some(patrol) = patrol_in_the_way(fight, &state.lead, next, tank, &members)
    {
        return (spot, next.pack, LeadWait::Patrol(patrol));
    }
    // Only a group's leader can start a ready check: when the leading tank is it, the pull waits
    // for one (D12); under a human leader the readiness checks above are the whole of it — the
    // human said yes to the lead, and says `wait` to hold it.
    if fight.roster.leader == tank && !super::ready_check(fight, state, answers, out) {
        return (spot, next.pack, LeadWait::ReadyCheck);
    }
    if state
        .last_pull_ms
        .is_some_and(|at| now.saturating_sub(at) < cfg.pull_retry_ms)
    {
        return (spot, next.pack, LeadWait::Pulling);
    }
    // A member still in combat — with a mob the fight list no longer counts (one walking home, a
    // straggler of the last pack out of sight) — is still fighting: the next pull would chain onto
    // it (live, R10 dl3: the tank's combat flag stood six seconds after the last kill and the next
    // pull went out). upstream's pull: `!bot->IsInCombat()`.
    if fight.roster.members.iter().any(|m| view.in_combat(m.guid)) {
        let since = *state.lead.combat_linger_since.get_or_insert(now);
        if now.saturating_sub(since) < COMBAT_LINGER_MAX_MS {
            return (spot, next.pack, LeadWait::Pulling);
        }
    } else {
        state.lead.combat_linger_since = None;
    }
    let Some(&target) = members.first() else {
        // Living members, all already fighting someone else: the fight is coming to us.
        return (spot, next.pack, LeadWait::Pulling);
    };
    let pullable = |mob: u64| {
        view.alive(mob)
            && view.is_creature(mob)
            && !view.in_combat(mob)
            && view.attackable_by(tank, mob)
    };
    if super::pre_pull_sap(fight, state, tank, target, &pullable, out) {
        return (spot, next.pack, LeadWait::Sap);
    }
    tracing::info!(
        group = fight.roster.group_id,
        pack = next.pack,
        tank,
        target,
        "dungeon lead: pulling the next pack"
    );
    state.last_pull_ms = Some(now);
    out.pulls.push((tank, target));
    let line = next.boss.as_deref().map_or_else(
        || format!("Pulling {}.", view.name(target)),
        |boss| format!("Pulling {boss}."),
    );
    fight.call(out, line, false);
    (spot, next.pack, LeadWait::Pulling)
}

/// A route step's way in (design §16 D28), before the leader goes to the pull spot: every object
/// of `next.use_objects` used in order — walked up to, used once the group is ready (a door opens
/// onto the next room, the cannon brings the guards), used again when a door stays shut — then
/// every door of `next.await_doors` open. `None` once the way is clear. An object or door not on
/// the map does not hold the run.
fn clear_the_way(
    fight: &Fight<'_>,
    lead: &mut LeadState,
    tank: u64,
    tank_at: (f32, f32, f32),
    next: &LeadStep,
    out: &mut Directives,
) -> Option<((f32, f32, f32), u32, LeadWait)> {
    let (view, now) = (fight.view, fight.now);
    for &spawn in &next.use_objects {
        let Some(go) = view.spawn_object(spawn) else {
            continue;
        };
        let Some((state, at)) = view.object_state(go) else {
            continue;
        };
        let awaited = next.await_doors.contains(&spawn);
        let used_at = lead.used.get(&spawn).copied();
        // Done: a door we wait on stands open (whoever opened it); anything else, once used.
        if (awaited && state != GO_STATE_READY) || (!awaited && used_at.is_some()) {
            continue;
        }
        if distance(tank_at, at) > USE_RANGE {
            if let Some(m) = fight.roster.members.iter().find(|m| {
                view.position(m.guid)
                    .is_none_or(|p| distance(p, tank_at) > fight.cfg.lead_max_spread)
            }) {
                let hold = *lead.hold_at.get_or_insert(tank_at);
                return Some((hold, next.pack, LeadWait::Straggler(m.guid)));
            }
            return Some((at, next.pack, LeadWait::UseObject(go)));
        }
        if let Some(wait) = not_ready(fight, tank) {
            return Some((at, next.pack, wait));
        }
        if used_at.is_none_or(|t| now.saturating_sub(t) >= USE_RETRY_MS) {
            lead.used.insert(spawn, now);
            out.uses.push((tank, go));
            tracing::info!(
                group = fight.roster.group_id,
                pack = next.pack,
                object = spawn,
                "dungeon lead: using the way ahead"
            );
        }
        return Some((at, next.pack, LeadWait::UseObject(go)));
    }
    for &spawn in &next.await_doors {
        let Some(go) = view.spawn_object(spawn) else {
            continue;
        };
        if view
            .object_state(go)
            .is_some_and(|(state, _)| state == GO_STATE_READY)
        {
            let hold = *lead.hold_at.get_or_insert(tank_at);
            return Some((hold, next.pack, LeadWait::Door(go)));
        }
    }
    None
}

/// A critter (`creature_template.creaturetype` 8): a rat or a cow never joins a fight, so walking
/// past a pull it is no patrol — live, the Deadmines' rats held pull after pull.
/// upstream: `Creature::IsCritter` (`CreatureType == CREATURE_TYPE_CRITTER`).
const CREATURE_TYPE_CRITTER: u8 = 8;

/// What keeps the pull from going out now: a patrol not of this pack — a non-critter, out of combat, walking,
/// and either of a patrolling route pack or of no route pack at all (a scripted one, such as the
/// Deadmines' post-boss waves, which no route lists; a static pack's mob wandering about its own
/// spot is no patrol) — within [`PATROL_DANGER`] of the target or the tank, which the pull would
/// drag in; or, for a patrolling pack, its nearest member not yet back within [`PATROL_COME`] of
/// the tank.
fn patrol_in_the_way(
    fight: &Fight<'_>,
    lead: &LeadState,
    next: &LeadStep,
    tank: u64,
    members: &[u64],
) -> Option<u64> {
    let view = fight.view;
    let own: BTreeSet<u64> = next
        .spawns
        .iter()
        .filter_map(|&spawn| view.spawn_unit(spawn))
        .collect();
    let tank_at = view.position(tank)?;
    let target_at = members
        .first()
        .and_then(|&mob| view.position(mob))
        .unwrap_or(tank_at);
    let passing = view
        .hostiles_near(tank, PATROL_DANGER + distance(tank_at, target_at))
        .into_iter()
        .filter(|&unit| {
            !own.contains(&unit)
                && view.alive(unit)
                && view.is_creature(unit)
                && view.creature_type(unit) != CREATURE_TYPE_CRITTER
                && !view.in_combat(unit)
                && view.moving(unit)
                && lead.route_units.get(&unit).copied().unwrap_or(true)
        })
        .find(|&unit| {
            view.position(unit).is_some_and(|p| {
                distance(p, target_at) <= PATROL_DANGER || distance(p, tank_at) <= PATROL_DANGER
            })
        });
    if passing.is_some() {
        return passing;
    }
    let &nearest = members.first()?;
    (next.patrol
        && view
            .position(nearest)
            .is_none_or(|p| distance(p, tank_at) > PATROL_COME))
    .then_some(nearest)
}

/// Who the leader waits for: the first member dead here, else the first one seen in the instance
/// and now out of it — unless that one has been out past [`AWAY_GIVEUP_MS`], when the leader says
/// it goes on without it (once) and waits for nobody.
fn who_is_down(fight: &Fight<'_>, lead: &mut LeadState, out: &mut Directives) -> Option<LeadWait> {
    let (view, now) = (fight.view, fight.now);
    let down = fight
        .roster
        .members
        .iter()
        .find(|m| !view.alive(m.guid))
        .map(|m| LeadWait::Dead(m.guid))
        .or_else(|| {
            fight
                .roster
                .absent
                .iter()
                .find(|g| lead.seen.contains(g) && !lead.gone_on_without.contains(g))
                .map(|&g| LeadWait::Away(g))
        });
    match down {
        Some(LeadWait::Away(member))
            if lead
                .away_since
                .get(&member)
                .is_some_and(|&since| now.saturating_sub(since) >= AWAY_GIVEUP_MS) =>
        {
            lead.gone_on_without.insert(member);
            let line = format!(
                "Going on without {} — catch us up.",
                member_name(view, lead, member)
            );
            fight.call(out, line, false);
            tracing::info!(
                group = fight.roster.group_id,
                member,
                "dungeon lead: gone on without a member out too long"
            );
            None
        }
        other => other,
    }
}

/// A wait's identity for narration: its kind and the member or object it names. A health or mana
/// wait on the same member is the same wait however its percentage moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaitKey(core::mem::Discriminant<LeadWait>, u64);

impl WaitKey {
    fn of(wait: LeadWait) -> Self {
        let unit = match wait {
            LeadWait::Straggler(u)
            | LeadWait::Dead(u)
            | LeadWait::Away(u)
            | LeadWait::Health(u)
            | LeadWait::Mana(u)
            | LeadWait::Seated(u)
            | LeadWait::Sick(u)
            | LeadWait::BrokenGear(u)
            | LeadWait::UseObject(u)
            | LeadWait::Door(u)
            | LeadWait::Patrol(u) => u,
            LeadWait::Walking
            | LeadWait::Rebuff { .. }
            | LeadWait::Loot { .. }
            | LeadWait::RouteWait { .. }
            | LeadWait::ReadyCheck
            | LeadWait::Sap
            | LeadWait::Held
            | LeadWait::Pulling
            | LeadWait::Done => 0,
        };
        Self(std::mem::discriminant(&wait), unit)
    }
}

/// The same wait is said again only after this long (map ms), so a leader flipping between it and
/// walking (a straggler catching up and falling behind) does not repeat itself.
const WAIT_REPEAT_MS: u64 = 30_000;

/// Say the line for a new wait reason: once when the wait starts, again only when it changes (a
/// new reason, or the same reason on another member), and never the same wait twice within
/// [`WAIT_REPEAT_MS`].
fn speak_wait(fight: &Fight<'_>, lead: &mut LeadState, wait: LeadWait, out: &mut Directives) {
    let key = WaitKey::of(wait);
    if lead.spoken.is_some_and(|said| WaitKey::of(said) == key) {
        return;
    }
    lead.spoken = Some(wait);
    let Some(line) = wait_line(fight.view, lead, wait) else {
        return;
    };
    let now = fight.now;
    if lead
        .said_at
        .iter()
        .any(|&(said, at)| said == key && now.saturating_sub(at) < WAIT_REPEAT_MS)
    {
        return;
    }
    lead.said_at
        .retain(|&(said, at)| said != key && now.saturating_sub(at) < WAIT_REPEAT_MS);
    lead.said_at.push((key, now));
    fight.call(out, line, false);
}

#[cfg(test)]
mod tests {
    use playerbot::bot::coordination::{CoordinatorOrders, DeathOrder, HoldBehind, LeadWait};
    use playerbot::commands::LeadCommand;
    use playerbot::config::toml::Dungeon;
    use playerbot::dungeon_route::{Point, RouteOverride};
    use playerbot_world::RaidSlot;

    use super::super::tests::{BANDS, DPS, FakeView, HEALER, HUMAN, TANK, bot, human, party};
    use super::super::{Directives, DungeonTactics, Roster};
    use super::LeadRoute;

    /// Three packs along +x: pack 1 (one mob) pulled from x=20, pack 2 (two mobs) from x=60,
    /// pack 3 (the boss) from x=100.
    const ROUTE: &str = r#"
        map_id = 36
        name = "The Deadmines"
        entrance = { x = 0.0, y = 0.0, z = 0.0 }

        [[pack]]
        id = 1
        center = { x = 30.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 20.0, y = 0.0, z = 0.0 }
        spawns = [ 501 ]

        [[pack]]
        id = 2
        center = { x = 70.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 60.0, y = 0.0, z = 0.0 }
        spawns = [ 502, 503 ]

        [[pack]]
        id = 3
        center = { x = 110.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 100.0, y = 0.0, z = 0.0 }
        spawns = [ 504 ]
        boss = "Rhahk'Zor"
    "#;

    /// The live creature of each route spawn, and where it stands on the line.
    const MOBS: [(u32, u64, f32); 4] = [
        (501, 1001, 30.0),
        (502, 1002, 70.0),
        (503, 1003, 72.0),
        (504, 1004, 110.0),
    ];

    /// The map clock starts well past every throttle window (pull retry, narration, rez wait).
    const T0: u64 = 10_000_000;

    struct Run {
        tactics: DungeonTactics,
        view: FakeView,
        roster: Roster,
        cfg: Dungeon,
    }

    impl Run {
        /// The party (human leader, bot tank, priest healer, DPS) zoned into a dungeon with
        /// `overrides` applied to its route; the packs stand idle at their spots.
        fn new(overrides: &[RouteOverride]) -> Self {
            Self::on(ROUTE, overrides)
        }

        /// [`Self::new`] on route file `src`.
        fn on(src: &str, overrides: &[RouteOverride]) -> Self {
            let route = playerbot::dungeon_route::parse(src).expect("the test route parses");
            let mut tactics = DungeonTactics::default();
            tactics.set_route(Some(LeadRoute::from_plan(&route, overrides)));
            let mut view = FakeView {
                now: T0,
                ..FakeView::default()
            };
            for (spawn, mob, x) in MOBS {
                view.spawn_units.insert(spawn, mob);
                view.positions.insert(mob, (x, 0.0, 0.0));
                view.out_of_combat.insert(mob);
            }
            view.classes.insert(HEALER, 5);
            // The group stands out of combat until a test puts a fight on it.
            view.out_of_combat.extend([HUMAN, TANK, HEALER, DPS]);
            Self {
                tactics,
                view,
                roster: party(),
                cfg: Dungeon::default(),
            }
        }

        fn plan(&mut self) -> Directives {
            self.tactics
                .plan(&self.view, &self.roster, &self.cfg, BANDS)
        }

        /// Advance the clock and plan.
        fn tick(&mut self, ms: u64) -> Directives {
            self.view.now += ms;
            self.plan()
        }

        fn say(&mut self, word: LeadCommand) {
            self.tactics
                .hear_lead_word(self.roster.group_id, HUMAN, word);
        }

        /// The offer is made and accepted.
        fn led(overrides: &[RouteOverride]) -> Self {
            let mut run = Self::new(overrides);
            run.plan();
            run.say(LeadCommand::Accept);
            run.plan();
            run
        }

        /// Everyone stands at `x` on the line.
        fn group_at(&mut self, x: f32) {
            for m in [HUMAN, TANK, HEALER, DPS] {
                self.view.positions.insert(m, (x, 0.0, 0.0));
            }
        }

        /// `mob` is fighting the tank.
        fn engage(&mut self, mob: u64) {
            self.view.out_of_combat.remove(&mob);
            self.view.fight(mob, TANK, vec![(TANK, 100.0)]);
        }

        /// `mob` dies.
        fn kill(&mut self, mob: u64) {
            self.view.dead.insert(mob);
            for attackers in self.view.attackers.values_mut() {
                attackers.retain(|&a| a != mob);
            }
        }

        /// Pull and kill the pack the tank is at (`mobs`), then let the loot window pass.
        fn clear(&mut self, mobs: &[u64]) {
            for &mob in mobs {
                self.engage(mob);
            }
            self.tick(1_000);
            for &mob in mobs {
                self.kill(mob);
            }
            self.tick(1_000);
            self.tick(self.cfg.lead_loot_ms);
        }
    }

    fn orders_of(d: &Directives, guid: u64) -> CoordinatorOrders {
        d.orders
            .iter()
            .find(|(g, _)| *g == guid)
            .map(|(_, o)| o.clone())
            .unwrap_or_default()
    }

    fn waiting(d: &Directives) -> Option<LeadWait> {
        orders_of(d, TANK).lead.map(|order| order.waiting)
    }

    fn spoke(d: &Directives, line: &str) -> bool {
        d.calls.iter().any(|c| c.line.contains(line))
    }

    /// D27: zoning in with a human and no human tank, the bot tank asks once — in its own voice,
    /// a call spoken at every verbosity — and neither leads nor pulls before the answer.
    #[test]
    fn the_bot_tank_offers_to_lead_once() {
        let mut run = Run::new(&[]);
        run.group_at(20.0);
        // The bots zoned in first: the human is still outside. Nobody is asked — and the group is
        // not taken for a bot-only one and led unasked.
        run.roster.members.retain(|m| m.guid != HUMAN);
        run.roster.absent.push(HUMAN);
        let mut arrivals = 0;
        for _ in 0..3 {
            let d = run.tick(1_000);
            assert!(!spoke(&d, "Want me to lead"));
            assert_eq!(orders_of(&d, TANK).lead, None);
            // The tank says, once, that it waits for the one still on its way in.
            arrivals += d
                .calls
                .iter()
                .filter(|c| c.voice == TANK && c.line.ends_with("to arrive."))
                .count();
        }
        assert_eq!(arrivals, 1, "said once");
        run.roster = party();
        let first = run.tick(1_000);
        let offer: Vec<_> = first
            .calls
            .iter()
            .filter(|c| c.line == "Want me to lead? Say yes or no.")
            .collect();
        assert_eq!(offer.len(), 1);
        assert!(offer.iter().all(|c| c.voice == TANK && c.critical));
        assert!(first.pulls.is_empty());
        assert_eq!(orders_of(&first, TANK).lead, None);
        for _ in 0..5 {
            let later = run.tick(1_000);
            assert!(!spoke(&later, "Want me to lead"), "asked once");
            assert!(later.pulls.is_empty(), "no pull before the answer");
        }
        assert!(run.tactics.lead_offered(run.roster.group_id));
    }

    /// D27: a human tank drives — no offer, no lead, no bot pull.
    #[test]
    fn a_human_tank_is_never_asked() {
        let mut run = Run::new(&[]);
        run.view.classes.insert(HUMAN, 1);
        run.view.forms.insert(HUMAN, 18);
        run.group_at(20.0);
        for _ in 0..3 {
            let d = run.tick(1_000);
            assert!(!spoke(&d, "Want me to lead"));
            assert!(d.pulls.is_empty());
            assert_eq!(orders_of(&d, TANK).lead, None);
        }
        assert!(!run.tactics.lead_offered(run.roster.group_id));
    }

    /// D27: "no" leaves the human driving — no lead order, no pull — until somebody says `lead`.
    #[test]
    fn no_leaves_the_human_driving_until_lead() {
        let mut run = Run::new(&[]);
        run.group_at(20.0);
        run.plan();
        run.say(LeadCommand::Decline);
        let d = run.tick(1_000);
        assert!(spoke(&d, "you lead, we'll follow"));
        // A late "yes" is no answer any more: the offer was settled.
        run.say(LeadCommand::Accept);
        for _ in 0..3 {
            let d = run.tick(1_000);
            assert!(d.pulls.is_empty());
            assert_eq!(orders_of(&d, TANK).lead, None);
        }
        run.say(LeadCommand::Lead);
        let d = run.tick(1_000);
        assert!(spoke(&d, "I'll lead"));
        assert_eq!(
            d.pulls,
            vec![(TANK, 1001)],
            "leading, at the first pull spot"
        );
    }

    /// D27: on a yes the tank walks to the first pack's pull spot, and the group gathers behind
    /// it (not behind its human master) as it goes.
    #[test]
    fn yes_sends_the_tank_to_the_first_pull_spot() {
        let mut run = Run::led(&[]);
        // A late "no" is no answer any more: only `stop leading` ends the lead.
        run.say(LeadCommand::Decline);
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("the tank leads");
        assert_eq!(order.at, (20.0, 0.0, 0.0));
        assert_eq!(order.pack, 1);
        assert_eq!(order.waiting, LeadWait::Walking);
        assert!(d.pulls.is_empty(), "not there yet");
        assert!(!orders_of(&d, TANK).hold_pulls);
        assert_eq!(
            orders_of(&d, HEALER).hold_behind,
            Some(HoldBehind {
                anchor: TANK,
                index: 0,
                facing: Some(0.0),
            }),
            "the line faces pack 1, ahead along +x"
        );
        assert_eq!(orders_of(&d, DPS).lead, None, "only the tank leads");
    }

    /// The group's line behind a leading tank faces the pack the tank heads for, not the way the
    /// tank faces: a tank walking BACK to a pull spot (the pack lies behind its back, live: R10
    /// dl1 pack 2) had the group "behind" it by its own facing — between it and the pack, where the
    /// healer drew the pack and died first.
    #[test]
    fn the_group_lines_up_on_the_far_side_from_the_pack_the_leader_heads_for() {
        let mut run = Run::led(&[]);
        run.clear(&[1001]);
        // The tank chased pack 1 past pack 2's pull spot (x=60) and walks back to it, facing -x.
        run.group_at(65.0);
        let d = run.tick(run.cfg.lead_loot_ms + run.cfg.lead_rebuff_ms + 1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(order.pack, 2);
        let hold = orders_of(&d, HEALER)
            .hold_behind
            .expect("held behind the tank");
        let facing = hold.facing.expect("the line faces the pack");
        assert!(facing.abs() < 0.01, "toward pack 2 at x=70: {facing}");
        // Behind, by that facing, is the side away from the pack — whichever way the tank looks.
        let (x, _) = playerbot::bot::coordination::hold_spot(
            65.0,
            0.0,
            hold.facing_or(core::f32::consts::PI),
            6.0,
            0,
        );
        assert!(
            x < 65.0,
            "the healer waits on the far side from the pack: x={x}"
        );
    }

    /// D27: the route is cleared pack by pack, in route order, and never two at once: no pull
    /// D27 (R13, prod): while the bot tank leads, it is every other bot's movement master in every
    /// phase — walking, the fight, the loot window — so nobody drifts back to the human; the leader
    /// itself is told it leads (it follows nobody).
    #[test]
    fn the_leader_is_every_bots_master_for_the_whole_run() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        let d = run.tick(1_000);
        for bot in [TANK, HEALER, DPS] {
            assert_eq!(
                orders_of(&d, bot).follow_leader,
                Some(TANK),
                "walking: {bot}"
            );
        }
        run.engage(1001);
        let d = run.tick(1_000);
        assert_eq!(
            orders_of(&d, HEALER).follow_leader,
            Some(TANK),
            "in the fight"
        );
        run.kill(1001);
        let d = run.tick(1_000);
        assert_eq!(orders_of(&d, HEALER).hold_behind, None, "the loot window");
        assert_eq!(
            orders_of(&d, HEALER).follow_leader,
            Some(TANK),
            "the loot window"
        );
        // The leader down — mid-fight, then after it with the last mob dead and the healer the
        // only one up: still the leader, never the human (live R13 run12: the last bot standing
        // after a wipe went "Following Fakehuman").
        run.engage(1002);
        run.view.dead.insert(TANK);
        let d = run.tick(1_000);
        assert_eq!(
            orders_of(&d, HEALER).follow_leader,
            Some(TANK),
            "the leader down mid-fight"
        );
        run.kill(1002);
        run.view.dead.insert(DPS);
        let d = run.tick(1_000);
        assert_eq!(
            orders_of(&d, HEALER).follow_leader,
            Some(TANK),
            "the leader down after the fight"
        );
        // Released: a ghost out of the instance, no longer in the roster of those here. The healer
        // up still waits for it, and the dead still get their orders (live R13 run12: the last bot
        // up went "Following Fakehuman" the second the tank's ghost left).
        run.view.positions.remove(&TANK);
        run.roster.members.retain(|m| m.guid != TANK);
        run.roster.absent.push(TANK);
        let d = run.tick(1_000);
        assert_eq!(
            orders_of(&d, HEALER).follow_leader,
            Some(TANK),
            "the leader out of the instance"
        );
        assert!(
            orders_of(&d, DPS).death.is_some(),
            "a dead bot keeps its orders with the leader out"
        );
    }

    /// while a pack is alive, a loot window after each fight, then on to the next pull spot.
    #[test]
    fn packs_are_pulled_in_route_order_and_never_chained() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        let mut pulled = Vec::new();
        let d = run.tick(1_000);
        pulled.extend(d.pulls.iter().map(|&(_, mob)| mob));
        assert_eq!(pulled, vec![1001]);

        // Pack 1 comes; nothing else is pulled for the whole fight.
        run.engage(1001);
        for _ in 0..20 {
            let d = run.tick(1_000);
            assert!(d.pulls.is_empty(), "never chain a pull into a fight");
            assert_eq!(orders_of(&d, TANK).lead, None, "the fight is the bots' own");
        }
        run.kill(1001);
        // The loot window: nobody is held, nothing is pulled.
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty());
        assert_eq!(orders_of(&d, TANK).lead, None);
        assert_eq!(orders_of(&d, HEALER).hold_behind, None, "free to loot");
        // Then on to pack 2's pull spot.
        let d = run.tick(run.cfg.lead_loot_ms);
        let order = orders_of(&d, TANK).lead.expect("leading again");
        assert_eq!((order.pack, order.waiting), (2, LeadWait::Walking));
        assert_eq!(order.at, (60.0, 0.0, 0.0));

        run.group_at(60.0);
        let d = run.tick(1_000);
        pulled.extend(d.pulls.iter().map(|&(_, mob)| mob));
        run.engage(1002);
        run.engage(1003);
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty());
        run.kill(1002);
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty(), "one of pack 2 still up");
        run.kill(1003);
        run.tick(1_000);
        run.tick(run.cfg.lead_loot_ms);
        run.group_at(100.0);
        let d = run.tick(1_000);
        pulled.extend(d.pulls.iter().map(|&(_, mob)| mob));
        assert!(spoke(&d, "Pulling Rhahk'Zor."), "the boss is named");
        assert_eq!(
            pulled,
            vec![1001, 1002, 1004],
            "route order, one pull per pack"
        );

        run.clear(&[1004]);
        let d = run.tick(1_000);
        assert_eq!(orders_of(&d, TANK).lead, None, "the lead is over");
        assert!(orders_of(&d, TANK).hold_pulls);
    }

    /// The route's end is said once, and the bots follow again.
    #[test]
    fn the_end_of_the_route_ends_the_lead() {
        let mut run = Run::led(&[RouteOverride::SkipPack(2), RouteOverride::SkipPack(3)]);
        run.group_at(20.0);
        run.tick(1_000);
        run.engage(1001);
        run.tick(1_000);
        run.kill(1001);
        run.tick(1_000);
        let d = run.tick(run.cfg.lead_loot_ms);
        assert!(spoke(&d, "route cleared"));
        let d = run.tick(1_000);
        assert!(!spoke(&d, "route cleared"), "said once");
        assert_eq!(orders_of(&d, TANK).lead, None);
    }

    /// D27: at the pull spot the leader waits for the group — a trailing member, low health, a
    /// healer's mana, a member eating or drinking — and says what for.
    #[test]
    fn the_leader_waits_for_the_group_before_pulling() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.positions.insert(DPS, (-40.0, 0.0, 0.0));
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Straggler(DPS)));
        assert!(d.pulls.is_empty());

        run.group_at(20.0);
        run.view.health.insert(DPS, 500);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Health(DPS)));
        assert!(d.pulls.is_empty());

        run.view.health.remove(&DPS);
        run.view
            .mana
            .insert(HEALER, run.cfg.pull_min_healer_mana_pct - 1);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Mana(HEALER)));
        assert!(spoke(
            &d,
            &format!(
                "Waiting for U11's mana ({}%).",
                run.cfg.pull_min_healer_mana_pct - 1
            )
        ));
        assert!(d.pulls.is_empty());

        run.view.mana.remove(&HEALER);
        run.view.seated.insert(HUMAN);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Seated(HUMAN)));
        assert!(d.pulls.is_empty());

        run.view.seated.clear();
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// A member still in combat after the last pack died (a mob walking home, one out of sight)
    /// holds the next pull: live (R10 dl3) the tank's combat flag stood six seconds after the kill
    /// and the next pull chained onto it.
    #[test]
    fn no_pull_goes_out_while_a_member_is_still_in_combat() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.out_of_combat.remove(&TANK);
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty(), "the tank is still fighting");
        assert_eq!(waiting(&d), Some(LeadWait::Pulling));

        run.view.out_of_combat.insert(TANK);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// A combat flag that never clears (live, R10 dl4: a paladin flagged in combat for minutes with
    /// nothing on any threat list) holds the pull ten seconds, not forever.
    #[test]
    fn a_stuck_combat_flag_holds_the_pull_only_so_long() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.out_of_combat.remove(&HEALER);
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty());
        let d = run.tick(super::COMBAT_LINGER_MAX_MS - 2_000);
        assert!(d.pulls.is_empty(), "still within the linger");
        let d = run.tick(2_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)], "pulls past the linger");
    }

    /// A member wearing a broken item holds the pull, and the leader says so: live (R11) a tank on
    /// nine broken items did no damage and every pull wiped.
    #[test]
    fn a_member_on_broken_gear_holds_the_pull() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.broken_gear.insert(TANK);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::BrokenGear(TANK)));
        assert!(spoke(
            &d,
            "U10's gear is broken - I won't pull until it is repaired."
        ));
        assert!(d.pulls.is_empty());
        run.view.broken_gear.remove(&TANK);
        let d = run.tick(1_000);
        assert_ne!(waiting(&d), Some(LeadWait::BrokenGear(TANK)));
    }

    /// A member with Resurrection Sickness (full health on a quarter of the pool) holds the pull
    /// until it wears off: live (R10 dl3) a sick tank pulled at 343 of 913 health and the group
    /// wiped.
    #[test]
    fn the_leader_waits_out_a_members_resurrection_sickness() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.auras.insert((TANK, 15_007));
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Sick(TANK)));
        assert!(spoke(&d, "Waiting out U10's resurrection sickness."));
        assert!(d.pulls.is_empty());

        run.view.auras.clear();
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// R13: a sick damage dealer does not hold the run — it fights on and recovers on the way (the
    /// group stood at the entrance waiting out ten minutes of it). A sick healer still does.
    #[test]
    fn only_the_tanks_and_the_healers_sickness_holds_the_pull() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.auras.insert((DPS, 15_007));
        let d = run.tick(1_000);
        assert_eq!(
            d.pulls,
            vec![(TANK, 1001)],
            "the dps's sickness waits for nobody"
        );
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.auras.insert((HEALER, 15_007));
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Sick(HEALER)));
    }

    /// D27: on the way to the next pack the leader stops for a member who falls behind, holding
    /// where it stood, and walks on once they catch up.
    #[test]
    fn the_leader_stops_for_a_straggler_on_the_way() {
        let mut run = Run::led(&[]);
        run.group_at(5.0);
        run.view.positions.insert(DPS, (-60.0, 0.0, 0.0));
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(order.waiting, LeadWait::Straggler(DPS));
        assert_eq!(order.at, (5.0, 0.0, 0.0), "holds where it stood");
        run.view.positions.insert(DPS, (0.0, 0.0, 0.0));
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(
            (order.waiting, order.at),
            (LeadWait::Walking, (20.0, 0.0, 0.0))
        );
    }

    /// D (R13): every wait the leader stands for is said in party chat once, in plain words, and
    /// not said again when the leader flips back to it within half a minute (a straggler catching
    /// up and falling behind again); the same wait after that, or another member, is said anew.
    #[test]
    fn a_wait_is_said_once_and_again_only_when_it_changes() {
        let mut run = Run::led(&[]);
        run.group_at(5.0);
        let behind = |run: &mut Run, who: u64| {
            run.view.positions.insert(who, (-60.0, 0.0, 0.0));
        };
        behind(&mut run, DPS);
        let d = run.tick(1_000);
        assert!(spoke(&d, "Waiting for U12 to catch up."));
        let d = run.tick(1_000);
        assert!(d.calls.is_empty(), "said once: {:?}", d.calls);
        // Caught up, then behind again ten seconds later: not repeated.
        run.view.positions.insert(DPS, (5.0, 0.0, 0.0));
        run.tick(5_000);
        behind(&mut run, DPS);
        let d = run.tick(5_000);
        assert!(!spoke(&d, "catch up"), "repeated: {:?}", d.calls);
        // Another member trailing is a new wait.
        run.view.positions.insert(DPS, (5.0, 0.0, 0.0));
        behind(&mut run, HEALER);
        let d = run.tick(1_000);
        assert!(spoke(&d, "Waiting for U11 to catch up."), "{:?}", d.calls);
    }

    /// D28: the dungeon's overrides shape the run — a skipped pack is never pulled, a moved pull
    /// spot is where the tank goes, and an authored wait holds the pull.
    #[test]
    fn the_route_overrides_skip_move_and_wait() {
        let safe = Point {
            x: 55.0,
            y: 5.0,
            z: 0.0,
        };
        let mut run = Run::led(&[
            RouteOverride::SkipPack(1),
            RouteOverride::PullSpot { pack: 2, at: safe },
            RouteOverride::WaitBefore { pack: 2, ms: 8_000 },
        ]);
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(order.pack, 2, "pack 1 is skipped");
        assert_eq!(order.at, (55.0, 5.0, 0.0));
        for m in [HUMAN, TANK, HEALER, DPS] {
            run.view.positions.insert(m, (55.0, 5.0, 0.0));
        }
        let d = run.tick(1_000);
        let arrived = run.view.now;
        assert_eq!(
            waiting(&d),
            Some(LeadWait::RouteWait {
                until_ms: arrived + 8_000
            })
        );
        let d = run.tick(7_000);
        assert!(d.pulls.is_empty(), "inside the authored wait");
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1002)]);
    }

    /// `go` skips the authored wait at the pack the leader stands at.
    #[test]
    fn go_skips_the_route_wait() {
        let mut run = Run::led(&[RouteOverride::WaitBefore {
            pack: 1,
            ms: 60_000,
        }]);
        run.group_at(20.0);
        let d = run.tick(1_000);
        assert!(matches!(waiting(&d), Some(LeadWait::RouteWait { .. })));
        run.say(LeadCommand::Go);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// D27: `wait` holds the leader where it stands and pulls nothing, however ready the group
    /// is; `go` moves on; `stop leading` hands the run back to the human.
    #[test]
    fn wait_go_and_stop_leading_work_at_any_time() {
        let mut run = Run::led(&[]);
        run.group_at(10.0);
        run.say(LeadCommand::Wait);
        let d = run.tick(1_000);
        assert!(spoke(&d, "Holding here"));
        let order = orders_of(&d, TANK).lead.expect("still leading");
        assert_eq!(
            (order.waiting, order.at),
            (LeadWait::Held, (10.0, 0.0, 0.0))
        );
        run.group_at(20.0);
        for _ in 0..5 {
            let d = run.tick(5_000);
            assert!(d.pulls.is_empty(), "held");
            assert_eq!(waiting(&d), Some(LeadWait::Held));
        }
        run.say(LeadCommand::Go);
        let d = run.tick(1_000);
        assert!(spoke(&d, "Moving on."));
        assert_eq!(d.pulls, vec![(TANK, 1001)]);

        run.say(LeadCommand::StopLeading);
        let d = run.tick(1_000);
        assert!(spoke(&d, "you lead, we'll follow"));
        assert_eq!(orders_of(&d, TANK).lead, None);
        let d = run.tick(30_000);
        assert!(d.pulls.is_empty());
        assert!(orders_of(&d, TANK).hold_pulls, "the tank no longer pulls");
    }

    /// D27: a dead bot waits for a rez while a priest is up, and releases once the wait is over
    /// (or at once when nobody can rez); the leader holds at the last cleared pack meanwhile.
    #[test]
    fn a_dead_bot_waits_for_a_rez_or_releases() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.tick(1_000);
        run.clear(&[1001]);
        run.view.dead.insert(DPS);
        let d = run.tick(1_000);
        assert_eq!(orders_of(&d, DPS).death, Some(DeathOrder::WaitForRez));
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(order.waiting, LeadWait::Dead(DPS));
        assert_eq!(
            order.at,
            (20.0, 0.0, 0.0),
            "regroups at the last cleared pack"
        );
        assert!(d.pulls.is_empty());
        let d = run.tick(run.cfg.lead_rez_wait_ms);
        assert_eq!(orders_of(&d, DPS).death, Some(DeathOrder::Release));

        // Nobody to rez: release at once.
        let mut run = Run::led(&[]);
        run.view.classes.insert(HEALER, 11);
        run.view.dead.insert(DPS);
        let d = run.tick(1_000);
        assert_eq!(orders_of(&d, DPS).death, Some(DeathOrder::Release));
    }

    /// D27: a released ghost leaves the instance; the leader waits for it to come back in, then
    /// for the group to rebuff, then carries on from the next uncleared pack.
    #[test]
    fn the_leader_waits_for_a_member_running_back_then_rebuffs() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.tick(1_000);
        run.clear(&[1001]);
        // The DPS released: it is gone from the map, and the map no longer names it.
        run.roster.members.retain(|m| m.guid != DPS);
        run.roster.absent.push(DPS);
        run.view.off_map.insert(DPS);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Away(DPS)));
        assert!(
            spoke(&d, "Waiting for U12 to come back in."),
            "names the member it saw in the instance"
        );
        run.view.off_map.remove(&DPS);
        let d = run.tick(60_000);
        assert!(d.pulls.is_empty());
        // Back in, alive at the entrance.
        run.roster = party();
        run.view.positions.insert(DPS, (0.0, 0.0, 0.0));
        let d = run.tick(1_000);
        let rebuff_until = run.view.now + run.cfg.lead_rebuff_ms;
        assert_eq!(
            waiting(&d),
            Some(LeadWait::Rebuff {
                until_ms: rebuff_until
            })
        );
        let d = run.tick(run.cfg.lead_rebuff_ms);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!((order.pack, order.waiting), (2, LeadWait::Walking));
    }

    /// A member out of the instance for ten minutes (live, R9 dl11: a rogue that revived outside
    /// kept dying to Moonbrook's Defias on the walk back) does not hold the run forever: the leader
    /// says it goes on without it and walks on to the next pack.
    #[test]
    fn the_leader_goes_on_without_a_member_out_too_long() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.tick(1_000);
        run.clear(&[1001]);
        run.roster.members.retain(|m| m.guid != DPS);
        run.roster.absent.push(DPS);
        run.view.off_map.insert(DPS);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Away(DPS)));
        let d = run.tick(super::AWAY_GIVEUP_MS - 2_000);
        assert_eq!(waiting(&d), Some(LeadWait::Away(DPS)), "still waited for");
        let d = run.tick(2_000);
        assert!(
            spoke(&d, "Going on without U12 — catch us up."),
            "names who it leaves behind"
        );
        let d = run.tick(run.cfg.lead_rebuff_ms + 1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!((order.pack, order.waiting), (2, LeadWait::Walking));
    }

    /// D27: a wipe. Everyone dead: every bot releases (no rezzer is up), nothing is pulled; once
    /// all are back the group rebuffs at the last cleared pack and the leader resumes from the
    /// first uncleared one, after a fresh ready check (a bot-only group's tank leads unasked).
    #[test]
    fn a_wipe_regroups_and_resumes_from_the_first_uncleared_pack() {
        let mut run = Run::new(&[]);
        run.roster = Roster {
            group_id: 1,
            leader: TANK,
            members: vec![
                bot(TANK, RaidSlot::MainTank),
                bot(HEALER, RaidSlot::Healer(1)),
                bot(DPS, RaidSlot::Dps(1)),
            ],
            absent: Vec::new(),
        };
        let bots = [TANK, HEALER, DPS];
        let at = |run: &mut Run, x: f32| {
            for m in bots {
                run.view.positions.insert(m, (x, 0.0, 0.0));
            }
        };
        let d = run.plan();
        assert!(
            !spoke(&d, "Want me to lead"),
            "a bot-only group is led unasked"
        );
        at(&mut run, 20.0);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
        run.clear(&[1001]);
        // Pack 2 wipes the group.
        at(&mut run, 60.0);
        run.tick(1_000);
        run.engage(1002);
        run.tick(1_000);
        for m in bots {
            run.view.dead.insert(m);
        }
        run.view.attackers.clear();
        run.view.out_of_combat.insert(1002);
        let d = run.tick(1_000);
        for m in bots {
            assert_eq!(orders_of(&d, m).death, Some(DeathOrder::Release));
        }
        assert!(d.pulls.is_empty());
        // Everyone runs back in, alive at the entrance.
        run.view.dead.retain(|g| !bots.contains(g));
        at(&mut run, 0.0);
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert!(matches!(order.waiting, LeadWait::Rebuff { .. }));
        assert_eq!(
            order.at,
            (20.0, 0.0, 0.0),
            "regroup at the last cleared pack"
        );
        let d = run.tick(run.cfg.lead_rebuff_ms);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!((order.pack, order.waiting), (2, LeadWait::Walking));
        at(&mut run, 60.0);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1002)], "resumes at pack 2, not pack 1");
    }

    /// D12: a leading tank that is also the group's leader runs a ready check before the first
    /// pull, and pulls only once the human has answered ready.
    #[test]
    fn a_bot_leader_ready_checks_before_the_first_pull() {
        let mut run = Run::new(&[]);
        run.roster.leader = TANK;
        run.plan();
        run.say(LeadCommand::Accept);
        run.group_at(20.0);
        let d = run.tick(1_000);
        assert_eq!(d.ready_checks, vec![TANK]);
        assert!(d.pulls.is_empty());
        assert_eq!(waiting(&d), Some(LeadWait::ReadyCheck));
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty(), "no answer yet");
        run.tactics.note_ready_answer(TANK, HUMAN, true);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// The door between packs 1 and 2: `gameobject.guid` 900, live 9000, at x=45.
    const DOOR_SPAWN: u32 = 900;
    const DOOR: u64 = 9_000;
    const DOOR_AT: (f32, f32, f32) = (45.0, 0.0, 0.0);
    const SHUT: u8 = 1;
    const OPEN: u8 = 0;

    /// A led run with pack 1 cleared, the group at its pull spot, and the door shut.
    fn past_pack_one(overrides: &[RouteOverride]) -> Run {
        let mut run = Run::led(overrides);
        run.view.spawn_objects.insert(DOOR_SPAWN, DOOR);
        run.view.objects.insert(DOOR, (SHUT, DOOR_AT));
        run.group_at(20.0);
        run.tick(1_000);
        run.clear(&[1001]);
        run
    }

    /// D28: a door to click open before the pack: the leader walks to it, uses it once the group
    /// is there, uses it again only if it stays shut, and goes on once it stands open.
    #[test]
    fn a_door_is_used_then_awaited_before_the_pack() {
        let mut run = past_pack_one(&[
            RouteOverride::UseObject {
                pack: 2,
                object: DOOR_SPAWN,
            },
            RouteOverride::AwaitDoor {
                pack: 2,
                door: DOOR_SPAWN,
            },
        ]);
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!(
            (order.waiting, order.at),
            (LeadWait::UseObject(DOOR), DOOR_AT)
        );
        assert!(d.uses.is_empty(), "not at the door yet");

        run.group_at(43.0);
        let d = run.tick(1_000);
        assert_eq!(d.uses, vec![(TANK, DOOR)]);
        assert!(d.pulls.is_empty());
        let d = run.tick(1_000);
        assert!(d.uses.is_empty(), "used once");
        let d = run.tick(5_000);
        assert_eq!(d.uses, vec![(TANK, DOOR)], "still shut: used again");

        run.view.objects.insert(DOOR, (OPEN, DOOR_AT));
        let d = run.tick(1_000);
        let order = orders_of(&d, TANK).lead.expect("leading");
        assert_eq!((order.pack, order.waiting), (2, LeadWait::Walking));
        assert!(d.uses.is_empty());
    }

    /// D28: a boss's door (it opens when the boss dies): the leader holds, pulling nothing, until
    /// it stands open.
    #[test]
    fn a_shut_door_holds_the_run_until_it_opens() {
        let mut run = past_pack_one(&[RouteOverride::AwaitDoor {
            pack: 2,
            door: DOOR_SPAWN,
        }]);
        for _ in 0..5 {
            let d = run.tick(5_000);
            assert_eq!(waiting(&d), Some(LeadWait::Door(DOOR)));
            assert!(d.pulls.is_empty() && d.uses.is_empty());
        }
        run.view.objects.insert(DOOR, (OPEN, DOOR_AT));
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Walking));
    }

    /// D28: an object that is no door (the Deadmines' cannon) is used once, then the step goes on.
    #[test]
    fn an_object_is_used_once_then_the_step_goes_on() {
        let mut run = past_pack_one(&[RouteOverride::UseObject {
            pack: 2,
            object: DOOR_SPAWN,
        }]);
        run.group_at(43.0);
        let d = run.tick(1_000);
        assert_eq!(d.uses, vec![(TANK, DOOR)]);
        let d = run.tick(1_000);
        assert!(d.uses.is_empty());
        assert_eq!(waiting(&d), Some(LeadWait::Walking));
    }

    /// D28: the group must be ready before the leader uses an object — what is behind it comes.
    #[test]
    fn an_object_waits_for_the_group() {
        let mut run = past_pack_one(&[RouteOverride::UseObject {
            pack: 2,
            object: DOOR_SPAWN,
        }]);
        run.group_at(43.0);
        run.view
            .mana
            .insert(HEALER, run.cfg.pull_min_healer_mana_pct - 1);
        let d = run.tick(1_000);
        assert!(d.uses.is_empty());
        assert_eq!(waiting(&d), Some(LeadWait::Mana(HEALER)));
    }

    /// A walker that belongs to no route pack (a scripted patrol).
    const WALKER: u64 = 1_999;

    /// D28: a patrol walking past the pull holds it until it has gone by; a static pack's mob
    /// wandering about its own spot does not.
    #[test]
    fn the_pull_waits_for_a_patrol_walking_past() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.hostiles = vec![WALKER, 1002];
        run.view.positions.insert(WALKER, (25.0, 3.0, 0.0));
        run.view.out_of_combat.insert(WALKER);
        run.view.walking.insert(WALKER);
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Patrol(WALKER)));
        assert!(d.pulls.is_empty());
        assert!(spoke(&d, "Patrol"));
        // It walks on.
        run.view.positions.insert(WALKER, (90.0, 3.0, 0.0));
        // Pack 2's mob wanders near — its own pack's spot is the route's business, not a patrol.
        run.view.positions.insert(1002, (28.0, 2.0, 0.0));
        run.view.walking.insert(1002);
        // And the patrol, done walking, stands a little way off: standing still, it is no patrol.
        run.view.positions.insert(WALKER, (26.0, 3.0, 0.0));
        run.view.walking.remove(&WALKER);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// A rat walking past is no patrol: a critter never joins the fight, so the pull goes out
    /// (live, the Deadmines' rats held pull after pull).
    #[test]
    fn a_critter_walking_past_never_holds_the_pull() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.hostiles = vec![WALKER];
        run.view.positions.insert(WALKER, (25.0, 3.0, 0.0));
        run.view.out_of_combat.insert(WALKER);
        run.view.walking.insert(WALKER);
        run.view
            .creature_types
            .insert(WALKER, super::CREATURE_TYPE_CRITTER);
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
        assert!(!spoke(&d, "Patrol"));
    }

    /// A patrol that never clears does not stall the run: past the cap the pull goes out.
    #[test]
    fn a_patrol_that_never_passes_is_waited_out_only_so_long() {
        let mut run = Run::led(&[]);
        run.group_at(20.0);
        run.view.hostiles = vec![WALKER];
        run.view.positions.insert(WALKER, (25.0, 3.0, 0.0));
        run.view.out_of_combat.insert(WALKER);
        run.view.walking.insert(WALKER);
        let d = run.tick(1_000);
        assert!(d.pulls.is_empty());
        let d = run.tick(super::PATROL_WAIT_MAX_MS - 2_000);
        assert!(d.pulls.is_empty());
        let d = run.tick(2_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// D28: a patrolling pack is pulled when it comes by the pull spot, not across the room.
    #[test]
    fn a_patrolling_pack_is_pulled_when_it_comes_near() {
        let src = ROUTE.replace(
            "spawns = [ 501 ]",
            "spawns = [ 501 ]
        patrol = true",
        );
        let mut run = Run::on(&src, &[]);
        run.plan();
        run.say(LeadCommand::Accept);
        run.plan();
        run.group_at(20.0);
        run.view.positions.insert(1001, (70.0, 0.0, 0.0));
        let d = run.tick(1_000);
        assert_eq!(waiting(&d), Some(LeadWait::Patrol(1001)));
        assert!(d.pulls.is_empty());
        run.view.positions.insert(1001, (40.0, 0.0, 0.0));
        let d = run.tick(1_000);
        assert_eq!(d.pulls, vec![(TANK, 1001)]);
    }

    /// D28: the Deadmines is walked with its authored overrides: the cannon step uses the cannon
    /// and awaits the Iron Clad Door, the Factory Door is awaited past Rhahk'Zor, the beach is
    /// skipped.
    #[test]
    fn the_deadmines_route_comes_with_its_overrides() {
        let route = LeadRoute::for_map(36).expect("the Deadmines has a route");
        let step = |spawn: u32| {
            route
                .steps
                .iter()
                .find(|s| s.spawns.contains(&spawn))
                .unwrap_or_else(|| panic!("no step holds spawn {spawn}"))
        };
        let cannon = step(3_600_148);
        assert_eq!(cannon.use_objects, [3_600_003]);
        assert_eq!(cannon.await_doors, [3_600_002]);
        assert_eq!(step(3_600_029).await_doors, [3_600_001]);
        assert!(
            !route.steps.iter().any(|s| s.spawns.contains(&3_600_182)),
            "the beach is skipped"
        );
        let rhahkzor = route
            .steps
            .iter()
            .position(|s| s.boss.as_deref() == Some("Rhahk'Zor"))
            .expect("Rhahk'Zor");
        assert!(
            route
                .steps
                .get(rhahkzor + 1)
                .is_some_and(|s| s.await_doors == [3_600_001]),
            "the Factory Door is the step right after Rhahk'Zor"
        );
    }

    /// Without a route nothing changes: no offer.
    #[test]
    fn without_a_route_there_is_no_offer() {
        let mut tactics = DungeonTactics::default();
        let view = FakeView {
            now: T0,
            ..FakeView::default()
        };
        let roster = Roster {
            group_id: 1,
            leader: HUMAN,
            members: vec![human(HUMAN), bot(TANK, RaidSlot::MainTank)],
            absent: Vec::new(),
        };
        let d = tactics.plan(&view, &roster, &Dungeon::default(), BANDS);
        assert!(!spoke(&d, "Want me to lead"));
        assert!(!tactics.has_route());
    }
}
