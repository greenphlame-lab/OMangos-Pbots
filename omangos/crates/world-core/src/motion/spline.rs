//! The server-side movement spline: control points + an evaluation mode (linear or Catmull-Rom),
//! with arc-length parameterisation so a position can be read at any fraction `t ∈ [0, 1]` of the
//! whole path. The authoritative server position and the client both interpolate this same spline,
//! so they cannot drift — the property the bespoke `BotMove` shim lacked (see ADR 0011).
//!
//! upstream: `classic/src/game/Movement/spline.{h,cpp,impl.h}` [`Movement::Spline`].
//!
//! Both the non-cyclic path used by point/follow/chase/flee ground movement and the CYCLIC path a
//! `PATH_MOTION_TYPE` flyer loops forever ([`Spline::init_cyclic`]).

// The spline math indexes fixed 4-element basis arrays and construction-bounded point/length
// indices (the upstream `MANGOS_ASSERT(index >= index_lo && index < index_hi)` invariants hold by
// construction: `init` lays out `[virtual, controls.., virtual]` and every evaluator is reached
// only through `compute_index`, which clamps into `[index_lo, index_hi)`). A `.get()` rewrite would
// obscure the ported math for no safety gain. Same scoped allow as `transports.rs`/`trade.rs`.
#![expect(clippy::indexing_slicing)]

/// A 3-D point/vector in world space. A local type so the spline math is self-contained and pure;
/// the motion-master integration stage converts to/from the engine's `Position`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3 {
    /// West-east world coordinate.
    pub x: f32,
    /// South-north world coordinate.
    pub y: f32,
    /// Vertical (height) world coordinate.
    pub z: f32,
}

impl Vec3 {
    /// A point at `(x, y, z)`.
    #[must_use]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[must_use]
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    #[must_use]
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    #[must_use]
    fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[must_use]
    fn length(self) -> f32 {
        self.x
            .mul_add(self.x, self.y.mul_add(self.y, self.z * self.z))
            .sqrt()
    }

    /// `self + (o - self) * t` — the G3D `Vector3::lerp` the Catmull-Rom initializer uses to
    /// extrapolate the virtual endpoint (`lerp(.., -1)` reflects the first control backward).
    #[must_use]
    fn lerp(self, o: Self, t: f32) -> Self {
        self.add(o.sub(self).scale(t))
    }

    /// Straight-line distance between two points.
    #[must_use]
    pub fn distance(self, o: Self) -> f32 {
        self.sub(o).length()
    }
}

/// Sub-segments sampled when measuring a Catmull-Rom segment's arc length. upstream: the
/// `STEPS_PER_SEGMENT = 3` constant (Blizzard uses 2–3; the client uses 20).
const STEPS_PER_SEGMENT: u16 = 3;

/// The Catmull-Rom basis matrix (rows), `s_catmullRomCoeffs`. `weights = (t³,t²,t,1) · M`.
/// upstream: `spline.cpp`.
const CATMULL_ROM: [[f32; 4]; 4] = [
    [-0.5, 1.5, -1.5, 0.5],
    [1.0, -2.5, 2.0, -0.5],
    [-0.5, 0.0, 0.5, 0.0],
    [0.0, 1.0, 0.0, 0.0],
];

/// How the spline interpolates between control points. upstream: `SplineBase::EvaluationMode`
/// (the unused Bezier3 mode is omitted — no classic ground/flight mover emits it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluationMode {
    /// Straight segments between consecutive points (the navmesh-path case).
    Linear,
    /// A Catmull-Rom curve through the points (smoothed flight/long splines).
    CatmullRom,
}

/// The four-point basis weights for parameter `t`: `weights[j] = Σ_i tvec[i]·M[i][j]` with
/// `tvec = (t³, t², t, 1)`. upstream: `C_Evaluate` (G3D row-vector × matrix).
fn basis_weights(t: f32, matrix: &[[f32; 4]; 4]) -> [f32; 4] {
    let tvec = [t * t * t, t * t, t, 1.0];
    let mut w = [0.0f32; 4];
    for (j, wj) in w.iter_mut().enumerate() {
        *wj = (0..4).map(|i| tvec[i] * matrix[i][j]).sum();
    }
    w
}

/// The derivative basis weights: `tvec = (3t², 2t, 1, 0)`. upstream: `C_Evaluate_Derivative`.
fn derivative_weights(t: f32, matrix: &[[f32; 4]; 4]) -> [f32; 4] {
    let tvec = [3.0 * t * t, 2.0 * t, 1.0, 0.0];
    let mut w = [0.0f32; 4];
    for (j, wj) in w.iter_mut().enumerate() {
        *wj = (0..4).map(|i| tvec[i] * matrix[i][j]).sum();
    }
    w
}

