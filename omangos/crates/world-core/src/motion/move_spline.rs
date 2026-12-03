//! The time cursor over a [`Spline`]: a point that travels the path at a constant speed, reporting
//! its position + orientation at any elapsed time, and signalling arrival. This is the server-side
//! authority the client mirrors — both interpolate the same spline, so they cannot drift.
//!
//! upstream: `classic/src/game/Movement/MoveSpline.{h,cpp}` [`Movement::MoveSpline`].
//!
//! Faithfulness note: CMaNGOS parameterises the spline by *time* (`Spline<int32>` of millisecond
//! timestamps) to support per-segment speed changes (falling/parabolic). For the constant-speed
//! ground case this port targets, time-fraction equals arc-length fraction, so the [`Spline`]'s
//! arc-length parameterisation drives the cursor identically (`length / velocity` is the duration,
//! and `evaluate(elapsed / duration)` is the position — the same result the old `advance_bot_moves`
//! computed by hand). The two non-constant-speed cases upstream carries are handled the same way it
//! does: a CYCLIC cursor ([`MoveSpline::init_cyclic`]) wraps its elapsed time instead of finishing,
//! and a FALLING cursor ([`MoveSpline::init_fall`]) keeps the spline for its `(x, y)` while driving
//! `z` off the closed-form free-fall curve. Parabolic (jump) splines have no classic producer.

// elapsed/duration arithmetic casts `diff_ms: u32` to `f32` seconds — millisecond counts are tiny
// (well within f32's 24-bit exact-integer range) and sub-millisecond precision is meaningless for a
// movement cursor. Scoped allow in the house style (cf. transports.rs/trade.rs).
#![expect(clippy::cast_precision_loss)]

use shared::ObjectGuid;

use super::spline::{EvaluationMode, Spline, Vec3};
use super::util::{compute_fall_elevation, compute_fall_time};

/// A position with a facing. upstream: `Movement::Location`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    /// World-space position.
    pub point: Vec3,
    /// Facing in radians (`atan2(dy, dx)`).
    pub orientation: f32,
}

/// What the mover faces. During travel it always faces its direction of motion (the spline tangent);
/// on arrival it can hold a fixed facing, face a world spot, or defer to a target unit. upstream:
/// the `MoveSplineFlag` final-facing bits (`Final_Angle`/`Final_Point`/`Final_Target`) + the
/// `Mask_Final_Facing` branch of `MoveSpline::ComputePosition`, and the `MonsterMoveType` byte
/// (`FacingAngle`/`FacingSpot`/`FacingTarget`) of `WriteCommonMonsterMovePart`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Facing {
    /// Face the direction of travel (and keep the arrival heading). The default — the
    /// `MonsterMoveNormal` wire type. upstream: the `default` (no-facing) branch.
    Tangent,
    /// Face this absolute angle (radians) once the path finishes. upstream: `Final_Angle` /
    /// `MonsterMoveFacingAngle` (`c.orientation = facing.angle`).
    Angle(f32),
    /// Face this world spot once the path finishes: the arrival orientation is
    /// `atan2(spot.y - pos.y, spot.x - pos.x)`. upstream: `Final_Point` / `MonsterMoveFacingSpot`.
    Spot(Vec3),
    /// Defer to a target unit's facing: the spline holds its travel tangent and the owning `Unit`
    /// applies the target facing separately. upstream: `Final_Target` / `MonsterMoveFacingTarget`
    /// (`ComputePosition` leaves orientation as-is for the target branch).
    Target(ObjectGuid),
}

/// The outcome of advancing the cursor a tick. upstream: the `MoveSpline::UpdateResult` bits this
/// port uses (`Result_None` / `Result_Arrived`); per-segment/cycle results arrive with cyclic splines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateResult {
    /// Still travelling the path.
    Moving,
    /// Reached the final point this tick (or already finalised).
    Arrived,
}

