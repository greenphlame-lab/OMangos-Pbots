//! Behaviour-tree leaves that carry out the dungeon coordinator's standing orders
//! ([`crate::bot::coordination`]). The coordinator decides (design D1 — an input layer); these
//! leaves are the bot's own tree reading its orders and acting on them.

use playerbot_world::{MoveClass, SpellId, UnitHandle, World};

use crate::bot::coordination::{CcKind, CcOrder, STEALTH_RANKS};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;

/// How far out a caster closes to before putting its crowd control on (inside every CC's range).
const CC_CAST_RANGE: f32 = 25.0;
/// Beyond this a caster walks in before trying the cast at all.
const CC_APPROACH_RANGE: f32 = 28.0;
/// A rogue closes to this to Sap.
const SAP_RANGE: f32 = 4.0;
/// A laid Freezing Trap is fresh for this long (it arms for a minute; re-lay well inside that).
const TRAP_FRESH_MS: u64 = 30_000;

/// `Bt::CoordinatorCc` — keep this bot's crowd-control duty (design D10 / D14). The coordinator
/// assigned it a mob and a CC; while the CC holds with more than `cc_recast_before_ms` left the
/// leaf is transparent (`Failure`) and the bot fights on, otherwise it (re)applies the CC: casts it,
/// walking into range first; a hunter lays its Freezing Trap and brings the mob onto it; a rogue
/// stealths, closes and saps a mob not yet in the fight. Released or dead targets end the duty.
pub(crate) fn tick_coordinator_cc<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(order) = ctx.settings.coordinator.cc else {
        return ctx.fail_why("no crowd-control duty");
    };
    let target = order.target;
    if !ctx.interface.unit_is_alive(target)
        || ctx.settings.coordinator.cc_released.contains(&target)
    {
        return ctx.fail_why(format_args!(
            "CC duty on 0x{target:X} ended (dead / released)"
        ));
    }
    let recast_ms = crate::config::get().dungeon.cc_recast_before_ms;
    if let Some(left) = cc_remaining_ms(ctx, order).filter(|&left| left > recast_ms) {
        return ctx.fail_why(format_args!(
            "{} holds on 0x{target:X} ({left}ms left)",
            order.kind.verb()
        ));
    }
    ctx.why(format_args!(
        "(re)applying {} on 0x{target:X}",
        order.kind.verb()
    ));
    match order.kind {
        CcKind::Sap => sap(ctx, target),
        CcKind::FreezingTrap => trap(ctx, target),
        kind => cast_cc(ctx, kind, target),
    }
}

/// Milliseconds left on the CC holding `order.target` (`u32::MAX` for an aura without a duration),
/// or `None` when it is not held.
fn cc_remaining_ms<W: World + 'static>(ctx: &TickContext<'_, W>, order: CcOrder) -> Option<u32> {
    order
        .kind
        .auras()
        .iter()
        .filter_map(|&id| ctx.interface.get_aura(order.target, SpellId(id)))
        .map(|aura| {
            if aura.duration_ms == 0 {
                u32::MAX
            } else {
                aura.duration_ms
            }
        })
        .max()
}

/// Cast a ranged crowd control on `target`, walking into range (or line of sight) first.
fn cast_cc<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    kind: CcKind,
    target: UnitHandle,
) -> BtResult {
    if super::cast(ctx, kind.spell(), target) == BtResult::Success {
        ctx.monitor(format_args!("COORD: {} on 0x{target:X}", kind.verb()));
        return BtResult::Success;
    }
    if ctx.interface.unit_distance(target) > CC_APPROACH_RANGE || !ctx.interface.has_los(target) {
        approach(ctx, target, CC_CAST_RANGE);
        return BtResult::Running;
    }
    BtResult::Failure
}

/// Close on `target` to `dist` as coordinator positioning (it outranks combat positioning).
fn approach<W: World + 'static>(ctx: &mut TickContext<'_, W>, target: UnitHandle, dist: f32) {
    let prev = ctx.interface.movement_set_class(MoveClass::Coordinator);
    ctx.interface.chase(target, dist, 0.0);
    ctx.interface.movement_set_class(prev);
}