/// Combine four control points by basis weights. upstream: the `result = Σ point[i]·weights[i]`
/// tail of `C_Evaluate`.
fn combine(p: [Vec3; 4], w: [f32; 4]) -> Vec3 {
    p[0].scale(w[0])
        .add(p[1].scale(w[1]))
        .add(p[2].scale(w[2]))
        .add(p[3].scale(w[3]))
}

/// A server movement spline. Build with [`Spline::init`], then [`Spline::init_lengths`] before
/// evaluating. upstream: `Movement::Spline<float>` over `SplineBase`.
#[derive(Clone, Debug)]
pub struct Spline {
    /// Control points, padded with the two virtual endpoints the Catmull-Rom evaluator needs.
    points: Vec<Vec3>,
    /// First/last valid segment index: segments run over `[index_lo, index_hi)`.
    index_lo: usize,
    index_hi: usize,
    mode: EvaluationMode,
    /// Cumulative arc length to each point (`lengths[index_lo] == 0`). Empty until `init_lengths`.
    lengths: Vec<f32>,
    /// The path closes back on itself: the final segment runs from the last control to the
    /// [`Spline::init_cyclic`] cycle point instead of ending. upstream: `SplineBase::cyclic`.
    cyclic: bool,
    /// Which control the closing segment re-joins the ring at (meaningless unless
    /// [`cyclic`](Self::cyclic)). upstream: the `cyclic_point` argument of `init_cyclic_spline`.
    cyclic_point: usize,
}

impl Spline {
    /// Initialise a non-cyclic spline from `controls` (≥ 2 points). Both modes use the Catmull-Rom
    /// padding the client's structure requires: the first virtual point reflects `controls[0]`
    /// backward, the trailing one duplicates the last control. upstream: `SplineBase::init_spline`
    /// → `InitCatmullRom` (the initializer table routes *both* modes through it).
    ///
    /// # Panics
    /// Panics if `controls` has fewer than two points (matching the upstream `MANGOS_ASSERT`).
    #[must_use]
    pub fn init(controls: &[Vec3], mode: EvaluationMode) -> Self {
        assert!(
            controls.len() >= 2,
            "a spline needs at least two control points"
        );
        let count = controls.len();
        // real_size = count + 2 (one virtual endpoint each side); controls land at [1, count].
        let mut points = vec![Vec3::new(0.0, 0.0, 0.0); count + 2];
        points[1..=count].copy_from_slice(controls);
        // upstream: points[0] = controls[0].lerp(controls[1], -1); points[high+1] = controls[last].
        points[0] = controls[0].lerp(controls[1], -1.0);
        points[count + 1] = controls[count - 1];
        Self {
            points,
            index_lo: 1,
            index_hi: count,
            mode,
            lengths: Vec::new(),
            cyclic: false,
            cyclic_point: 0,
        }
    }

    /// Initialise a CYCLIC spline from `controls` (≥ 2 points): the path closes, and the extra
    /// segment past the last control runs to `controls[cyclic_point]` — so a loop that was entered
    /// from an arbitrary starting position re-joins the ring at the right node rather than at the
    /// entry point.
    ///
    /// The cyclic padding differs from the open form in all three virtual points: the *leading*
    /// virtual point is the last control (a genuine wrap-around neighbour) when the cycle point is
    /// `0`, and the two *trailing* ones are `controls[cyclic_point]` and `controls[cyclic_point + 1]`
    /// — the ring's first two nodes, which the Catmull-Rom evaluator needs to curve smoothly THROUGH
    /// the seam instead of stopping dead at it. That extra trailing point is also why the cyclic
    /// point array is one longer than the open one, which is exactly the `- 4` vs `- 3` difference
    /// between the two wire bodies.
    ///
    /// `cyclic_point` is clamped so the second trailing point exists (`cyclic_point + 1 <=
    /// count - 1`). Upstream reads `controls[cyclic_point + 1]` unguarded, which walks off the end
    /// for a two-control cyclic path — see `docs/porting/UPSTREAM_BUGS.md`.
    ///
    /// upstream: `SplineBase::init_cyclic_spline` → `InitCatmullRom` (the `isCyclic` branch).
    ///
    /// # Panics
    /// Panics if `controls` has fewer than two points (matching the upstream `MANGOS_ASSERT`).
    #[must_use]
    pub fn init_cyclic(controls: &[Vec3], mode: EvaluationMode, cyclic_point: usize) -> Self {
        assert!(
            controls.len() >= 2,
            "a spline needs at least two control points"
        );
        let count = controls.len();
        let cyclic_point = cyclic_point.min(count - 2);
        // real_size = count + 3 (one virtual endpoint leading, TWO trailing); controls land at
        // [1, count]. upstream: `real_size = count + (1 + 2)`.
        let mut points = vec![Vec3::new(0.0, 0.0, 0.0); count + 3];
        points[1..=count].copy_from_slice(controls);
        points[0] = if cyclic_point == 0 {
            controls[count - 1]
        } else {
            controls[0].lerp(controls[1], -1.0)
        };
        points[count + 1] = controls[cyclic_point];
        points[count + 2] = controls[cyclic_point + 1];
        Self {
            points,
            index_lo: 1,
            // upstream: `index_hi = high_index + 1` — the closing segment is a real segment.
            index_hi: count + 1,
            mode,
            lengths: Vec::new(),
            cyclic: true,
            cyclic_point,
        }
    }