/// A constant-speed point travelling a [`Spline`]. Build with [`MoveSpline::init`], advance with
/// [`MoveSpline::update`] each tick, read [`MoveSpline::current_location`] for the live transform.
/// upstream: `Movement::MoveSpline`.
// The four flags are independent `MoveSplineFlag` bits (`runmode`, `done`, `falling`,
// `enter_cycle`) that upstream likewise keeps as separate one-bit fields of one word. Folding them
// into an enum would invent states the wire format does not have — `falling` and `enter_cycle` are
// orthogonal, and both are orthogonal to the gait.
#[expect(clippy::struct_excessive_bools)]
#[derive(Clone, Debug)]
pub struct MoveSpline {
    spline: Spline,
    /// Build speed in yards/second — needed to re-broadcast a leg in progress to a new observer.
    speed: f32,
    /// Total travel time (seconds) at the build speed: `length / velocity`.
    duration_s: f32,
    /// Time travelled so far (seconds), clamped to `duration_s`.
    elapsed_s: f32,
    facing: Facing,
    /// Walk vs run — carried for the wire packet (`MoveSplineFlag::Runmode`); consumed by the
    /// packet builder in the integration stage.
    walk: bool,
    done: bool,
    /// The cursor's `z` is driven by the free-fall curve rather than the spline's own interpolation
    /// (the spline still supplies `x`/`y`). upstream: `MoveSplineFlag::falling`.
    falling: bool,
    /// The spline's FIRST control is the spot the unit entered the ring from; it is erased once the
    /// first lap completes, so continuous laps do not keep flying back to it.
    /// upstream: `MoveSplineFlag::enter_cycle`.
    enter_cycle: bool,
    /// The controls lie in a transport's local frame: the mover is a passenger, and every location
    /// this cursor yields must be carried by the live deck before it means a world position.
    /// upstream: a spline launched while `Unit::GetTransport()` is set (`MoveSplineInit::Launch`
    /// converting `real_position` with `CalculatePassengerOffset`).
    on_transport: bool,
}

impl MoveSpline {
    /// Build a cursor over `controls` at `speed` (yards/second). `walk` selects the walk vs run wire
    /// flag; `facing` is the arrival heading. upstream: `MoveSpline::Initialize` + `init_spline` with
    /// the `CommonInitializer` (duration = `length / velocity`).
    ///
    /// # Panics
    /// Panics if `controls` has fewer than two points (via [`Spline::init`]).
    #[must_use]
    pub fn init(
        controls: &[Vec3],
        mode: EvaluationMode,
        speed: f32,
        facing: Facing,
        walk: bool,
    ) -> Self {
        let mut spline = Spline::init(controls, mode);
        spline.init_lengths();
        // upstream: computeDuration(length, velocity) = length / velocity, floored at a minimal tick.
        let duration_s = (spline.length() / speed.max(0.001)).max(0.001);
        Self {
            spline,
            speed,
            duration_s,
            elapsed_s: 0.0,
            facing,
            walk,
            done: false,
            falling: false,
            enter_cycle: false,
            on_transport: false,
        }
    }

    /// Build a CYCLIC cursor over `controls` at `speed` (yd/s): the path closes back on itself and
    /// the cursor never finishes — it wraps its elapsed time and flies the ring again.
    ///
    /// `controls[0]` is the unit's position at launch (upstream's `args.path[0] = real_position`)
    /// and `controls[1..]` the ring's nodes, so the cursor is built with `cyclic_point = 1` and
    /// `enter_cycle` set: the closing segment re-joins the ring at its FIRST node, and after one
    /// full lap the entry point is erased ([`MoveSpline::update`]) so later laps never fly back to
    /// the spawn spot. Requires at least three controls (an entry point plus two ring nodes).
    ///
    /// upstream: `MoveSplineInit::Launch` (`args.flags.enter_cycle = args.flags.cyclic`) +
    /// `MoveSpline::init_spline` (`cyclic_point = 1` when `enter_cycle`).
    ///
    /// # Panics
    /// Panics if `controls` has fewer than two points (via [`Spline::init_cyclic`]).
    #[must_use]
    pub fn init_cyclic(controls: &[Vec3], mode: EvaluationMode, speed: f32, walk: bool) -> Self {
        let mut spline = Spline::init_cyclic(controls, mode, 1);
        spline.init_lengths();
        let duration_s = (spline.length() / speed.max(0.001)).max(0.001);
        // Only a real entry-point cycle (`cyclic_point == 1`) has a first vertex to erase; a
        // two-control path is clamped to `cyclic_point == 0` and has none.
        let enter_cycle = spline.cyclic_point() == 1;
        Self {
            spline,
            speed,
            duration_s,
            elapsed_s: 0.0,
            facing: Facing::Tangent,
            walk,
            done: false,
            falling: false,
            enter_cycle,
            on_transport: false,
        }
    }

