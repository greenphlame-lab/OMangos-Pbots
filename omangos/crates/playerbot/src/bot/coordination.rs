//! The dungeon coordinator's standing orders, as one bot holds them.
//!
//! The per-map `MapKind::Dungeon` coordinator (`playerbot-host`'s `MapCoordinator`) is the
//! puppet-master of a 5-man: it reads the whole group's fight and decides who may hit what, which
//! mob dies first and who crowd-controls the rest. It never drives a bot (design D1 — it is an
//! INPUT layer): it writes these orders onto the bot through a
//! [`BotEvent::OrdersAssigned`](crate::bot::events::BotEvent::OrdersAssigned) event, the handler
//! stores them in [`BotSettings::coordinator`](crate::bot::settings::BotSettings::coordinator), and
//! the bot's own tree reads them. This module holds the order types and the per-bot decisions taken
//! on them; the coordinator's side lives with the host.
//!
//! design: `docs/design/bot-role-and-raid-coordination.md` §6 (the hive mind), D1, D5, D10, D14.

use playerbot_world::{SpellId, UnitHandle, World};

use crate::bot::settings::BotSettings;
use crate::config::toml::Dungeon;

/// An attacker within this many yards of a mob pulls aggro at the melee threshold (110%), anyone
/// farther out at the ranged one (130%) — the 1.12 aggro rule keys on the attacker being in melee
/// reach, whatever its class. 5 yd of melee range plus a typical combat reach.
pub const MELEE_AGGRO_RANGE: f32 = 6.0;

/// The threat gate on one mob the group is fighting: the tank currently holding it (the group
/// tank with the most threat on it — so it follows a tank swap) and whether the DPS may open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreatGate {
    /// The mob.
    pub target: UnitHandle,
    /// The tank whose threat the DPS measure themselves against (a bot or a human).
    pub tank: UnitHandle,
    /// The tank has a safe lead ("Start DPS"): the DPS may attack, throttled to the cap.
    pub open: bool,
}

/// A crowd control the coordinator can assign (design D10 / D14): the class abilities that take a
/// mob out of a 1.12 pull until damage (or the duration) breaks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CcKind {
    /// Mage Polymorph — beasts, humanoids, critters.
    Polymorph,
    /// Priest Shackle Undead — undead.
    ShackleUndead,
    /// Druid Hibernate — beasts, dragonkin.
    Hibernate,
    /// Warlock Banish — demons, elementals.
    Banish,
    /// Warlock Fear — anything but mechanicals; off by default (`cc_allow_fear`): a feared mob
    /// runs through the next packs.
    Fear,
    /// Hunter Freezing Trap — laid at the hunter's feet, the mob is brought onto it.
    FreezingTrap,
    /// Rogue Sap — humanoids, out of combat only: the pre-pull CC.
    Sap,
}

/// `CreatureType` ids. upstream: SharedDefines.h `CreatureType`.
const BEAST: u8 = 1;
const DRAGONKIN: u8 = 2;
const DEMON: u8 = 3;
const ELEMENTAL: u8 = 4;
const UNDEAD: u8 = 6;
const HUMANOID: u8 = 7;
const CRITTER: u8 = 8;
const MECHANICAL: u8 = 9;

/// Stealth, every rank — Sap needs it.
pub const STEALTH_RANKS: [SpellId; 4] =
    [SpellId(1784), SpellId(1785), SpellId(1786), SpellId(1787)];