/// The hunter's Freezing Trap: lay it at its feet, then bring the mob onto it with a shot (unless
/// the mob is already coming for the hunter), and hold still on the trap until it springs.
fn trap<W: World + 'static>(ctx: &mut TickContext<'_, W>, target: UnitHandle) -> BtResult {
    let now = ctx.server_time_ms;
    let me = ctx.bot_handle;
    let fresh = ctx
        .blackboard
        .get_u64(Key::CcTrapLaidMs)
        .is_some_and(|at| now.saturating_sub(at) < TRAP_FRESH_MS);
    if !fresh {
        if super::cast(ctx, CcKind::FreezingTrap.spell(), me) == BtResult::Success {
            ctx.blackboard.set(Key::CcTrapLaidMs, Value::U64(now));
            ctx.monitor(format_args!("COORD: trap laid for 0x{target:X}"));
            return BtResult::Success;
        }
        return BtResult::Failure;
    }
    if ctx.interface.unit_current_target(target) != me {
        ctx.interface.auto_shoot(target);
    }
    let prev = ctx.interface.movement_set_class(MoveClass::Coordinator);
    ctx.interface.stop_moving();
    ctx.interface.movement_set_class(prev);
    BtResult::Success
}

/// The rogue's Sap — the pre-pull CC: stealth, close in, sap a mob nobody is fighting yet.
fn sap<W: World + 'static>(ctx: &mut TickContext<'_, W>, target: UnitHandle) -> BtResult {
    if ctx.interface.unit_in_combat(target) {
        return BtResult::Failure;
    }
    let me = ctx.bot_handle;
    let stealthed = STEALTH_RANKS
        .iter()
        .any(|&rank| ctx.interface.has_aura(me, rank));
    if !stealthed {
        let top = STEALTH_RANKS.last().copied().unwrap_or(SpellId(1784));
        return super::cast(ctx, top, me);
    }
    if ctx.interface.unit_distance(target) > SAP_RANGE {
        approach(ctx, target, 1.0);
        return BtResult::Running;
    }
    if super::cast(ctx, CcKind::Sap.spell(), target) == BtResult::Success {
        ctx.monitor(format_args!("COORD: sap on 0x{target:X}"));
        return BtResult::Success;
    }
    BtResult::Failure
}

