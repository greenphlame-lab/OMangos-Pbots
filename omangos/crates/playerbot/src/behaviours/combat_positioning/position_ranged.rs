//! RANGED: keep distance + close if too far.

use crate::bot::settings::StrategyFlags;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, retreat_dest};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::{Sel, Seq};
use playerbot_world::World;

/// Vanilla Hunter ranged minimum range is 8 yards; step back when closer than 9 yards.
const HUNTER_DEADZONE_YARDS: f32 = 9.0;
/// Comfortable shooting standoff (yards) when stepping out of the Hunter deadzone.
const HUNTER_STEPBACK_STANDOFF: f32 = 14.0;

/// The `position_ranged` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "position_ranged",
        placements: &[(Tree::CombatPositioning, 200)],
        build: |_| {
            Node::new(Sel!(ranged_subtree(), Bt::FaceTarget))
                .when(Bt::StrategyEnabled(StrategyFlags::RANGED))
        },
    }
}

/// Step a Hunter out of Vanilla's 8-yard ranged deadzone when it has a working ranged weapon +
/// ammo and the target is held by someone else (tank or pet), so it doesn't stand planted in melee
/// range unable to fire any shot.
fn hunter_deadzone_stepback<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.class != PlayerClass::Hunter || !ctx.is_ranged_or_healer() {
        return BtResult::Failure;
    }
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    if ctx.interface.unit_distance(target) >= HUNTER_DEADZONE_YARDS {
        return BtResult::Failure;
    }
    // Only back out when the mob is on the tank / pet / another player: if the mob is actively
    // chewing on the hunter itself, retreating would just kite it into other dungeon packs.
    if ctx.interface.unit_current_target(target) == ctx.bot_handle {
        return BtResult::Failure;
    }
    let Some((x, y, z)) = retreat_dest(ctx, target, HUNTER_STEPBACK_STANDOFF) else {
        return BtResult::Failure;
    };
    ctx.interface.auto_attack(false);
    if ctx.interface.move_to(x, y, z) {
        ctx.monitor(format_args!(
            "MOVE: HunterDeadzoneStepback -> backing to {HUNTER_STEPBACK_STANDOFF}y from 0x{target:X}"
        ));
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// Ranged combat positioning. Gated on the RANGED strategy flag. Behaviours: step a Hunter out of
/// its 8-yard deadzone when a tank or pet holds the mob, walk closer to clear an obstacle when
/// there's no line of sight, chase when too far to cast (> 30y). When in range WITH line of sight
/// it returns Failure so the caller falls through to `FaceTarget` (turn-only, no movement) and the
/// bot PLANTS to cast.
fn ranged_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::StrategyEnabled(StrategyFlags::RANGED),
        Sel!(
            Bt::Custom(BehaviorLeaf {
                label: "HunterDeadzoneStepback",
                handler: hunter_deadzone_stepback,
                display_text: None,
            }),
            // No line of sight → approach to CAST RANGE first (~18y), not all the
            // way to melee. A caster should "run until range and then attack",
            // not run onto the mob and stand there getting hit. Open terrain
            // (most quest mobs) gains LOS well before 18y, so the bot stops at
            // range and nukes.
            Seq!(Bt::TargetInLos.not(), Bt::CloseToTarget(18.0)),
            // Still no LOS even at 18y (a real obstacle: wall/cave) → close to
            // adjacent so it can clear the obstacle and cast.
            Seq!(Bt::TargetInLos.not(), Bt::CloseToTarget(5.0)),
            // In LOS but too far to cast → close to 30y, then hold and nuke.
            Bt::CloseToTarget(30.0),
        ),
    )
}