impl CcKind {
    /// The crowd controls a class brings, in preference order (`class` = `ChrClasses` id).
    #[must_use]
    pub fn for_class(class: u8) -> &'static [CcKind] {
        match class {
            3 => &[CcKind::FreezingTrap],
            4 => &[CcKind::Sap],
            5 => &[CcKind::ShackleUndead],
            8 => &[CcKind::Polymorph],
            9 => &[CcKind::Banish, CcKind::Fear],
            11 => &[CcKind::Hibernate],
            _ => &[],
        }
    }

    /// The spell to cast, at its top 1.12 rank (`engine::bt::cast` down-ranks to the one known).
    #[must_use]
    pub fn spell(self) -> SpellId {
        SpellId(match self {
            CcKind::Polymorph => 12_826,
            CcKind::ShackleUndead => 10_955,
            CcKind::Hibernate => 18_658,
            CcKind::Banish => 18_647,
            CcKind::Fear => 6_215,
            CcKind::FreezingTrap => 14_311,
            CcKind::Sap => 11_297,
        })
    }

    /// The auras the CC leaves on its victim, every rank (Polymorph's pig and turtle too, and the
    /// Freezing Trap *effect*, not the trap).
    #[must_use]
    pub fn auras(self) -> &'static [u32] {
        match self {
            CcKind::Polymorph => &[118, 12_824, 12_825, 12_826, 28_271, 28_272],
            CcKind::ShackleUndead => &[9_484, 9_485, 10_955],
            CcKind::Hibernate => &[2_637, 18_657, 18_658],
            CcKind::Banish => &[710, 18_647],
            CcKind::Fear => &[5_782, 6_213, 6_215],
            CcKind::FreezingTrap => &[3_355, 14_308, 14_309],
            CcKind::Sap => &[6_770, 2_070, 11_297],
        }
    }

    /// Whether the CC takes a creature of `creature_type` (`0` = unknown: let the cast decide).
    #[must_use]
    pub fn fits(self, creature_type: u8) -> bool {
        if creature_type == 0 {
            return true;
        }
        match self {
            CcKind::Polymorph => matches!(creature_type, BEAST | HUMANOID | CRITTER),
            CcKind::ShackleUndead => creature_type == UNDEAD,
            CcKind::Hibernate => matches!(creature_type, BEAST | DRAGONKIN),
            CcKind::Banish => matches!(creature_type, DEMON | ELEMENTAL),
            CcKind::Sap => creature_type == HUMANOID,
            CcKind::Fear | CcKind::FreezingTrap => creature_type != MECHANICAL,
        }
    }

    /// Whether the CC can be put on a mob already in combat (Sap cannot).
    #[must_use]
    pub fn works_in_combat(self) -> bool {
        self != CcKind::Sap
    }

    /// The raid icon this CC conventionally wears (1..=8): moon for a sheep, square for a trap, ….
    #[must_use]
    pub fn icon(self) -> u8 {
        match self {
            CcKind::Sap => 1,
            CcKind::Hibernate => 2,
            CcKind::Banish | CcKind::Fear => 3,
            CcKind::ShackleUndead => 4,
            CcKind::Polymorph => 5,
            CcKind::FreezingTrap => 6,
        }
    }

    /// The verb the leader calls the assignment with ("sheep the …").
    #[must_use]
    pub fn verb(self) -> &'static str {
        match self {
            CcKind::Polymorph => "sheep",
            CcKind::ShackleUndead => "shackle",
            CcKind::Hibernate => "hibernate",
            CcKind::Banish => "banish",
            CcKind::Fear => "fear",
            CcKind::FreezingTrap => "trap",
            CcKind::Sap => "sap",
        }
    }
}

/// This bot's crowd-control duty: keep `target` under `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CcOrder {
    pub target: UnitHandle,
    pub kind: CcKind,
}

/// Everything the dungeon coordinator currently asks of this bot. The default — no orders — is
/// the state outside a coordinated dungeon, and leaves every behaviour as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoordinatorOrders {
    /// The dungeon coordinator directs this bot's group: its own crowd-control picking (the `cc`
    /// strategy's `AutoCc`) stands down for the coordinator's collision-free assignment (D10).
    pub directed: bool,
    /// The threat gates on the mobs the group is fighting. Present only for a bot the coordinator
    /// holds as DPS — tanks and healers are never gated.
    pub gates: Vec<ThreatGate>,
    /// This bot's crowd-control duty, if it has one.
    pub cc: Option<CcOrder>,
    /// The mobs held for crowd control: nobody attacks them (a hit breaks the CC).
    pub cc_reserved: Vec<UnitHandle>,
    /// Crowd-controlled mobs the coordinator has released for the kill — its post-pull order:
    /// they may be attacked through the CC (the tank breaks it, the gate then holds the DPS).
    pub cc_released: Vec<UnitHandle>,
    /// The bot never opens on a mob nobody in the group is fighting yet: the pull is the leader's
    /// (a human's, or the bot main tank's paced pull — design D14).
    pub hold_pulls: bool,
    /// Out of combat, wait in place behind the tank (design D14).
    pub hold_behind: Option<HoldBehind>,
    /// A bot leads this group's run (design §16 D27): the leader, the one master this bot's
    /// movement has until the run ends — in the loot window and after a fight as much as behind it
    /// on the walk. The human is not followed while a bot leads. A leader that is dead or out of the
    /// instance is waited for where the bot stands, never swapped for the human. The leader holds
    /// its own handle here: it follows nobody while it leads.
    pub follow_leader: Option<UnitHandle>,
    /// This bot leads the group through the dungeon's route (design §16 D27): where to stand and
    /// what it is waiting for there. Only the leading bot tank holds it.
    pub lead: Option<LeadOrder>,
    /// What this dead bot does about its death in a bot-led run: wait for a groupmate's rez, or
    /// release and run back in (design §16 D27).
    pub death: Option<DeathOrder>,
}