    /// Build a FALLING cursor: a straight drop from `from` to `to` whose duration is the free-fall
    /// time for that elevation, NOT `distance / speed`. While it runs, `z` comes from the closed-form
    /// fall curve (accelerating, then capped at terminal velocity) with `x`/`y` off the spline — the
    /// same split `MoveSpline::ComputePosition` makes for a `falling` spline.
    ///
    /// upstream: `MotionMaster::MoveFall` (`init.MoveTo(x, y, tz); init.SetFall()`) +
    /// `MoveSpline::init_spline`'s `FallInitializer` + `MoveSpline::computeFallElevation`.
    #[must_use]
    pub fn init_fall(from: Vec3, to: Vec3) -> Self {
        let controls = [from, to];
        let mut spline = Spline::init(&controls, EvaluationMode::Linear);
        spline.init_lengths();
        // upstream: `FallInitializer` — the segment timestamp is `computeFallTime(start.z - z, false)`
        // in seconds, so the whole (single-segment) spline's duration IS the fall time.
        let duration_s = compute_fall_time(from.z - to.z, false).max(0.001);
        Self {
            spline,
            // The nominal build speed a resync would re-broadcast at; the cursor itself is driven by
            // the fall curve, not by this.
            speed: (from.z - to.z).max(0.0) / duration_s,
            duration_s,
            elapsed_s: 0.0,
            facing: Facing::Tangent,
            walk: false,
            done: false,
            falling: true,
            enter_cycle: false,
            on_transport: false,
        }
    }

    /// Marks the cursor's controls as transport-local (see the field).
    #[must_use]
    pub fn on_transport(mut self) -> Self {
        self.on_transport = true;
        self
    }

    /// Whether the cursor's controls are transport-local.
    #[must_use]
    pub fn is_on_transport(&self) -> bool {
        self.on_transport
    }

    /// Advance the cursor by `diff_ms` milliseconds. upstream: `MoveSpline::updateState` /
    /// `_updateState` (the constant-speed path: accumulate elapsed, arrive at the final timestamp;
    /// the cyclic path: wrap `time_passed % Duration()` and never finalise).
    pub fn update(&mut self, diff_ms: u32) -> UpdateResult {
        if self.done {
            return UpdateResult::Arrived;
        }
        let elapsed = self.elapsed_s + diff_ms as f32 / 1000.0;
        if self.spline.is_cyclic() {
            // upstream: `point_Idx = spline.first(); time_passed = time_passed % Duration()`.
            self.elapsed_s = elapsed % self.duration_s;
            if elapsed >= self.duration_s && self.enter_cycle {
                self.leave_entry_cycle();
            }
            return UpdateResult::Moving;
        }
        self.elapsed_s = elapsed.min(self.duration_s);
        if self.elapsed_s >= self.duration_s {
            self.done = true;
            UpdateResult::Arrived
        } else {
            UpdateResult::Moving
        }
    }

    /// The first lap is over: erase the entry point (the position the unit was standing at when it
    /// joined the ring) and rebuild the spline as a pure loop over the ring's own nodes.
    ///
    /// The rebuilt cycle KEEPS the previous cycle's duration even though the path is now shorter —
    /// upstream reproduces that deliberately ("New cycle should preserve previous cycle's duration
    /// for some weird reason") by back-solving the velocity from a probe spline, because the client
    /// does the same. Preserving `duration_s` here IS that back-solve: the port parameterises by arc
    /// length, so the implied velocity is `length / duration_s`, which is exactly upstream's
    /// `tempSpline.Duration() / Duration()` ratio applied to the old velocity.
    ///
    /// upstream: `MoveSpline::_updateState`'s `splineflags.enter_cycle` block.
    fn leave_entry_cycle(&mut self) {
        self.enter_cycle = false;
        let ring: Vec<Vec3> = self.spline.controls().get(1..).unwrap_or_default().to_vec();
        if ring.len() < 2 {
            // Nothing left to loop over once the entry point goes — keep flying the ring as built.
            return;
        }
        let mut spline = Spline::init_cyclic(&ring, self.spline.mode(), 0);
        spline.init_lengths();
        self.speed = spline.length() / self.duration_s.max(0.001);
        self.spline = spline;
        self.elapsed_s = self.elapsed_s.min(self.duration_s);
    }

    /// The live position + facing. upstream: `MoveSpline::ComputePosition`.
    #[must_use]
    pub fn current_location(&self) -> Location {
        self.location_at(0)
    }