/// `Bt::AttackReleasedCc` — the coordinator's post-pull order (design D14): once nothing else is
/// left the coordinator releases a crowd-controlled mob for the kill, and a skull mark on a
/// crowd-controlled mob overrides the CC (upstream's skull exception). Either one is engaged
/// through its CC — the only targets a bot ever opens on while they are crowd-controlled.
/// `Failure` (transparent) when there is none.
pub(crate) fn tick_attack_released_cc<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    let released = ctx
        .settings
        .coordinator
        .cc_released
        .iter()
        .copied()
        .find(|&unit| ctx.interface.unit_is_alive(unit));
    let skull = ctx
        .interface
        .get_unit_with_raid_icon(SKULL)
        .filter(|&unit| {
            ctx.interface.unit_is_alive(unit)
                && ctx.interface.is_unit_cc(unit)
                && ctx.interface.unit_in_combat(unit)
        });
    let Some(target) = released.or(skull) else {
        return BtResult::Failure;
    };
    if ctx.engage(target) {
        ctx.monitor(format_args!("COORD: breaking the CC on 0x{target:X}"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Raid icon 8 (1..=8 indexing).
const SKULL: u8 = 8;

/// A bot this close to its waiting spot is on it.
const HOLD_TOLERANCE: f32 = 3.0;
/// An anchor farther than this is not "here" — the bot follows normally instead of holding.
const HOLD_MAX_RANGE: f32 = 50.0;

/// `Bt::HoldBehindTank` — between pulls, wait in line behind the tank (design D14). Out of combat
/// the bot walks to its rank's spot behind the anchor and then holds it, both as coordinator
/// positioning, so the movement arbiter puts it above the formation follow: the group gathers at
/// the tank's back instead of crowding ahead into the next pack. Always `Failure`: the rest of the
/// world tree (buffs, eating, follow) still runs, it simply loses the movement.
pub(crate) fn tick_hold_behind_tank<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(hold) = ctx.settings.coordinator.hold_behind else {
        return ctx.fail_why("no hold-behind order");
    };
    if hold.anchor == ctx.bot_handle
        || !ctx.interface.unit_is_alive(hold.anchor)
        || ctx.interface.unit_distance(hold.anchor) > HOLD_MAX_RANGE
    {
        return ctx.fail_why(format_args!(
            "anchor 0x{:X} is me, dead or beyond {HOLD_MAX_RANGE:.0}y",
            hold.anchor
        ));
    }
    let anchor = ctx.interface.unit_position(hold.anchor);
    let (x, y) = walkable_hold_spot(ctx, &hold, &anchor);
    let me = ctx.self_pos();
    let prev = ctx.interface.movement_set_class(MoveClass::Coordinator);
    let off = (me.x - x).hypot(me.y - y);
    if off > HOLD_TOLERANCE {
        ctx.interface.move_to(x, y, anchor.z);
        ctx.why(format_args!(
            "walking to rank {} behind the tank ({off:.0}y off)",
            hold.index
        ));
    } else {
        ctx.interface.stop_moving();
        ctx.why(format_args!("holding rank {} behind the tank", hold.index));
    }
    ctx.interface.movement_set_class(prev);
    BtResult::Failure
}

/// The spot a hold-behind order puts the bot on: its rank's spot behind the anchor when the navmesh
/// routes there, else the first of straight behind, half as far behind, and the anchor's own spot
/// that it routes to. Not upstream's (D14 is ours): the line is laid out by geometry alone, and in
/// a mine passage a rank's spot lands inside the rock — live (R12) a rogue was sent to a spot past
/// the mesh's edge, walked into the rock where no floor lies under it, and the next move grounded it
/// on the map's terrain 245 yards overhead, where it stood for the rest of the run while the leader
/// waited for it. The choice is re-made only when the asked-for spot moves.
fn walkable_hold_spot<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    hold: &crate::bot::coordination::HoldBehind,
    anchor: &playerbot_world::BotPosition,
) -> (f32, f32) {
    use crate::engine::blackboard::{Key, Value};
    /// The asked-for spot moving less than this keeps the walkable one chosen for it.
    const RECHOOSE: f32 = 1.0;
    let distance = crate::config::get().dungeon.hold_distance;
    let facing = hold.facing_or(anchor.o);
    let spot = |d: f32, index: u8| {
        crate::bot::coordination::hold_spot(anchor.x, anchor.y, facing, d, index)
    };
    let asked = spot(distance, hold.index);
    if let (Some(was), Some(chosen)) = (
        ctx.blackboard.get_vec2(Key::HoldSpotAsked),
        ctx.blackboard.get_vec2(Key::HoldSpotChosen),
    ) && (was.0 - asked.0).hypot(was.1 - asked.1) < RECHOOSE
    {
        return chosen;
    }
    let chosen = [asked, spot(distance, 0), spot(distance / 2.0, 0)]
        .into_iter()
        .find(|&(x, y)| ctx.interface.nav_can_pathfind_to(x, y, anchor.z))
        .unwrap_or((anchor.x, anchor.y));
    ctx.blackboard
        .set(Key::HoldSpotAsked, Value::Vec2(asked.0, asked.1));
    ctx.blackboard
        .set(Key::HoldSpotChosen, Value::Vec2(chosen.0, chosen.1));
    chosen
}

/// A leader this close to its lead spot is on it.
const LEAD_TOLERANCE: f32 = 2.5;

/// `Bt::LeadTheWay` — the leading tank of a bot-led run (design §16 D27). The coordinator names a
/// spot (the next pack's pull spot, or the regroup spot after a death) and what it is waiting for
/// there; the tank walks to it and holds it, as coordinator positioning, so the movement arbiter
/// puts it above the follow that would drag it back to its master. The pull itself comes as a
/// `PullOrder`. The decision trace says what the leader is waiting for. Always `Failure`: the rest
/// of the world tree (buffs, eating) still runs, it simply loses the movement.
pub(crate) fn tick_lead_the_way<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(lead) = ctx.settings.coordinator.lead else {
        return ctx.fail_why("not leading");
    };
    let (x, y, z) = lead.at;
    let me = ctx.self_pos();
    let off = (me.x - x).hypot(me.y - y);
    let prev = ctx.interface.movement_set_class(MoveClass::Coordinator);
    if off > LEAD_TOLERANCE {
        ctx.interface.move_to(x, y, z);
        ctx.why(format_args!(
            "leading: walking to pack {}'s spot ({off:.0}y off) — {}",
            lead.pack, lead.waiting
        ));
    } else {
        ctx.interface.stop_moving();
        ctx.why(format_args!(
            "leading: at pack {} — {}",
            lead.pack, lead.waiting
        ));
    }
    ctx.interface.movement_set_class(prev);
    BtResult::Failure
}