/// The leading tank's standing order in a bot-led dungeon run (design §16 D27): stand at `at` —
/// the next pack's pull spot, or the regroup spot after a death — while the coordinator waits for
/// `waiting`. The pull itself comes as a [`PullOrder`](crate::bot::events::BotEvent::PullOrder).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeadOrder {
    /// Where to stand, in the instance map's coordinates.
    pub at: (f32, f32, f32),
    /// The route pack the leader is heading for (`0` for a regroup with no pack ahead).
    pub pack: u32,
    /// What the leader is waiting for before it pulls.
    pub waiting: LeadWait,
}

/// What the leader of a bot-led run is waiting for (design §16 D27/D32). Every variant names a
/// state that holds for many ticks — no countdown — so a standing order that carries it changes
/// only when the reason does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadWait {
    /// On the way to the spot.
    Walking,
    /// A member trails too far behind.
    Straggler(UnitHandle),
    /// A member is dead here.
    Dead(UnitHandle),
    /// A member is away from the instance (a ghost running back in).
    Away(UnitHandle),
    /// A member is below the pull health.
    Health(UnitHandle),
    /// A healer is below the pull mana.
    Mana(UnitHandle),
    /// A member sits — eating or drinking.
    Seated(UnitHandle),
    /// A member carries Resurrection Sickness (a spirit-healer revive): three quarters of its
    /// health, damage and healing gone for up to ten minutes.
    Sick(UnitHandle),
    /// A member wears a broken item (zero durability): it fights without that item's armour,
    /// stats or weapon damage until it is repaired.
    BrokenGear(UnitHandle),
    /// After a death or a wipe: the group rebuffs until this map time (ms).
    Rebuff { until_ms: u64 },
    /// The fight's loot window, until this map time (ms).
    Loot { until_ms: u64 },
    /// The route's authored wait before this pack (a patrol to let pass), until this map time (ms).
    RouteWait { until_ms: u64 },
    /// The ready check is out.
    ReadyCheck,
    /// A rogue is sapping one of the pack first.
    Sap,
    /// On the way to a route step's object (a door, the cannon), or using it.
    UseObject(UnitHandle),
    /// A door between the cleared route and the pack is shut.
    Door(UnitHandle),
    /// A patrol walks past the pull (or the patrolling pack is not near yet): wait it out.
    Patrol(UnitHandle),
    /// Somebody said `wait`.
    Held,
    /// Nothing: the pull is going out.
    Pulling,
    /// The route is cleared.
    Done,
}

impl core::fmt::Display for LeadWait {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            LeadWait::Walking => f.write_str("walking to the spot"),
            LeadWait::Straggler(unit) => write!(f, "waiting for 0x{unit:X} to catch up"),
            LeadWait::Dead(unit) => write!(f, "waiting for 0x{unit:X} to be rezzed / run back"),
            LeadWait::Away(unit) => write!(f, "waiting for 0x{unit:X} to come back in"),
            LeadWait::Health(unit) => write!(f, "waiting for 0x{unit:X}'s health"),
            LeadWait::Mana(unit) => write!(f, "waiting for 0x{unit:X}'s mana"),
            LeadWait::Seated(unit) => write!(f, "waiting for 0x{unit:X} to finish eating/drinking"),
            LeadWait::Sick(unit) => write!(f, "waiting out 0x{unit:X}'s resurrection sickness"),
            LeadWait::BrokenGear(unit) => write!(f, "0x{unit:X}'s gear is broken"),
            LeadWait::Rebuff { until_ms } => write!(f, "rebuffing until {until_ms}ms"),
            LeadWait::Loot { until_ms } => write!(f, "loot window until {until_ms}ms"),
            LeadWait::RouteWait { until_ms } => write!(f, "route wait until {until_ms}ms"),
            LeadWait::ReadyCheck => f.write_str("waiting for the ready check"),
            LeadWait::Sap => f.write_str("waiting for the sap"),
            LeadWait::UseObject(go) => write!(f, "using object 0x{go:X}"),
            LeadWait::Door(go) => write!(f, "waiting for door 0x{go:X} to open"),
            LeadWait::Patrol(unit) => write!(f, "waiting out patrol 0x{unit:X}"),
            LeadWait::Held => f.write_str("held (`wait`) until somebody says go"),
            LeadWait::Pulling => f.write_str("pulling"),
            LeadWait::Done => f.write_str("route cleared"),
        }
    }
}