    /// The position + facing as if the cursor were advanced a further `diff_ms` milliseconds —
    /// computed without mutating it; `location_at(0)` is the live transform. A re-issued leg starts
    /// from the unit's *exact* interpolated position at the dispatch instant, but the cursor may
    /// have last been stepped up to a tick ago, so projecting it forward to "now" matches where the
    /// client currently renders the unit and avoids the backward snap a stale step would broadcast.
    /// upstream: `MoveSplineInit::Launch` reading `move_spline.ComputePosition()` at dispatch time.
    #[must_use]
    pub fn location_at(&self, diff_ms: u32) -> Location {
        let elapsed = if self.spline.is_cyclic() {
            (self.elapsed_s + diff_ms as f32 / 1000.0) % self.duration_s
        } else {
            (self.elapsed_s + diff_ms as f32 / 1000.0).min(self.duration_s)
        };
        let t = (elapsed / self.duration_s).clamp(0.0, 1.0);
        let (index, u) = self.spline.compute_index(t);
        let mut point = self.spline.evaluate_segment(index, u);
        // A falling cursor keeps the spline's (x, y) but takes its z from the free-fall curve,
        // floored at the drop's target height. upstream: `MoveSpline::computeFallElevation`.
        if self.falling {
            let start_z = self.spline.control_point(0).z;
            let final_z = self.final_destination().z;
            let z_now = start_z - compute_fall_elevation(elapsed);
            point.z = if z_now < final_z { final_z } else { z_now };
        }
        // The direction of travel — the default facing and the fallback for the target branch.
        // Normalized to `[0, 2π)` (`MapManager::NormalizeOrientation`), matching WoW 1.12's facing
        // convention so clients never receive negative radians.
        let tangent = || {
            let d = self.spline.evaluate_derivative_segment(index, u);
            d.y.atan2(d.x).rem_euclid(std::f32::consts::TAU)
        };
        // upstream: `ComputePosition` branches on `Mask_Final_Facing` only once the spline is
        // finished — `Final_Angle` holds the fixed angle, `Final_Point` faces the world spot
        // (`atan2(f.y - c.y, f.x - c.x)`), `Final_Target` is left on the tangent for the `Unit` to
        // override; an unfinished spline (or `Tangent`) always faces its direction of travel.
        let orientation = if self.done {
            match self.facing {
                Facing::Angle(angle) => angle.rem_euclid(std::f32::consts::TAU),
                Facing::Spot(spot) => (spot.y - point.y)
                    .atan2(spot.x - point.x)
                    .rem_euclid(std::f32::consts::TAU),
                Facing::Tangent | Facing::Target(_) => tangent(),
            }
        } else {
            tangent()
        };
        Location { point, orientation }
    }

    /// Whether the path is finished. upstream: `MoveSpline::Finalized`.
    #[must_use]
    pub fn finalized(&self) -> bool {
        self.done
    }

    /// Whether this is a walk (not run) spline — for the wire flag. upstream: `splineflags.runmode`.
    #[must_use]
    pub fn is_walk(&self) -> bool {
        self.walk
    }

    /// The total travel time in seconds. upstream: `MoveSpline::Duration` (in ms).
    #[must_use]
    pub fn duration_s(&self) -> f32 {
        self.duration_s
    }

    /// The path's final point — on a cyclic spline the LAST RING NODE, not the closing segment's
    /// end (which is the cycle point the ring re-joins at). upstream: `MoveSpline::FinalDestination`
    /// (`isCyclic() ? getPoint(last() - 1) : getPoint(last())`).
    #[must_use]
    pub fn final_destination(&self) -> Vec3 {
        if self.spline.is_cyclic() {
            let controls = self.spline.controls();
            return controls
                .last()
                .copied()
                .unwrap_or_else(|| Vec3::new(0.0, 0.0, 0.0));
        }
        self.spline.evaluate(1.0)
    }