/// `Bt::DungeonDeathOrder` — a dead bot in a bot-led run does what the coordinator says (design
/// §16 D27): with a groupmate up who can resurrect, it stays a corpse for the rez (`Success`, the
/// tick is claimed: no release, no corpse run); with none, it releases — the ghost then runs back
/// in (`Bt::RunBackToCorpse`). `Failure` without an order, or once released.
pub(crate) fn tick_dungeon_death_order<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    use crate::bot::coordination::DeathOrder;
    match ctx.settings.coordinator.death {
        None => ctx.fail_why("no death order"),
        Some(DeathOrder::WaitForRez) => {
            ctx.why("dead in a led run: waiting for a groupmate's rez");
            BtResult::Success
        }
        Some(DeathOrder::Release) => {
            if ctx.interface.release_spirit() {
                ctx.why("dead in a led run, nobody to rez: releasing to run back");
                BtResult::Success
            } else {
                ctx.fail_why("released already")
            }
        }
    }
}

/// `Bt::CoordinatorHold` — the combat pipeline's gate right after target selection (design D5).
///
/// While the coordinator holds the bot off the target it just chose — the tank has no safe lead
/// yet, or the bot's threat has reached its cap under the tank — the bot stops its swing and its
/// auto-shot and the rest of the pipeline (positioning, the rotation) does not run: `Failure`.
/// Self-preservation stays live: a bot that something is hitting turns on that attacker instead
/// and the pipeline carries on. `Success` (transparent) whenever nothing holds the bot.
pub(crate) fn tick_coordinator_hold<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(target) = ctx.current_target() else {
        ctx.why("no target — nothing to hold");
        return BtResult::Success;
    };
    if !ctx.coordinator_holds(target) {
        ctx.why(format_args!("no hold on 0x{target:X}"));
        return BtResult::Success;
    }
    if let Some(attacker) = attacker_on_me(ctx)
        && ctx.attack(attacker)
    {
        ctx.monitor(format_args!(
            "COORD: held off 0x{target:X} — fighting back 0x{attacker:X}"
        ));
        ctx.why(format_args!(
            "held off 0x{target:X} — fighting back 0x{attacker:X}"
        ));
        return BtResult::Success;
    }
    ctx.interface.auto_attack(false);
    ctx.interface.stop_auto_shoot();
    ctx.monitor(format_args!("COORD: holding on 0x{target:X}"));
    if ctx.tracing_decisions() {
        let why = hold_phrase(ctx, target);
        ctx.why(why);
    }
    // A healer is held off the mob only, never off its heals: the hold is transparent for it (D5),
    // the rest of the pipeline runs with the held mob read as no target. A failure here ends the
    // combat pipeline before the rotation, and a healer's heals ARE its rotation: a healer whose
    // selection was a held mob (`hold_pulls`: one of a pack not pulled yet, or a CC'd mob) healed
    // nobody, itself included, for as long as the selection stood.
    if ctx.role.is_heal() && !ctx.role.is_tank() {
        ctx.held_off.set(Some(target));
        ctx.pending_target.set(None);
        return BtResult::Success;
    }
    BtResult::Failure
}

