//! How a [`World::chase`](crate::World::chase) request moves the bot.
//!
//! `chase(target, dist, angle)` is one call with three different movers behind it, and the native
//! world and the test mock must pick the same one — otherwise a behaviour tree that is green against
//! the mock walks a caster into melee on the live server (the bug this module exists to prevent:
//! the native front chase used to drop `dist` and install a contact `MoveChase` for every caller,
//! so `CloseToTarget(30)` and the 20-yard pull approach ran casters and hunters onto the mob). Both
//! sides therefore route the decision through [`plan_chase`].
//!
//! The three movers, by request shape:
//!
//! - **melee offset** (`angle != 0`, `dist <= MELEE_CHASE_MAX_DIST` — the behind/flank callers):
//!   out of melee reach, the contact pursuit first (upstream's "reach melee"); in reach, a point move
//!   to the spot `dist` off the target at `angle` from its facing (`SetBehindTargetAction`'s
//!   `MoveTo` behind the target). Never an offset FOLLOW: the follow generator holds while its owner
//!   swings at a victim (upstream `FollowMovementGenerator` is not a combat mover), so a rogue that
//!   had started its auto-attack from range stood rooted there, swinging at air, for the whole
//!   fight.
//! - **offset** (`angle != 0`, longer `dist`): an offset follow at `(dist, angle)`.
//! - **contact** (front, `dist <= MELEE_CHASE_MAX_DIST`): the melee pursuit. The native world
//!   installs a real `MoveChase`, which tracks a moving victim to melee contact.
//! - **standoff** (front, `dist > MELEE_CHASE_MAX_DIST`): a ranged approach. The bot walks along its
//!   own bearing to the target and stops `dist - CONTACT_DISTANCE` short of it, which is
//!   `ReachTargetAction`'s `chaseDist = range - contactDistance`. Inside that ring it does not move
//!   at all ([`ChasePlan::InRange`]).
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/ReachTargetActions.h
//! `ReachTargetAction::Execute` (`chaseDist = range - contactDistance`) →
//! classic/src/modules/PlayerBots/playerbot/strategy/actions/MovementActions.cpp
//! `MovementAction::ChaseTo` (the `MovePath` to the computed end point). Upstream's end point is
//! `bot + dir * min(distance, distanceToTarget)` — `distance` yards *toward* the target rather than
//! `distance` yards *from* it, so a caster 40 yards out "reaching" to 29.5 yards walks to 10.5; the
//! ring here stops it at the requested range instead (`docs/porting/UPSTREAM_BUGS.md`, "`ChaseTo`
//! walks the range toward the target").

use crate::BotPosition;

/// The longest front chase that is still a melee pursuit. Every melee caller asks for at most this
/// (`CloseToTarget(5)`, `StickToTarget(5)`, the front fallback of `MoveBehind`); anything longer is
/// a ranged approach. upstream: `ATTACK_DISTANCE` (5.0), the melee band `CloseToTarget(5)` mirrors.
pub const MELEE_CHASE_MAX_DIST: f32 = 5.0;

/// How far inside the requested range a standoff approach stops, so the bot lands *in* range rather
/// than on its edge. upstream: `sPlayerbotAIConfig.contactDistance` (`AiPlayerbot.ContactDistance`,
/// default 0.5).
pub const CONTACT_DISTANCE: f32 = 0.5;

/// Which mover a `chase(target, dist, angle)` request installs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChasePlan {
    /// Melee pursuit to contact — the native world's `MoveChase`.
    Contact,
    /// Offset follow at `dist` / `angle` around the target (behind / flank positioning).
    Offset {
        /// Requested distance from the target.
        dist: f32,
        /// Requested angle around the target, radians.
        angle: f32,
    },
    /// Walk to this point: on the bot's bearing to the target, `dist - CONTACT_DISTANCE` from it.
    Standoff {
        /// Destination x.
        x: f32,
        /// Destination y.
        y: f32,
        /// Destination z.
        z: f32,
    },
    /// A ranged approach whose bot is already inside the stop ring: no movement.
    InRange,
}