/// A dead bot's order in a bot-led run (design §16 D27).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathOrder {
    /// A groupmate who can resurrect is up: stay a corpse and take the rez.
    WaitForRez,
    /// Nobody can rez: release, run back to the instance and walk in.
    Release,
}

/// Where a bot waits between pulls: behind `anchor` (the tank), in rank `index` of the group's line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldBehind {
    pub anchor: UnitHandle,
    pub index: u8,
    /// The way the group faces, radians: toward the next pack in a bot-led run, so "behind" is
    /// the side away from it. `None` faces the way the anchor faces (a human tank, who turns to
    /// the next pull). A leader walking back to a pull spot faces away from the pack it pulls —
    /// "behind" it by its own facing put the group between the tank and the pack.
    pub facing: Option<f32>,
}

impl HoldBehind {
    /// The way the line faces: [`Self::facing`], or the anchor's own `anchor_facing`.
    #[must_use]
    pub fn facing_or(&self, anchor_facing: f32) -> f32 {
        self.facing.unwrap_or(anchor_facing)
    }
}

/// The waiting spot for rank `index` behind an anchor at `(x, y)` facing `facing`: `distance`
/// yards straight back, and every other rank stepped three yards out to alternate sides (0, left,
/// right, further left, …) so the group stands in a line across the tank's back.
#[must_use]
pub fn hold_spot(x: f32, y: f32, facing: f32, distance: f32, index: u8) -> (f32, f32) {
    const STEP: f32 = 3.0;
    let back = facing + core::f32::consts::PI;
    let rank = crate::num::f32_from_u32(u32::from(index).div_ceil(2));
    let side = if index % 2 == 1 { 1.0 } else { -1.0 };
    let lateral = side * rank * STEP;
    let (bx, by) = (x + distance * back.cos(), y + distance * back.sin());
    let perp = facing + core::f32::consts::FRAC_PI_2;
    (bx + lateral * perp.cos(), by + lateral * perp.sin())
}

impl CoordinatorOrders {
    /// The gate on `target`, when the coordinator gates it for this bot.
    #[must_use]
    pub fn gate(&self, target: UnitHandle) -> Option<&ThreatGate> {
        self.gates.iter().find(|gate| gate.target == target)
    }

    /// Whether `target` is held for crowd control and not yet released.
    #[must_use]
    pub fn is_reserved(&self, target: UnitHandle) -> bool {
        self.cc_reserved.contains(&target) && !self.cc_released.contains(&target)
    }
}

/// Why the coordinator keeps this bot off a target right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackBlock {
    /// The tank has not yet got a safe lead on the mob (design D5).
    ThreatGate,
    /// The mob is held for crowd control (design D10).
    CcReserved,
    /// Nobody in the group is fighting the mob yet — the pull is the leader's (design D14).
    Unpulled,
}

/// Whether the coordinator's orders keep this bot (`me`) from attacking `target` right now.
///
/// Two things always outrank the orders: a player's explicit order on that very target
/// (`attack` / `pull` — the command primitives are the human's, D1), and self-preservation — a mob
/// whose victim is the bot is fought back whatever its gate says.
#[must_use]
pub fn attack_block<W: World + 'static>(
    settings: &BotSettings,
    me: UnitHandle,
    world: &W,
    target: UnitHandle,
) -> Option<AttackBlock> {
    if target == 0 {
        return None;
    }
    if settings.focus_commanded && settings.focus_target == Some(target) {
        return None;
    }
    let orders = &settings.coordinator;
    // Self-preservation — but a crowd-controlled mob is not attacking anyone, whatever its last
    // victim was: a hunter's trapped mob still "targets" the hunter it ran at.
    if world.unit_current_target(target) == me && !world.is_unit_cc(target) {
        return None;
    }
    // A skull on a held mob is the kill order overriding the CC (upstream's skull exception).
    if orders.is_reserved(target) && world.get_unit_with_raid_icon(8) != Some(target) {
        return Some(AttackBlock::CcReserved);
    }
    if orders.hold_pulls && !world.unit_in_combat(target) {
        return Some(AttackBlock::Unpulled);
    }
    orders
        .gate(target)
        .filter(|gate| !gate.open)
        .map(|_| AttackBlock::ThreatGate)
}