/// Why the coordinator holds this bot off `target`, as a phrase for the decision trace (design
/// D32). Called only while tracing — it repeats [`TickContext::coordinator_holds`]'s reads.
fn hold_phrase<W: World + 'static>(ctx: &TickContext<'_, W>, target: UnitHandle) -> String {
    use crate::bot::coordination::{AttackBlock, attack_block, threat_capped};
    let iface = &*ctx.interface;
    match attack_block(ctx.settings, ctx.bot_handle, iface, target) {
        Some(AttackBlock::ThreatGate) => format!("threat gate shut on 0x{target:X}"),
        Some(AttackBlock::CcReserved) => format!("0x{target:X} is held for crowd control"),
        Some(AttackBlock::Unpulled) => format!("hold_pulls: 0x{target:X} not pulled yet"),
        None if threat_capped(ctx.settings, ctx.bot_handle, iface, target) => {
            format!("threat capped under the tank on 0x{target:X}")
        }
        None => format!("holding on 0x{target:X}"),
    }
}

/// A living mob whose victim is this bot — the one it fights back whatever the orders say.
fn attacker_on_me<W: World + 'static>(ctx: &TickContext<'_, W>) -> Option<UnitHandle> {
    let me = ctx.bot_handle;
    ctx.attackers.iter().copied().find(|&unit| {
        ctx.interface.unit_is_alive(unit)
            && ctx.interface.unit_current_target(unit) == me
            && ctx.interface.can_attack(unit)
    })
}

#[cfg(test)]
mod tests {
    use playerbot_world::{BotThreatEntry, MockEvent, MockUnit, MockWorld};

    use crate::bot::coordination::{CoordinatorOrders, ThreatGate};
    use crate::engine::bt::Bt;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;

    const ME: u64 = 1;
    const MOB: u64 = 42;
    const TANK: u64 = 7;

    fn mob(target: u64) -> MockUnit {
        MockUnit {
            is_alive: true,
            in_combat: true,
            health: 1_000,
            max_health: 1_000,
            current_target: target,
            ..MockUnit::default()
        }
    }