    /// Whether this spline closes back on itself. upstream: `SplineBase::isCyclic`.
    #[must_use]
    pub const fn is_cyclic(&self) -> bool {
        self.cyclic
    }

    /// The control the closing segment re-joins the ring at (`0` on a non-cyclic spline).
    /// upstream: the `cyclic_point` `init_cyclic_spline` was built with.
    #[must_use]
    pub const fn cyclic_point(&self) -> usize {
        self.cyclic_point
    }

    /// The interpolation mode. upstream: `SplineBase::mode()`.
    #[must_use]
    pub const fn mode(&self) -> EvaluationMode {
        self.mode
    }

    /// Position at segment `index`, fractional `u ∈ [0, 1]` along it. upstream:
    /// `SplineBase::evaluate_percent(Idx, u)`.
    #[must_use]
    pub fn evaluate_segment(&self, index: usize, u: f32) -> Vec3 {
        match self.mode {
            EvaluationMode::Linear => {
                let a = self.points[index];
                let b = self.points[index + 1];
                a.add(b.sub(a).scale(u))
            }
            // C_Evaluate(&points[index - 1], u): the four points [index-1 ..= index+2].
            EvaluationMode::CatmullRom => combine(
                [
                    self.points[index - 1],
                    self.points[index],
                    self.points[index + 1],
                    self.points[index + 2],
                ],
                basis_weights(u, &CATMULL_ROM),
            ),
        }
    }

    /// Tangent (un-normalised direction) at segment `index`, fractional `u`. upstream:
    /// `SplineBase::evaluate_derivative`.
    #[must_use]
    pub fn evaluate_derivative_segment(&self, index: usize, u: f32) -> Vec3 {
        match self.mode {
            EvaluationMode::Linear => self.points[index + 1].sub(self.points[index]),
            EvaluationMode::CatmullRom => combine(
                [
                    self.points[index - 1],
                    self.points[index],
                    self.points[index + 1],
                    self.points[index + 2],
                ],
                derivative_weights(u, &CATMULL_ROM),
            ),
        }
    }

    /// Arc length of segment `index`. Linear = chord length; Catmull-Rom = chord-sum over
    /// [`STEPS_PER_SEGMENT`] sub-samples. upstream: `SegLengthLinear` / `SegLengthCatmullRom`.
    #[must_use]
    pub fn segment_length(&self, index: usize) -> f32 {
        match self.mode {
            EvaluationMode::Linear => self.points[index].sub(self.points[index + 1]).length(),
            EvaluationMode::CatmullRom => {
                let mut cur = self.points[index];
                let mut total = 0.0;
                let steps = f32::from(STEPS_PER_SEGMENT);
                for i in 1..=STEPS_PER_SEGMENT {
                    let next = self.evaluate_segment(index, f32::from(i) / steps);
                    total += next.sub(cur).length();
                    cur = next;
                }
                total
            }
        }
    }

    /// Fill the cumulative-length table; required before [`Spline::evaluate`]. upstream:
    /// `Spline::initLengths`.
    pub fn init_lengths(&mut self) {
        let mut lengths = vec![0.0f32; self.index_hi + 1];
        let mut acc = 0.0;
        for i in self.index_lo..self.index_hi {
            acc += self.segment_length(i);
            lengths[i + 1] = acc;
        }
        self.lengths = lengths;
    }