/// Decide how `chase(target, dist, angle)` moves a bot standing at `bot` toward a target at `target`,
/// `cur_dist` yards away (the caller's own [`World::unit_distance`](crate::World::unit_distance), so
/// the ring test agrees with the range test the behaviour tree just made). See the
/// [module docs](self) for the three movers.
#[must_use]
pub fn plan_chase(
    bot: &BotPosition,
    target: &BotPosition,
    cur_dist: f32,
    dist: f32,
    angle: f32,
) -> ChasePlan {
    if angle.abs() > f32::EPSILON {
        if dist > MELEE_CHASE_MAX_DIST {
            return ChasePlan::Offset { dist, angle };
        }
        if cur_dist > MELEE_CHASE_MAX_DIST {
            return ChasePlan::Contact;
        }
        let facing = target.o + angle;
        return ChasePlan::Standoff {
            x: facing.cos().mul_add(dist, target.x),
            y: facing.sin().mul_add(dist, target.y),
            z: target.z,
        };
    }
    if dist <= MELEE_CHASE_MAX_DIST {
        return ChasePlan::Contact;
    }
    let stop = dist - CONTACT_DISTANCE;
    if cur_dist <= stop {
        return ChasePlan::InRange;
    }
    // The stop point sits on the bot's own bearing from the target. Two coincident positions have no
    // bearing; any fixed one is as good as another there, and +x keeps the answer deterministic.
    let (dx, dy, dz) = (bot.x - target.x, bot.y - target.y, bot.z - target.z);
    let len = dz.mul_add(dz, dx.mul_add(dx, dy * dy)).sqrt();
    let (ux, uy, uz) = if len > f32::EPSILON {
        (dx / len, dy / len, dz / len)
    } else {
        (1.0, 0.0, 0.0)
    };
    ChasePlan::Standoff {
        x: ux.mul_add(stop, target.x),
        y: uy.mul_add(stop, target.y),
        z: uz.mul_add(stop, target.z),
    }
}

#[cfg(test)]
mod tests {
    use super::{CONTACT_DISTANCE, ChasePlan, plan_chase};
    use crate::BotPosition;

    fn at(x: f32, y: f32) -> BotPosition {
        BotPosition {
            x,
            y,
            ..BotPosition::default()
        }
    }

    #[test]
    fn a_ranged_front_chase_stops_at_the_requested_range_not_at_contact() {
        // Arrange: a caster 40 yards east of its target, asked to close to 30.
        let plan = plan_chase(&at(40.0, 0.0), &at(0.0, 0.0), 40.0, 30.0, 0.0);

        // Assert: it walks to 29.5 yards out on its own bearing — never onto the mob.
        let ChasePlan::Standoff { x, y, .. } = plan else {
            panic!("expected a standoff approach, got {plan:?}");
        };
        assert!((x - (30.0 - CONTACT_DISTANCE)).abs() < 1e-4, "x = {x}");
        assert!(y.abs() < 1e-4, "y = {y}");
    }

    #[test]
    fn a_ranged_front_chase_inside_the_ring_does_not_move() {
        assert_eq!(
            plan_chase(&at(25.0, 0.0), &at(0.0, 0.0), 25.0, 30.0, 0.0),
            ChasePlan::InRange
        );
    }

    #[test]
    fn a_melee_front_chase_is_a_contact_pursuit() {
        assert_eq!(
            plan_chase(&at(40.0, 0.0), &at(0.0, 0.0), 40.0, 5.0, 0.0),
            ChasePlan::Contact
        );
    }

    /// A rogue getting behind a mob 40 yards off first closes to melee — an offset follow would hold
    /// still the moment its swing starts (the follow generator yields to a melee victim).
    #[test]
    fn a_behind_chase_out_of_reach_closes_to_melee_first() {
        assert_eq!(
            plan_chase(
                &at(40.0, 0.0),
                &at(0.0, 0.0),
                40.0,
                2.0,
                core::f32::consts::PI
            ),
            ChasePlan::Contact
        );
    }

    /// In melee reach, getting behind is a point move to the spot behind the target's back.
    #[test]
    fn a_behind_chase_in_reach_walks_to_the_targets_back() {
        // The target faces +x (o = 0), so its back is at -x.
        let ChasePlan::Standoff { x, y, .. } = plan_chase(
            &at(0.0, 3.0),
            &at(0.0, 0.0),
            3.0,
            2.0,
            core::f32::consts::PI,
        ) else {
            panic!("expected a point move behind the target");
        };
        assert!((x + 2.0).abs() < 1e-4, "x = {x}");
        assert!(y.abs() < 1e-4, "y = {y}");
    }

    #[test]
    fn a_ranged_angled_chase_is_an_offset_follow() {
        assert_eq!(
            plan_chase(
                &at(40.0, 0.0),
                &at(0.0, 0.0),
                40.0,
                20.0,
                core::f32::consts::FRAC_PI_2
            ),
            ChasePlan::Offset {
                dist: 20.0,
                angle: core::f32::consts::FRAC_PI_2
            }
        );
    }
}