    /// A DPS bot that has picked `MOB` (on the tank) while the coordinator gates it.
    fn gated(open: bool, my_threat: f32, tank_threat: f32, distance: f32) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.current_target = MOB;
        owned.interface = MockWorld::builder()
            .unit(MOB, mob(TANK))
            .unit_distance(MOB, distance)
            .nearby_hostile(vec![MOB])
            .threat(
                MOB,
                vec![
                    BotThreatEntry {
                        unit: TANK,
                        threat: tank_threat,
                        ..BotThreatEntry::default()
                    },
                    BotThreatEntry {
                        unit: ME,
                        threat: my_threat,
                        ..BotThreatEntry::default()
                    },
                ],
            )
            .build();
        owned.settings.coordinator = CoordinatorOrders {
            gates: vec![ThreatGate {
                target: MOB,
                tank: TANK,
                open,
            }],
            ..CoordinatorOrders::default()
        };
        owned
    }

    /// D5: until the coordinator opens the gate, the DPS does not swing at the tank's mob.
    #[test]
    fn a_dps_holds_until_the_gate_opens() {
        let mut owned = gated(false, 0.0, 100.0, 3.0);
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Failure
        );
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(_))),
            "a held DPS must not attack"
        );
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::AutoAttack(false))
        );
    }

    /// A healer whose selection is a mob not pulled yet (`hold_pulls`) is held off the mob only:
    /// the pipeline goes on to its rotation — its heals — with the mob read as no target.
    #[test]
    fn a_healer_held_off_its_target_still_runs_its_heals() {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.current_target = MOB;
        owned.interface = MockWorld::builder()
            .unit(
                MOB,
                MockUnit {
                    in_combat: false,
                    current_target: 0,
                    ..mob(0)
                },
            )
            .unit_distance(MOB, 20.0)
            .nearby_hostile(vec![MOB])
            .build();
        owned.settings.coordinator = CoordinatorOrders {
            hold_pulls: true,
            ..CoordinatorOrders::default()
        };
        let mut ctx = owned.ctx();
        ctx.role = playerbot_world::BotRole::HEAL;
        assert_eq!(Bt::CoordinatorHold.tick(&mut ctx), BtResult::Success);
        assert_eq!(ctx.current_target(), None, "the held mob is no target");
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(_))),
            "a held healer must not attack"
        );
        // A DPS on the same mob is held: the pipeline stops.
        let mut ctx = owned.ctx();
        assert_eq!(Bt::CoordinatorHold.tick(&mut ctx), BtResult::Failure);
    }

    #[test]
    fn an_open_gate_lets_the_dps_attack() {
        let mut owned = gated(true, 0.0, 100.0, 3.0);
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Success
        );
    }

    /// The targeting step's swing is held too: `ctx.attack` on a gated mob only selects it.
    #[test]
    fn the_targeting_attack_only_selects_a_gated_mob() {
        let mut owned = gated(false, 0.0, 100.0, 3.0);
        assert!(owned.ctx().attack(MOB));
        let events = owned.interface.events();
        assert!(events.contains(&MockEvent::SelectTarget(MOB)));
        assert!(!events.contains(&MockEvent::Attack(MOB)));
    }

    /// D5 throttle: a melee DPS stops at 110% × margin of the tank's threat (990 of 1000).
    #[test]
    fn a_melee_dps_throttles_at_110_percent() {
        let mut below = gated(true, 980.0, 1_000.0, 3.0);
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut below.ctx()),
            BtResult::Success
        );
        let mut at = gated(true, 995.0, 1_000.0, 3.0);
        assert_eq!(Bt::CoordinatorHold.tick(&mut at.ctx()), BtResult::Failure);
    }

    /// D5 throttle: at range the line is 130% × margin (1170 of 1000) — 1100 is still fine.
    #[test]
    fn a_ranged_dps_throttles_at_130_percent() {
        let mut below = gated(true, 1_100.0, 1_000.0, 25.0);
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut below.ctx()),
            BtResult::Success
        );
        let mut at = gated(true, 1_180.0, 1_000.0, 25.0);
        assert_eq!(Bt::CoordinatorHold.tick(&mut at.ctx()), BtResult::Failure);
        assert!(at.interface.events().contains(&MockEvent::StopAutoShoot));
    }

    /// The throttle measures against the gate's tank, so a tank swap (a new `tank` in the gate)
    /// moves the line with it.
    #[test]
    fn the_throttle_follows_a_tank_swap() {
        const OFF_TANK: u64 = 8;
        let mut owned = gated(true, 995.0, 1_000.0, 3.0);
        owned.interface = MockWorld::builder()
            .unit(MOB, mob(OFF_TANK))
            .unit_distance(MOB, 3.0)
            .nearby_hostile(vec![MOB])
            .threat(
                MOB,
                vec![
                    BotThreatEntry {
                        unit: OFF_TANK,
                        threat: 3_000.0,
                        ..BotThreatEntry::default()
                    },
                    BotThreatEntry {
                        unit: TANK,
                        threat: 1_000.0,
                        ..BotThreatEntry::default()
                    },
                    BotThreatEntry {
                        unit: ME,
                        threat: 995.0,
                        ..BotThreatEntry::default()
                    },
                ],
            )
            .build();
        for gate in &mut owned.settings.coordinator.gates {
            gate.tank = OFF_TANK;
        }
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Success
        );
    }

    /// Self-preservation (D1): a mob hitting the bot is fought back whatever its gate says.
    #[test]
    fn a_held_dps_still_fights_what_is_hitting_it() {
        let mut owned = gated(false, 0.0, 100.0, 3.0);
        owned.interface = MockWorld::builder()
            .unit(MOB, mob(ME))
            .nearby_hostile(vec![MOB])
            .build();
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Success
        );
    }

    /// A held bot being hit by another mob turns on that attacker.
    #[test]
    fn a_held_dps_turns_on_its_attacker() {
        const BITER: u64 = 43;
        let mut owned = gated(false, 0.0, 100.0, 3.0);
        owned.attackers = vec![BITER];
        owned.interface = MockWorld::builder()
            .unit(MOB, mob(TANK))
            .unit(BITER, mob(ME))
            .nearby_hostile(vec![MOB, BITER])
            .build();
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Success
        );
        assert!(owned.interface.events().contains(&MockEvent::Attack(BITER)));
    }

    /// No orders, nothing held: the leaf is transparent outside a coordinated dungeon.
    #[test]
    fn without_orders_the_hold_is_transparent() {
        let mut owned = gated(false, 0.0, 100.0, 3.0);
        owned.settings.coordinator = CoordinatorOrders::default();
        assert_eq!(
            Bt::CoordinatorHold.tick(&mut owned.ctx()),
            BtResult::Success
        );
    }
}