    /// Every segment's arc length in traversal order (a cyclic cursor's closing segment included),
    /// so the wire packet's duration is accumulated from the same lengths this cursor uses.
    /// upstream: `Spline::SegLength` over `[first(), last())`.
    pub fn segment_lengths(&self) -> impl Iterator<Item = f32> + '_ {
        self.spline.segment_lengths()
    }

    /// Whether this cursor loops forever (it never reports `Arrived`).
    /// upstream: `MoveSpline::isCyclic`.
    #[must_use]
    pub fn is_cyclic(&self) -> bool {
        self.spline.is_cyclic()
    }

    /// The RING's nodes rotated so they start at the node the cursor is currently heading toward,
    /// for re-issuing a cyclic path that is already part-way round to a newly-sighting observer.
    /// `None` unless the cursor is cyclic.
    ///
    /// The entry control (the spot the unit joined the ring from) is excluded while it is still
    /// present: it is erased from every other client's copy after their first lap, so handing it to
    /// a late observer would leave that one client flying a detour the rest have dropped.
    ///
    /// upstream: `AbstractPathMovementGenerator::Initialize`'s cyclic branch, which rebuilds the
    /// spline as `[current position, path[m_pathIndex..], path[..m_pathIndex]]`.
    #[must_use]
    pub fn cycle_from_cursor(&self) -> Option<Vec<Vec3>> {
        if !self.spline.is_cyclic() {
            return None;
        }
        let controls = self.spline.controls();
        // The cursor sits on segment `index`, which runs `controls[index - 1]` → `controls[index]`
        // (`index_lo == 1`), so the node it is heading toward is `controls[index]` — wrapping to the
        // cycle point on the closing segment.
        let t = (self.elapsed_s / self.duration_s).clamp(0.0, 1.0);
        let (index, _u) = self.spline.compute_index(t);
        let next = if index >= controls.len() {
            self.spline.cyclic_point()
        } else {
            index
        };
        // While `enter_cycle` holds, `controls[0]` is the entry point, not a ring node.
        let first_ring = usize::from(self.enter_cycle);
        let next = next.max(first_ring);
        let mut out = Vec::with_capacity(controls.len());
        out.extend_from_slice(controls.get(next..).unwrap_or_default());
        out.extend_from_slice(controls.get(first_ring..next).unwrap_or_default());
        Some(out)
    }

    /// The endpoint of the segment the cursor is currently on — where a follower aims to predict a
    /// moving leader's path. Distinct from [`MoveSpline::final_destination`] (the path's end).
    /// upstream: `MoveSpline::CurrentDestination` = `spline.getPoint(point_Idx + 1)`.
    #[must_use]
    pub fn current_destination(&self) -> Vec3 {
        let t = (self.elapsed_s / self.duration_s).clamp(0.0, 1.0);
        let (index, _u) = self.spline.compute_index(t);
        self.spline.segment_destination(index)
    }

    /// Build speed in yards/second.
    #[must_use]
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// How far along the path the cursor has carried the unit so far, in yards: elapsed time at the
    /// build speed (the duration is `length / speed`). upstream: `MoveSpline::timePassed()` ×
    /// velocity.
    #[must_use]
    pub fn travelled_yards(&self) -> f32 {
        self.elapsed_s * self.speed
    }

    /// The route still ahead: the live position followed by every control point beyond it — used to
    /// hand a newly-sighted observer the leg in progress as a standalone `SMSG_MONSTER_MOVE` so the
    /// bot animates forward rather than parking until the next leg. `None` once the path is
    /// travelled or the remainder is a single point. upstream: a `MovementGenerator` resync to a new
    /// observer (mirrors the old `bot_path_remaining`).
    #[must_use]
    pub fn remaining_path(&self) -> Option<Vec<Vec3>> {
        // A cyclic path has no "remainder" — it never ends. Its resync goes through
        // [`MoveSpline::cycle_from_cursor`], which hands back the whole ring rotated to the cursor.
        if self.spline.is_cyclic() {
            return None;
        }
        let total = self.spline.length();
        let traveled = (self.elapsed_s / self.duration_s).clamp(0.0, 1.0) * total;
        if traveled >= total {
            return None;
        }
        let mut out = vec![self.current_location().point];
        // Boundary-exact `traveled` lands on a control that becomes the leading point; the strict
        // `>` excludes that same control, so it is never duplicated.
        for i in 0..self.spline.control_count() {
            if self.spline.length_to_control(i) > traveled {
                out.push(self.spline.control_point(i));
            }
        }
        (out.len() >= 2).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::spline::{EvaluationMode, Vec3};
    use super::{Facing, MoveSpline, UpdateResult};

    fn straight_10y_at_5() -> MoveSpline {
        MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            5.0,
            Facing::Tangent,
            false,
        )
    }

    #[test]
    fn constant_speed_reaches_the_midpoint_at_half_the_duration() {
        // Arrange: 10 yd at 5 yd/s → 2 s total; advance 1 s.
        let mut s = straight_10y_at_5();

        // Act
        let result = s.update(1_000);
        let here = s.current_location();

        // Assert
        assert_eq!(result, UpdateResult::Moving);
        assert!(
            here.point.distance(Vec3::new(5.0, 0.0, 0.0)) < 1e-2,
            "got {:?}",
            here.point
        );
    }

    #[test]
    fn location_at_projects_the_cursor_forward_without_mutating_it() {
        // Arrange: 10 yd at 5 yd/s → 2 s total; step 1 s in (live = 5 yd).
        let mut s = straight_10y_at_5();
        s.update(1_000);

        // Act: project a further 0.5 s (→ 7.5 yd) without stepping the cursor.
        let projected = s.location_at(500);

        // Assert: the projection is 7.5 yd along...
        assert!(
            projected.point.distance(Vec3::new(7.5, 0.0, 0.0)) < 1e-2,
            "got {:?}",
            projected.point
        );
        // ...and the cursor itself is untouched (still at the live 5 yd).
        assert!(
            s.current_location()
                .point
                .distance(Vec3::new(5.0, 0.0, 0.0))
                < 1e-2
        );
    }

    #[test]
    fn location_at_zero_is_the_live_transform() {
        // Arrange / Act: a leg mid-flight.
        let mut s = straight_10y_at_5();
        s.update(1_000);

        // Assert: `location_at(0)` reproduces `current_location` exactly (it delegates to it).
        let live = s.current_location();
        let at_zero = s.location_at(0);
        assert!(live.point.distance(at_zero.point) < f32::EPSILON);
        assert!((live.orientation - at_zero.orientation).abs() < f32::EPSILON);
    }

    #[test]
    fn the_cursor_arrives_at_the_final_timestamp() {
        // Arrange / Act: advance the full duration.
        let mut s = straight_10y_at_5();
        let result = s.update(2_000);

        // Assert
        assert_eq!(result, UpdateResult::Arrived);
        assert!(s.finalized());
        assert!(
            s.current_location()
                .point
                .distance(Vec3::new(10.0, 0.0, 0.0))
                < 1e-2
        );
    }

    #[test]
    fn it_faces_its_direction_of_travel() {
        // Arrange: a leg heading due north (+y) → orientation ~ +π/2.
        let mut s = MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 10.0, 0.0)],
            EvaluationMode::Linear,
            5.0,
            Facing::Tangent,
            false,
        );

        // Act
        s.update(1_000);

        // Assert
        assert!((s.current_location().orientation - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
    }

    #[test]
    fn remaining_path_starts_at_the_live_point_and_keeps_the_controls_ahead() {
        // Arrange: an L-path (10 east then 10 north), 20 yd at 5 yd/s = 4 s; 1.5 s in = 7.5 yd along
        // the first leg.
        let mut s = MoveSpline::init(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(10.0, 10.0, 0.0),
            ],
            EvaluationMode::Linear,
            5.0,
            Facing::Tangent,
            false,
        );
        s.update(1_500);

        // Act
        let remaining = s.remaining_path().expect("still travelling");

        // Assert: live point first, then the corner and the end (the passed start is dropped).
        assert_eq!(remaining.len(), 3);
        let first = *remaining.first().expect("non-empty");
        let last = *remaining.last().expect("non-empty");
        assert!(
            first.distance(Vec3::new(7.5, 0.0, 0.0)) < 1e-2,
            "got {first:?}"
        );
        assert!(last.distance(Vec3::new(10.0, 10.0, 0.0)) < 1e-2);

        // And once finished there is no leg to resend.
        s.update(3_000);
        assert!(s.remaining_path().is_none());
    }

    #[test]
    fn current_destination_tracks_the_live_segment_corner() {
        // Arrange: an L-path (10 east then 10 north), 20 yd at 5 yd/s = 4 s.
        let mut s = MoveSpline::init(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(10.0, 10.0, 0.0),
            ],
            EvaluationMode::Linear,
            5.0,
            Facing::Tangent,
            false,
        );

        // Act / Assert: 1.5 s in (mid first leg) the live segment ends at the corner...
        s.update(1_500);
        assert!(
            s.current_destination().distance(Vec3::new(10.0, 0.0, 0.0)) < 1e-2,
            "got {:?}",
            s.current_destination()
        );
        // ...while the whole-path end is always the final point.
        assert!(s.final_destination().distance(Vec3::new(10.0, 10.0, 0.0)) < 1e-2);

        // Cross into the second leg (2.5 s total): the live segment now ends at the path's end.
        s.update(1_000);
        assert!(
            s.current_destination().distance(Vec3::new(10.0, 10.0, 0.0)) < 1e-2,
            "got {:?}",
            s.current_destination()
        );
        assert!(s.final_destination().distance(Vec3::new(10.0, 10.0, 0.0)) < 1e-2);
    }

    #[test]
    fn a_fixed_arrival_facing_holds_on_finish() {
        // Arrange: face a fixed angle once the path ends.
        let mut s = MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            5.0,
            Facing::Angle(1.5),
            false,
        );

        // Act
        s.update(2_000);

        // Assert
        assert!((s.current_location().orientation - 1.5).abs() < 1e-6);
    }

    #[test]
    fn a_spot_arrival_facing_turns_to_face_the_world_point() {
        // Arrange: a leg heading due east that, on arrival at (10,0), should face a spot due north
        // of the endpoint → atan2(10 - 0, 10 - 10) = +π/2.
        let mut s = MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            5.0,
            Facing::Spot(Vec3::new(10.0, 10.0, 0.0)),
            false,
        );

        // While travelling it still faces its direction of motion (due east → 0 rad)...
        s.update(1_000);
        assert!(s.current_location().orientation.abs() < 1e-3);

        // ...and on arrival it turns to face the spot (due north → +π/2).
        s.update(1_000);
        assert!((s.current_location().orientation - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
    }

    #[test]
    fn a_target_arrival_facing_holds_the_travel_tangent() {
        // upstream: `Final_Target` leaves the spline orientation on the tangent (the owning Unit
        // applies the target facing separately), so the cursor reports its direction of travel even
        // once finished — a leg heading due north arrives facing +π/2.
        use shared::{HighGuid, ObjectGuid};
        let mut s = MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 10.0, 0.0)],
            EvaluationMode::Linear,
            5.0,
            Facing::Target(ObjectGuid::from_high_counter(HighGuid::Player, 7)),
            false,
        );

        // Act: run to the end.
        s.update(2_000);

        // Assert: still the travel tangent (+π/2), not a fixed angle.
        assert!(s.finalized());
        assert!((s.current_location().orientation - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
    }

    /// PIN. A cyclic cursor NEVER arrives: it wraps its elapsed time and keeps flying the ring.
    /// A non-cyclic cursor at the same duration would have finalised and frozen.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `MoveSpline::_updateState`'s
    /// `if (spline.isCyclic()) { point_Idx = spline.first(); time_passed = time_passed % Duration(); }`
    #[test]
    fn a_cyclic_cursor_wraps_instead_of_arriving() {
        // Arrange: entry at the origin then a 10-yd square ring, at 10 yd/s.
        // Segments: 0→(10,0) 10 yd, →(10,10) 10, →(0,10) 10, then the closing leg back to the CYCLE
        // POINT (10,0), i.e. the diagonal sqrt(200) ≈ 14.142. Total ≈ 44.142 yd → 4.4142 s.
        let mut s = MoveSpline::init_cyclic(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(10.0, 10.0, 0.0),
                Vec3::new(0.0, 10.0, 0.0),
            ],
            EvaluationMode::Linear,
            10.0,
            true,
        );
        assert!(s.is_cyclic());
        let lap_ms = 4_414_u32;

        // Act: two full laps' worth of time.
        assert_eq!(s.update(lap_ms), UpdateResult::Moving);
        assert!(!s.finalized(), "a cyclic cursor never finalises");
        assert_eq!(s.update(lap_ms), UpdateResult::Moving);
        assert!(!s.finalized());

        // Assert: it is back near the ring's start, not parked at a final point.
        let here = s.current_location().point;
        assert!(
            here.distance(Vec3::new(10.0, 0.0, 0.0)) < 1.0,
            "two laps land it back at the cycle point, got {here:?}"
        );
    }

    /// PIN. The ENTRY control — where the unit was standing when it joined the ring — is erased
    /// after the first lap, so later laps stay on the ring instead of flying back to the spawn spot
    /// forever. The rebuilt cycle KEEPS the first lap's duration even though the ring is shorter,
    /// which is what upstream back-solves a fresh velocity for so the client (which does the same
    /// erase off `Enter_Cycle`) stays in step.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `MoveSpline::_updateState`'s
    /// `splineflags.enter_cycle` block + `MoveSplineFlag.h` (`Enter_Cycle`)
    #[test]
    fn the_entry_point_is_erased_after_the_first_lap() {
        // Arrange: the entry sits far off the ring (100 yd away on -x) so a lap that still visits it
        // is unmistakable.
        let entry = Vec3::new(-100.0, 0.0, 0.0);
        let ring = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(10.0, 10.0, 0.0),
        ];
        let mut s = MoveSpline::init_cyclic(
            &[entry, ring[0], ring[1], ring[2]],
            EvaluationMode::Linear,
            10.0,
            true,
        );
        let lap_seconds = s.duration_s();

        // Act: run one full lap.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let one_lap = (lap_seconds * 1000.0).ceil() as u32;
        s.update(one_lap);

        // Assert: the entry point is gone from the ring, and the lap time is unchanged.
        let cycle = s.cycle_from_cursor().expect("cyclic");
        assert!(
            !cycle.iter().any(|p| p.distance(entry) < 1e-3),
            "the entry point must be erased after the first lap, got {cycle:?}"
        );
        assert_eq!(cycle.len(), 3, "only the three ring nodes remain");
        assert!(
            (s.duration_s() - lap_seconds).abs() < f32::EPSILON,
            "the rebuilt cycle preserves the previous cycle's duration"
        );

        // And a second lap never wanders back out to the entry point.
        for _ in 0..20 {
            s.update(one_lap / 20);
            let here = s.current_location().point;
            assert!(
                here.x > -1.0,
                "lap 2 stays on the ring (x >= 0), got {here:?}"
            );
        }
    }

    /// PIN. A falling cursor's duration is the FREE-FALL TIME for the drop — `computeFallTime`, not
    /// `distance / velocity` — and its z follows the acceleration curve rather than a straight
    /// interpolation: half-way through the fall it has covered only a QUARTER of the height (`½gt²`),
    /// where a linear drop would be at the midpoint.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `FallInitializer` +
    /// `MoveSpline::computeFallElevation`; `Movement/util.cpp` `computeFallTime`
    #[test]
    fn a_falling_cursor_follows_the_gravity_curve_not_a_linear_drop() {
        // Arrange: a 40 yd drop — inside the acceleration phase (terminal length is ~93.8 yd).
        let from = Vec3::new(5.0, 6.0, 100.0);
        let to = Vec3::new(5.0, 6.0, 60.0);
        let mut s = MoveSpline::init_fall(from, to);

        // The whole drop takes sqrt(2*40/g) = 2.0364 s.
        let want = crate::motion::util::compute_fall_time(40.0, false);
        assert!(
            (s.duration_s() - want).abs() < 1e-4,
            "duration is the fall time {want}, got {}",
            s.duration_s()
        );

        // Act: step to the half-way point in TIME.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let half_ms = (want * 500.0) as u32;
        s.update(half_ms);
        let here = s.current_location().point;

        // Assert: a quarter of the height covered (100 - 10 = 90), not the linear 80.
        assert!(
            (here.z - 90.0).abs() < 0.2,
            "half the fall TIME covers a quarter of the height (z≈90), got {}",
            here.z
        );
        assert!((here.x - 5.0).abs() < 1e-3 && (here.y - 6.0).abs() < 1e-3);

        // And it lands exactly on the ground when the duration expires, never below it.
        s.update(half_ms + 20);
        assert!(s.finalized());
        let landed = s.current_location().point;
        assert!(
            (landed.z - 60.0).abs() < 1e-3,
            "the drop lands on the ground, got {}",
            landed.z
        );
    }

    #[test]
    fn spline_orientation_is_normalized_into_zero_to_tau() {
        // Heading due south (-y) gives raw atan2 = -π/2; WoW 1.12 expects [0, 2π) = 3π/2.
        let s = MoveSpline::init(
            &[Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            7.0,
            Facing::Tangent,
            false,
        );
        let ori = s.current_location().orientation;
        assert!(
            (0.0..std::f32::consts::TAU).contains(&ori),
            "orientation must be in [0, 2π), got {ori}"
        );
        let want = 3.0 * std::f32::consts::FRAC_PI_2;
        assert!(
            (ori - want).abs() < 1e-3,
            "south heading should be 3π/2 ({want}), got {ori}"
        );
    }
}