    /// Every segment's arc length in traversal order — including a cyclic spline's closing segment.
    /// Fed to the wire's per-segment duration accumulate so the packet's duration is built from the
    /// same lengths the server cursor is. upstream: `SegLength(i)` over `[first(), last())`.
    pub fn segment_lengths(&self) -> impl Iterator<Item = f32> + '_ {
        (self.index_lo..self.index_hi).map(|i| self.segment_length(i))
    }

    /// Total spline length. upstream: `Spline::length()`.
    #[must_use]
    pub fn length(&self) -> f32 {
        self.lengths.get(self.index_hi).copied().unwrap_or(0.0)
    }

    /// The segment index containing arc length `len`, scanning forward. upstream:
    /// `Spline::computeIndexInBounds(length_type)`.
    fn index_in_bounds(&self, len: f32) -> usize {
        let mut i = self.index_lo;
        while i + 1 < self.index_hi && self.lengths[i + 1] < len {
            i += 1;
        }
        i
    }

    /// Resolve a whole-spline fraction `t ∈ [0, 1]` to `(segment index, fractional u)`. upstream:
    /// `Spline::computeIndex`.
    #[must_use]
    pub fn compute_index(&self, t: f32) -> (usize, f32) {
        let len = t.clamp(0.0, 1.0) * self.length();
        let index = self.index_in_bounds(len);
        let seg = self.lengths[index + 1] - self.lengths[index];
        let u = if seg > 0.0 {
            (len - self.lengths[index]) / seg
        } else {
            0.0
        };
        (index, u)
    }

    /// Position at whole-spline fraction `t ∈ [0, 1]`. upstream: `Spline::evaluate_percent(float t)`.
    #[must_use]
    pub fn evaluate(&self, t: f32) -> Vec3 {
        let (index, u) = self.compute_index(t);
        self.evaluate_segment(index, u)
    }

    /// Whether the spline holds no traversable segment. upstream: `SplineBase::empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index_lo == self.index_hi
    }

    /// How many real control points the spline carries (excluding the virtual padding points, and —
    /// on a cyclic spline — the closing segment that runs back into the ring).
    #[must_use]
    pub fn control_count(&self) -> usize {
        self.index_hi - self.index_lo + 1 - usize::from(self.cyclic)
    }

    /// The real control points, in order. upstream: `SplineBase::getPoints()` sliced to
    /// `[index_lo, index_lo + control_count)`.
    #[must_use]
    pub fn controls(&self) -> &[Vec3] {
        &self.points[self.index_lo..self.index_lo + self.control_count()]
    }

    /// The `i`-th real control point (`0` = the start). upstream: `SplineBase::getPoint(index_lo+i)`.
    #[must_use]
    pub fn control_point(&self, i: usize) -> Vec3 {
        self.points[self.index_lo + i]
    }

    /// The endpoint of the segment at points-array `index` — the next control point past the live
    /// cursor. `index` comes from [`Spline::compute_index`]; `index + 1 ≤ index_hi`, in bounds.
    /// upstream: `Spline::getPoint(point_Idx + 1)` (used by `MoveSpline::CurrentDestination`).
    #[must_use]
    pub fn segment_destination(&self, index: usize) -> Vec3 {
        self.points[index + 1]
    }

    /// Cumulative arc length to the `i`-th real control point (`0` at the start). Requires
    /// [`Spline::init_lengths`]. upstream: `Spline::length(index_lo + i)`.
    #[must_use]
    pub fn length_to_control(&self, i: usize) -> f32 {
        self.lengths.get(self.index_lo + i).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{EvaluationMode, Spline, Vec3};

    fn close(a: Vec3, b: Vec3) -> bool {
        a.sub(b).length() < 1e-3
    }

    #[test]
    fn linear_two_point_spline_reads_its_midpoint() {
        // Arrange: a 10-yard straight leg.
        let mut s = Spline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            EvaluationMode::Linear,
        );
        s.init_lengths();

        // Act
        let mid = s.evaluate(0.5);

        // Assert
        assert!(close(mid, Vec3::new(5.0, 0.0, 0.0)), "got {mid:?}");
    }

    #[test]
    fn linear_spline_length_sums_its_segments() {
        // Arrange: a 3-4-5 right-angle path (legs 3 and 4).
        let mut s = Spline::init(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(3.0, 0.0, 0.0),
                Vec3::new(3.0, 4.0, 0.0),
            ],
            EvaluationMode::Linear,
        );
        s.init_lengths();

        // Act / Assert
        assert!((s.length() - 7.0).abs() < 1e-3, "got {}", s.length());
    }

    #[test]
    fn linear_t_maps_across_the_corner() {
        // Arrange: legs of length 3 then 4 (total 7); t=0.5 → arc length 3.5, i.e. 0.5 yd up leg 2.
        let mut s = Spline::init(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(3.0, 0.0, 0.0),
                Vec3::new(3.0, 4.0, 0.0),
            ],
            EvaluationMode::Linear,
        );
        s.init_lengths();

        // Act
        let p = s.evaluate(0.5);

        // Assert: at the corner (3,0,0) plus 0.5 up the second leg.
        assert!(close(p, Vec3::new(3.0, 0.5, 0.0)), "got {p:?}");
    }

    #[test]
    fn catmull_rom_passes_through_its_control_points() {
        // Arrange: a curved 4-point path.
        let controls = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 5.0, 0.0),
            Vec3::new(20.0, -5.0, 0.0),
            Vec3::new(30.0, 0.0, 0.0),
        ];
        let s = Spline::init(&controls, EvaluationMode::CatmullRom);

        // Act / Assert: a Catmull-Rom segment starts on its control and ends on the next one.
        assert!(close(s.evaluate_segment(1, 0.0), controls[0]));
        assert!(close(s.evaluate_segment(1, 1.0), controls[1]));
        assert!(close(s.evaluate_segment(2, 1.0), controls[2]));
    }

    /// PIN. A cyclic spline carries ONE MORE segment than the open form — the closing one — and that
    /// segment runs from the last control back to `controls[cyclic_point]`, not to the path's own
    /// start. This is what makes a `PATH_MOTION_TYPE` flyer that entered its ring from an arbitrary
    /// spawn spot re-join the ring at the first real waypoint instead of flying back to the spot it
    /// launched from every lap.
    ///
    /// upstream: classic/src/game/Movement/spline.cpp `SplineBase::InitCatmullRom` (the `isCyclic`
    /// branch) + `init_cyclic_spline`
    #[test]
    fn a_cyclic_spline_closes_onto_its_cycle_point() {
        // Arrange: an entry point (0,0) then a triangular ring; cycle point 1 = the first ring node.
        let controls = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(10.0, 10.0, 0.0),
            Vec3::new(0.0, 10.0, 0.0),
        ];
        let mut s = Spline::init_cyclic(&controls, EvaluationMode::Linear, 1);
        s.init_lengths();

        // Assert: four real controls, but FIVE segments — the fifth closes onto controls[1].
        assert!(s.is_cyclic());
        assert_eq!(s.control_count(), 4);
        assert_eq!(s.controls(), &controls);
        assert!(close(s.evaluate_segment(4, 0.0), controls[3]));
        assert!(
            close(s.evaluate_segment(4, 1.0), controls[1]),
            "the closing segment re-joins the ring at the cycle point, got {:?}",
            s.evaluate_segment(4, 1.0)
        );
        // Total length = the three 10-yd legs through the controls + the closing diagonal from
        // (0,10) back to the cycle point (10,0), which is sqrt(200).
        let want = 10.0 + 10.0 + 10.0 + 200.0_f32.sqrt();
        assert!((s.length() - want).abs() < 1e-2, "got {}", s.length());
    }

    /// PIN. With `cyclic_point == 0` the LEADING virtual point is the last real control (a genuine
    /// wrap-around neighbour), not the backward extrapolation the open form uses — so the seam
    /// curves through instead of kinking. The trailing pair is `controls[0]`/`controls[1]`.
    ///
    /// upstream: classic/src/game/Movement/spline.cpp `SplineBase::InitCatmullRom`
    #[test]
    fn a_zero_cycle_point_wraps_the_leading_virtual_point() {
        // Arrange
        let controls = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(10.0, 10.0, 0.0),
        ];
        let s = Spline::init_cyclic(&controls, EvaluationMode::CatmullRom, 0);

        // Act / Assert: segment 1 starts on controls[0]; the closing segment ends on controls[0].
        assert!(close(s.evaluate_segment(1, 0.0), controls[0]));
        assert!(close(s.evaluate_segment(3, 1.0), controls[0]));
        // The open form's leading virtual point would be `2*c0 - c1 = (-10, 0, 0)`; the cyclic one
        // is the last control. Read it through the derivative at the ring's start, which differs.
        let open = Spline::init(&controls, EvaluationMode::CatmullRom);
        assert!(
            !close(
                s.evaluate_derivative_segment(1, 0.0),
                open.evaluate_derivative_segment(1, 0.0)
            ),
            "the wrapped leading point must change the tangent at the seam"
        );
    }
}