#[cfg(test)]
mod cc_tests {
    use playerbot_world::{BotAuraInfo, MockEvent, MockUnit, MockWorld, SpellId};

    use crate::bot::coordination::{CcKind, CcOrder, CoordinatorOrders};

    use crate::engine::bt::Bt;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;

    const ADD: u64 = 50;
    const POLYMORPH: SpellId = SpellId(12_826);

    fn add() -> MockUnit {
        MockUnit {
            is_alive: true,
            in_combat: true,
            health: 1_000,
            max_health: 1_000,
            creature_type: 7,
            ..MockUnit::default()
        }
    }

    /// A mage with the duty to keep `ADD` sheeped, `remaining_ms` of Polymorph on it (`None` =
    /// not sheeped), 20 yards out.
    fn sheeper(remaining_ms: Option<u32>) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        let mut builder = MockWorld::builder()
            .unit(ADD, add())
            .unit_distance(ADD, 20.0)
            .nearby_hostile(vec![ADD]);
        if let Some(ms) = remaining_ms {
            builder = builder.aura(
                ADD,
                BotAuraInfo {
                    spell_id: POLYMORPH.0,
                    duration_ms: ms,
                    max_duration_ms: 50_000,
                    stacks: 1,
                    ..BotAuraInfo::default()
                },
            );
            builder = builder.crowd_controlled(ADD);
        }
        owned.interface = builder.can_cast_default(true).build();
        owned.settings.coordinator = CoordinatorOrders {
            directed: true,
            cc: Some(CcOrder {
                target: ADD,
                kind: CcKind::Polymorph,
            }),
            cc_reserved: vec![ADD],
            ..CoordinatorOrders::default()
        };
        owned
    }

    fn cast_poly(owned: &TestCtxOwned) -> bool {
        owned.interface.events().contains(&MockEvent::CastSpell {
            spell: POLYMORPH,
            target: ADD,
        })
    }

    /// D10: the assigned caster puts its CC on the mob.
    #[test]
    fn the_cc_bot_polymorphs_its_mob() {
        let mut owned = sheeper(None);
        assert_eq!(Bt::CoordinatorCc.tick(&mut owned.ctx()), BtResult::Success);
        assert!(cast_poly(&owned));
    }

    /// While the sheep holds, the duty is transparent; as it is about to run out it is renewed.
    #[test]
    fn the_cc_is_maintained_before_it_expires() {
        let mut holding = sheeper(Some(30_000));
        assert_eq!(
            Bt::CoordinatorCc.tick(&mut holding.ctx()),
            BtResult::Failure
        );
        assert!(!cast_poly(&holding));
        let mut expiring = sheeper(Some(2_000));
        assert_eq!(
            Bt::CoordinatorCc.tick(&mut expiring.ctx()),
            BtResult::Success
        );
        assert!(cast_poly(&expiring));
    }

    /// Released for the kill, the duty ends.
    #[test]
    fn a_released_mob_ends_the_duty() {
        let mut owned = sheeper(None);
        owned.settings.coordinator.cc_released = vec![ADD];
        assert_eq!(Bt::CoordinatorCc.tick(&mut owned.ctx()), BtResult::Failure);
        assert!(!cast_poly(&owned));
    }

    /// A held mob is never swung at — even one whose last victim is this bot (a CC'd mob attacks
    /// nobody) — until the coordinator releases it; then the bot engages it through the CC.
    #[test]
    fn a_ccd_mob_is_not_broken_until_the_coordinator_releases_it() {
        let mut owned = sheeper(Some(30_000));
        owned.settings.coordinator.cc = None;
        owned.interface.with_state(|s| {
            if let Some(unit) = s.units.get_mut(&ADD) {
                unit.current_target = 1;
            }
        });
        assert!(owned.ctx().coordinator_holds(ADD));
        assert_eq!(
            Bt::AttackReleasedCc.tick(&mut owned.ctx()),
            BtResult::Failure
        );

        owned.settings.coordinator.cc_released = vec![ADD];
        assert!(!owned.ctx().coordinator_holds(ADD));
        assert_eq!(
            Bt::AttackReleasedCc.tick(&mut owned.ctx()),
            BtResult::Success
        );
        assert!(owned.interface.events().contains(&MockEvent::Attack(ADD)));
    }

    /// Skull on a crowd-controlled mob is the kill order overriding the CC.
    #[test]
    fn skull_overrides_the_cc() {
        let mut owned = sheeper(Some(30_000));
        owned.settings.coordinator.cc = None;
        owned.snap.group_raid_target_icons[7] = ADD;
        assert!(!owned.ctx().coordinator_holds(ADD));
        assert_eq!(
            Bt::AttackReleasedCc.tick(&mut owned.ctx()),
            BtResult::Success
        );
    }
}