/// The threat cap (percent of the tank's threat) for an attacker standing `distance` yards from
/// the mob: the melee cap within [`MELEE_AGGRO_RANGE`], the ranged one beyond it. design: D5.
#[must_use]
pub fn threat_cap_pct(cfg: &Dungeon, distance: f32) -> u32 {
    if distance <= MELEE_AGGRO_RANGE {
        cfg.threat_cap_melee_pct
    } else {
        cfg.threat_cap_ranged_pct
    }
}

/// Whether `my` threat has reached the hold line under a tank holding `tank` threat: the cap for
/// the attacker's range, scaled by the configured margin. A tank with no threat yet gives no line
/// to measure against (the gate, not the throttle, keeps the DPS off such a mob).
#[must_use]
pub fn over_threat_line(cfg: &Dungeon, my: f32, tank: f32, distance: f32) -> bool {
    if tank <= 0.0 {
        return false;
    }
    let cap = crate::num::f32_from_u32(threat_cap_pct(cfg, distance)) / 100.0;
    let margin = crate::num::f32_from_u32(cfg.threat_cap_margin_pct) / 100.0;
    my >= tank * cap * margin
}

/// The DPS self-throttle (design D5): whether this bot must hold its damage on `target` because
/// its threat has reached the line under the tank holding that mob. Only an open gate throttles —
/// a closed one keeps the bot off entirely ([`attack_block`]). Self-preservation stays live: a bot
/// that has already pulled the mob onto itself keeps fighting it.
#[must_use]
pub fn threat_capped<W: World + 'static>(
    settings: &BotSettings,
    me: UnitHandle,
    world: &W,
    target: UnitHandle,
) -> bool {
    let Some(gate) = settings.coordinator.gate(target).filter(|gate| gate.open) else {
        return false;
    };
    if gate.tank == me || world.unit_current_target(target) == me {
        return false;
    }
    let cfg = &crate::config::get().dungeon;
    over_threat_line(
        cfg,
        world.get_unit_threat(target, me),
        world.get_unit_threat(target, gate.tank),
        world.unit_distance(target),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hold_line_stands_behind_the_anchor() {
        // Facing +x: rank 0 stands straight behind, ranks 1 and 2 step out to either side.
        let (x, y) = hold_spot(0.0, 0.0, 0.0, 8.0, 0);
        assert!((x + 8.0).abs() < 0.01 && y.abs() < 0.01);
        let (x1, y1) = hold_spot(0.0, 0.0, 0.0, 8.0, 1);
        let (x2, y2) = hold_spot(0.0, 0.0, 0.0, 8.0, 2);
        assert!((x1 + 8.0).abs() < 0.01 && (y1 - 3.0).abs() < 0.01);
        assert!((x2 + 8.0).abs() < 0.01 && (y2 + 3.0).abs() < 0.01);
    }

    #[test]
    fn each_cc_takes_its_creature_types() {
        assert!(CcKind::Polymorph.fits(HUMANOID) && CcKind::Polymorph.fits(BEAST));
        assert!(!CcKind::Polymorph.fits(UNDEAD));
        assert!(CcKind::ShackleUndead.fits(UNDEAD) && !CcKind::ShackleUndead.fits(HUMANOID));
        assert!(CcKind::Banish.fits(DEMON) && CcKind::Banish.fits(ELEMENTAL));
        assert!(CcKind::Hibernate.fits(DRAGONKIN) && !CcKind::Hibernate.fits(HUMANOID));
        assert!(CcKind::Sap.fits(HUMANOID) && !CcKind::Sap.fits(BEAST));
        assert!(!CcKind::Sap.works_in_combat() && CcKind::Polymorph.works_in_combat());
    }

    #[test]
    fn the_cap_is_110_in_melee_and_130_at_range() {
        let cfg = Dungeon::default();
        assert_eq!(threat_cap_pct(&cfg, 3.0), 110);
        assert_eq!(threat_cap_pct(&cfg, 25.0), 130);
    }

    #[test]
    fn the_hold_line_is_the_cap_times_the_margin() {
        let cfg = Dungeon::default();
        // Melee: 1000 × 1.10 × 0.90 = 990.
        assert!(!over_threat_line(&cfg, 989.0, 1_000.0, 3.0));
        assert!(over_threat_line(&cfg, 990.0, 1_000.0, 3.0));
        // Ranged: 1000 × 1.30 × 0.90 = 1170.
        assert!(!over_threat_line(&cfg, 1_100.0, 1_000.0, 25.0));
        assert!(over_threat_line(&cfg, 1_170.0, 1_000.0, 25.0));
        // No tank threat: nothing to measure against.
        assert!(!over_threat_line(&cfg, 5_000.0, 0.0, 3.0));
    }
}