#[cfg(test)]
mod lead_tests {
    use playerbot_world::{BotPosition, MockEvent};

    use crate::bot::coordination::{CoordinatorOrders, DeathOrder, LeadOrder, LeadWait};
    use crate::engine::bt::Bt;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;

    /// A tank at the origin holding `order`.
    fn leader(order: Option<LeadOrder>) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.pos = BotPosition {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
            map_id: 36,
        };
        owned.settings.coordinator = CoordinatorOrders {
            directed: true,
            lead: order,
            ..CoordinatorOrders::default()
        };
        owned
    }

    fn order_at(x: f32, waiting: LeadWait) -> LeadOrder {
        LeadOrder {
            at: (x, 0.0, 0.0),
            pack: 1,
            waiting,
        }
    }

    /// D27: off its spot the leader walks there; on it, it holds still. Either way the leaf
    /// only claims the movement and falls through.
    #[test]
    fn the_leader_walks_to_its_spot_then_holds_it() {
        let mut far = leader(Some(order_at(20.0, LeadWait::Walking)));
        assert_eq!(Bt::LeadTheWay.tick(&mut far.ctx()), BtResult::Failure);
        assert!(far.interface.events().contains(&MockEvent::MoveTo {
            x: 20.0,
            y: 0.0,
            z: 0.0
        }));

        let mut there = leader(Some(order_at(1.0, LeadWait::Mana(11))));
        assert_eq!(Bt::LeadTheWay.tick(&mut there.ctx()), BtResult::Failure);
        let events = there.interface.events();
        assert!(events.contains(&MockEvent::StopMoving));
        assert!(!events.iter().any(|e| matches!(e, MockEvent::MoveTo { .. })));
    }

    /// Without a lead order the leaf does nothing.
    #[test]
    fn without_a_lead_order_nothing_moves() {
        let mut owned = leader(None);
        assert_eq!(Bt::LeadTheWay.tick(&mut owned.ctx()), BtResult::Failure);
        assert!(owned.interface.events().is_empty());
    }

    /// A dead bot in a dungeon death order.
    fn dead(order: Option<DeathOrder>) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = false;
        owned.settings.coordinator = CoordinatorOrders {
            directed: true,
            death: order,
            ..CoordinatorOrders::default()
        };
        owned
    }

    /// D27: told to release, the bot releases; told to wait for a rez, it claims the tick without
    /// releasing; with no order the leaf is transparent.
    #[test]
    fn a_dead_bot_releases_or_waits_as_ordered() {
        let mut release = dead(Some(DeathOrder::Release));
        assert_eq!(
            Bt::DungeonDeathOrder.tick(&mut release.ctx()),
            BtResult::Success
        );
        assert!(
            release
                .interface
                .events()
                .contains(&MockEvent::ReleaseSpirit)
        );

        let mut wait = dead(Some(DeathOrder::WaitForRez));
        assert_eq!(
            Bt::DungeonDeathOrder.tick(&mut wait.ctx()),
            BtResult::Success
        );
        assert!(!wait.interface.events().contains(&MockEvent::ReleaseSpirit));

        let mut none = dead(None);
        assert_eq!(
            Bt::DungeonDeathOrder.tick(&mut none.ctx()),
            BtResult::Failure
        );
        assert!(!none.interface.events().contains(&MockEvent::ReleaseSpirit));
    }
}
