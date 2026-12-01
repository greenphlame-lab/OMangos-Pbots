//! Big multi-map transports (boats, zeppelins): the keyframe clock that decides where a
//! transport is, when it pauses at docks, and when it crosses maps.
//!
//! upstream: classic/src/game/Maps/TransportMgr.cpp (`GenerateWaypoints`) +
//! classic/src/game/Entities/Transports.cpp (`Transport::Update`, `CalculateSegmentPos`).
//!
//! The 1.12 client animates `MO_TRANSPORT` objects itself from the same taxi path, so the
//! server never broadcasts positions while a transport sails — this module's job is keeping
//! the server's clock in step with that animation: the create block's path-progress
//! timestamp, dock pauses, passenger math, and the teleport frames between maps.

// The module is a 1:1 port of the reference's index-based spline/keyframe pipeline; the
// invariants (virtual endpoint padding, 1-based segment indexes, frame cursors wrapped by
// `% len`) are established at construction and asserted where upstream asserts.
#![expect(clippy::indexing_slicing)]

use std::ops::{Add, Mul, Sub};

/// One `TaxiPathNode.dbc` row, as the waypoint generator consumes it.
#[derive(Debug, Clone, Copy)]
pub struct PathNode {
    /// The map this node sits on.
    pub map: u32,
    /// World position.
    pub x: f32,
    /// World position.
    pub y: f32,
    /// World position.
    pub z: f32,
    /// upstream `actionFlag`: 1 = teleport to the next node, 2 = stop (dock) here.
    pub action_flag: u32,
    /// Seconds the transport waits at a stop node.
    pub delay: u32,
}

/// A point in the spline's space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
}

impl Vec3 {
    fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    /// `G3D::Vector3::lerp` — `self + (other - self) * t` (the generator uses negative `t`
    /// to extrapolate the virtual endpoints).
    fn lerp(self, other: Vec3, t: f32) -> Vec3 {
        self + (other - self) * t
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, rhs: Vec3) -> Vec3 {
        Vec3 {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
            z: self.z + rhs.z,
        }
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, rhs: Vec3) -> Vec3 {
        Vec3 {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
            z: self.z - rhs.z,
        }
    }
}

impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, rhs: f32) -> Vec3 {
        Vec3 {
            x: self.x * rhs,
            y: self.y * rhs,
            z: self.z * rhs,
        }
    }
}

/// The Catmull-Rom basis matrix, row-major. upstream: spline.cpp `s_catmullRomCoeffs`.
const CATMULL_ROM: [[f32; 4]; 4] = [
    [-0.5, 1.5, -1.5, 0.5],
    [1.0, -2.5, 2.0, -0.5],
    [-0.5, 0.0, 0.5, 0.0],
    [0.0, 1.0, 0.0, 0.0],
];

/// Arc-length sampling steps per segment. upstream: spline.h `STEPS_PER_SEGMENT`.
const STEPS_PER_SEGMENT: usize = 3;

/// `tvec * matrix` weights for position (`C_Evaluate`).
fn weights_at(t: f32) -> [f32; 4] {
    let tvec = [t * t * t, t * t, t, 1.0];
    weights(tvec)
}

/// `tvec * matrix` weights for the derivative (`C_Evaluate_Derivative`).
fn derivative_weights_at(t: f32) -> [f32; 4] {
    let tvec = [3.0 * t * t, 2.0 * t, 1.0, 0.0];
    weights(tvec)
}

fn weights(tvec: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = tvec
            .iter()
            .zip(&CATMULL_ROM)
            .map(|(&tv, row)| tv * row[i])
            .sum();
    }
    out
}

/// The client's Catmull-Rom spline over a run of path points, with cumulative arc lengths.
///
/// upstream: `Movement::SplineBase` (`ModeCatmullrom`, non-cyclic) as `TransportSpline`.
#[derive(Debug, Clone)]
pub struct CatmullRom {
    /// Control points padded with the virtual endpoints `InitCatmullRom` adds.
    points: Vec<Vec3>,
    /// Cumulative segment lengths, indexed like upstream's `lengths` (index space).
    lengths: Vec<f64>,
    index_lo: usize,
    index_hi: usize,
}

impl CatmullRom {
    /// `init_spline(controls, count, ModeCatmullrom)`: virtual head extrapolated past the
    /// first control, virtual tail duplicating the last.
    ///
    /// # Panics
    /// Panics if fewer than two controls are given (upstream asserts the same).
    #[must_use]
    pub fn new(controls: &[Vec3]) -> CatmullRom {
        assert!(controls.len() >= 2, "a spline needs at least two points");
        let count = controls.len();
        let mut points = Vec::with_capacity(count + 2);
        points.push(controls[0].lerp(controls[1], -1.0));
        points.extend_from_slice(controls);
        points.push(controls[count - 1]);
        let mut spline = CatmullRom {
            points,
            lengths: Vec::new(),
            index_lo: 1,
            index_hi: count,
        };
        spline.init_lengths();
        spline
    }

    /// `SplineRawInitializer`: the caller supplies the virtual endpoints itself (the
    /// orientation spline over the whole path).
    #[must_use]
    pub fn raw(points: Vec<Vec3>) -> CatmullRom {
        let hi = points.len() - 2;
        let mut spline = CatmullRom {
            points,
            lengths: Vec::new(),
            index_lo: 1,
            index_hi: hi,
        };
        spline.init_lengths();
        spline
    }

    /// First valid segment index.
    #[must_use]
    pub fn first(&self) -> usize {
        self.index_lo
    }

    /// One past the last valid segment index.
    #[must_use]
    pub fn last(&self) -> usize {
        self.index_hi
    }

    /// The interpolated position at `t ∈ [0, 1]` along segment `index`.
    ///
    /// upstream: `SplineBase::EvaluateCatmullRom`.
    #[must_use]
    pub fn evaluate_percent(&self, index: usize, t: f32) -> Vec3 {
        self.combine(index, weights_at(t))
    }

    /// The direction of travel at `t ∈ [0, 1]` along segment `index`.
    ///
    /// upstream: `SplineBase::EvaluateDerivativeCatmullRom`.
    #[must_use]
    pub fn evaluate_derivative(&self, index: usize, t: f32) -> Vec3 {
        self.combine(index, derivative_weights_at(t))
    }

    fn combine(&self, index: usize, weights: [f32; 4]) -> Vec3 {
        debug_assert!((self.index_lo..self.index_hi).contains(&index));
        let p = &self.points[index - 1..index + 3];
        p[0] * weights[0] + p[1] * weights[1] + p[2] * weights[2] + p[3] * weights[3]
    }

    /// The arc length of one segment, sampled at [`STEPS_PER_SEGMENT`] points.
    ///
    /// This is the reference's internal `double length` accumulator. `SegLengthCatmullRom`
    /// *returns* a `float`, so [`Self::init_lengths`] rounds the result before summing it —
    /// see the narrowing there.
    ///
    /// upstream: `SplineBase::SegLengthCatmullRom`.
    fn seg_length(&self, index: usize) -> f64 {
        let mut current = self.points[index];
        let mut length = 0.0_f64;
        for i in 1..=STEPS_PER_SEGMENT {
            #[expect(clippy::cast_precision_loss, reason = "tiny step counts")]
            let next = self.evaluate_percent(index, i as f32 / STEPS_PER_SEGMENT as f32);
            length += f64::from((next - current).length());
            current = next;
        }
        length
    }

    /// upstream: `SplineBase::initLengths` — cumulative lengths per index.
    ///
    /// `length += SegLength(i)` adds a `float` (the segment length, rounded on return from
    /// `SegLengthCatmullRom`) into the `length_type = double` running total, so each segment
    /// is narrowed to f32 BEFORE it joins the f64 sum. Accumulating the raw f64 is more
    /// accurate and diverges from the reference by a fraction of an f32 ulp per segment.
    fn init_lengths(&mut self) {
        self.lengths = vec![0.0; self.index_hi + 1];
        let mut total = 0.0;
        for i in self.index_lo..self.index_hi {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the reference's float return type IS the behaviour being ported"
            )]
            let segment = self.seg_length(i) as f32;
            total += f64::from(segment);
            self.lengths[i + 1] = total;
        }
    }

    /// The arc length between two indexes. upstream: `Spline::length(first, last)`.
    #[must_use]
    pub fn length_between(&self, first: usize, last: usize) -> f64 {
        self.lengths[last] - self.lengths[first]
    }
}

/// One waypoint of a generated transport path, with the times the clock runs on.
///
/// upstream: TransportMgr.h `KeyFrame`.
#[derive(Debug, Clone)]
pub struct KeyFrame {
    /// Segment index within this frame's spline (1-based, like upstream).
    pub index: usize,
    /// The taxi node this frame came from.
    pub node: PathNode,
    /// Facing along the path at this node (the create block's orientation).
    pub initial_orientation: f32,
    /// Distance travelled since the previous stop frame.
    pub dist_since_stop: f32,
    /// Distance left until the next stop frame.
    pub dist_until_stop: f32,
    /// Spline arc length from the previous frame.
    pub dist_from_prev: f32,
    /// Seconds since the segment's departure stop.
    pub time_from: f32,
    /// Seconds until the segment's arrival stop.
    pub time_to: f32,
    /// The transport teleports (possibly across maps) after this frame.
    pub teleport: bool,
    /// Path time (ms) the transport arrives at this frame.
    pub arrive_time: u32,
    /// Path time (ms) the transport departs this frame (later than arrival at stops).
    pub departure_time: u32,
    /// Which spline in [`TransportPath::splines`] this frame rides.
    pub spline: usize,
    /// The next frame's `dist_from_prev` (the divisor for segment progress).
    pub next_dist_from_prev: f32,
    /// The next frame's arrival time (ms).
    pub next_arrive_time: u32,
}

impl KeyFrame {
    fn new(node: PathNode) -> KeyFrame {
        KeyFrame {
            index: 0,
            node,
            initial_orientation: 0.0,
            dist_since_stop: -1.0,
            dist_until_stop: -1.0,
            dist_from_prev: -1.0,
            time_from: 0.0,
            time_to: 0.0,
            teleport: false,
            arrive_time: 0,
            departure_time: 0,
            spline: 0,
            next_dist_from_prev: 0.0,
            next_arrive_time: 0,
        }
    }

    /// upstream: `KeyFrame::IsStopFrame` — `actionFlag == 2` marks a dock.
    #[must_use]
    pub fn is_stop_frame(&self) -> bool {
        self.node.action_flag == 2
    }
}

/// A transport's generated path: keyframes with their timing, the per-leg splines, and the
/// full loop period.
///
/// upstream: TransportMgr.h `TransportTemplate`.
#[derive(Debug, Clone)]
pub struct TransportPath {
    /// The ordered keyframes (a closed loop; the last teleports back to the first).
    pub keyframes: Vec<KeyFrame>,
    /// The per-leg splines the keyframes index into.
    pub splines: Vec<CatmullRom>,
    /// Total loop time in ms (overridden by `transports.period` at load).
    pub path_time: u32,
    /// Seconds to reach cruise speed. upstream: `accelTime`.
    pub accel_time: f32,
    /// Distance covered while accelerating to cruise. upstream: `accelDist`.
    pub accel_dist: f32,
    /// Cruise speed (`gameobject_template.data1`).
    pub speed: f32,
    /// Acceleration (`gameobject_template.data2`).
    pub accel: f32,
    /// Every map the path touches.
    pub maps: Vec<u32>,
}

/// Builds the keyframe path from a taxi path. Returns `None` for degenerate paths (fewer
/// than two usable nodes), like upstream's `false`.
///
/// Four nodes is the reference's *effective* floor, not a stricter one: the keyframe loop runs
/// `1..size-1`, so 2 nodes yield no keyframe at all and trip `MANGOS_ASSERT(!keyFrames.empty())`,
/// and 3 nodes yield exactly one keyframe — whose per-leg spline loop (`for i in 1..keyFrames.size()`)
/// never runs, leaving `KeyFrame::Spline` at its `nullptr` ctor value for `Transport::Update` to
/// dereference. Only 4+ nodes produce the two keyframes a spline needs.
///
/// upstream: `TransportMgr::GenerateWaypoints` — kept step-for-step, including its quirks
/// (the first/last node are never keyframes; a map change eats the following node).
// One long pipeline matching the reference's phases; splitting would obscure the 1:1 mapping.
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn generate_waypoints(path: &[PathNode], speed: f32, accel: f32) -> Option<TransportPath> {
    const IN_MILLISECONDS: f32 = 1000.0;
    if path.len() < 4 {
        return None;
    }

    // The orientation spline runs over every node plus extrapolated endpoints.
    let mut all_points: Vec<Vec3> = path
        .iter()
        .map(|node| Vec3 {
            x: node.x,
            y: node.y,
            z: node.z,
        })
        .collect();
    let head = all_points[0].lerp(all_points[1], -0.2);
    let tail_1 = all_points[all_points.len() - 1].lerp(all_points[all_points.len() - 2], -0.2);
    let tail_2 = all_points[all_points.len() - 1].lerp(all_points[all_points.len() - 2], -1.0);
    all_points.insert(0, head);
    all_points.push(tail_1);
    all_points.push(tail_2);
    let orientation_spline = CatmullRom::raw(all_points);

    // Phase 1: pick the keyframes (interior nodes; teleports split legs).
    let mut keyframes: Vec<KeyFrame> = Vec::new();
    let mut spline_points: Vec<Vec3> = Vec::new();
    let mut maps: Vec<u32> = Vec::new();
    let mut map_change = false;
    for i in 1..path.len() - 1 {
        if map_change {
            map_change = false;
            continue;
        }
        let node = path[i];
        if i != path.len() - 1 && (node.action_flag & 1 != 0 || node.map != path[i + 1].map) {
            let last = keyframes.last_mut()?;
            last.teleport = true;
            map_change = true;
        } else {
            let mut frame = KeyFrame::new(node);
            let h = orientation_spline.evaluate_derivative(i + 1, 0.0);
            frame.initial_orientation =
                normalize_orientation(h.y.atan2(h.x) + std::f32::consts::PI);
            keyframes.push(frame);
            spline_points.push(Vec3 {
                x: node.x,
                y: node.y,
                z: node.z,
            });
            if !maps.contains(&node.map) {
                maps.push(node.map);
            }
        }
    }
    if keyframes.is_empty() {
        return None;
    }
    // Last to first is always a teleport, even on closed loops.
    let count = keyframes.len();
    keyframes[count - 1].teleport = true;

    let accel_dist = 0.5 * speed * speed / accel;
    let accel_time = speed / accel;

    let mut first_stop: i64 = -1;
    let mut last_stop: i64 = -1;
    keyframes[0].dist_from_prev = 0.0;
    keyframes[0].index = 1;
    if keyframes[0].is_stop_frame() {
        first_stop = 0;
        last_stop = 0;
    }

    // Phase 2: per-leg splines and inter-frame distances.
    let mut splines: Vec<CatmullRom> = Vec::new();
    let mut start = 0usize;
    for i in 1..count {
        if keyframes[i - 1].teleport || i + 1 == count {
            let extra = usize::from(!keyframes[i - 1].teleport);
            let spline = CatmullRom::new(&spline_points[start..i + extra]);
            let spline_id = splines.len();
            for j in start..i + extra {
                keyframes[j].index = j - start + 1;
                #[expect(clippy::cast_possible_truncation, reason = "yard-scale distances")]
                {
                    keyframes[j].dist_from_prev =
                        spline.length_between(j - start, j + 1 - start) as f32;
                }
                if j > 0 {
                    keyframes[j - 1].next_dist_from_prev = keyframes[j].dist_from_prev;
                }
                keyframes[j].spline = spline_id;
            }
            if keyframes[i - 1].teleport {
                keyframes[i].index = i - start + 1;
                keyframes[i].dist_from_prev = 0.0;
                keyframes[i - 1].next_dist_from_prev = 0.0;
                keyframes[i].spline = spline_id;
            }
            splines.push(spline);
            start = i;
        }
        if keyframes[i].is_stop_frame() {
            if first_stop == -1 {
                first_stop = i64::try_from(i).ok()?;
            }
            last_stop = i64::try_from(i).ok()?;
        }
    }
    keyframes[count - 1].next_dist_from_prev = keyframes[0].dist_from_prev;

    if first_stop == -1 || last_stop == -1 {
        first_stop = 0;
        last_stop = 0;
    }
    let first_stop = usize::try_from(first_stop).ok()?;
    let last_stop = usize::try_from(last_stop).ok()?;

    // Phase 3: distances to/from the nearest stops.
    let mut tmp_dist = 0.0_f32;
    for i in 0..count {
        let j = (i + last_stop) % count;
        if keyframes[j].is_stop_frame() || j == last_stop {
            tmp_dist = 0.0;
        } else {
            tmp_dist += keyframes[j].dist_from_prev;
        }
        keyframes[j].dist_since_stop = tmp_dist;
    }
    let mut tmp_dist = 0.0_f32;
    for i in (0..count).rev() {
        let j = (i + first_stop) % count;
        tmp_dist += keyframes[(j + 1) % count].dist_from_prev;
        keyframes[j].dist_until_stop = tmp_dist;
        if keyframes[j].is_stop_frame() || j == first_stop {
            tmp_dist = 0.0;
        }
    }

    // Phase 4: per-frame accel/brake/cruise times.
    for frame in &mut keyframes {
        let total_dist = frame.dist_since_stop + frame.dist_until_stop;
        if total_dist < 2.0 * accel_dist {
            // Won't reach full speed on this hop.
            if frame.dist_since_stop < frame.dist_until_stop {
                let segment_time =
                    2.0 * ((frame.dist_until_stop + frame.dist_since_stop) / accel).sqrt();
                frame.time_to = segment_time - (2.0 * frame.dist_since_stop / accel).sqrt();
            } else {
                frame.time_to = (2.0 * frame.dist_until_stop / accel).sqrt();
            }
        } else if frame.dist_since_stop < accel_dist {
            let segment_time = (frame.dist_until_stop + frame.dist_since_stop) / speed + accel_time;
            frame.time_to = segment_time - (2.0 * frame.dist_since_stop / accel).sqrt();
        } else if frame.dist_until_stop < accel_dist {
            frame.time_to = (2.0 * frame.dist_until_stop / accel).sqrt();
        } else {
            frame.time_to = (frame.dist_until_stop / speed) + (0.5 * speed / accel);
        }
    }

    // Phase 5: time_from out of time_to.
    let mut segment_time = 0.0_f32;
    for i in 0..count {
        let j = (i + last_stop) % count;
        if keyframes[j].is_stop_frame() || j == last_stop {
            segment_time = keyframes[j].time_to;
        }
        keyframes[j].time_from = segment_time - keyframes[j].time_to;
    }

    // Phase 6: absolute arrival/departure clocks.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "path times are positive and far inside u32 ms"
    )]
    {
        keyframes[0].arrive_time = 0;
        let mut cur_path_time = 0.0_f32;
        if keyframes[0].is_stop_frame() {
            cur_path_time = to_f32_seconds(keyframes[0].node.delay);
            keyframes[0].departure_time = (cur_path_time * IN_MILLISECONDS) as u32;
        }
        for i in 1..count {
            cur_path_time += keyframes[i - 1].time_to;
            if keyframes[i].is_stop_frame() {
                keyframes[i].arrive_time = (cur_path_time * IN_MILLISECONDS) as u32;
                keyframes[i - 1].next_arrive_time = keyframes[i].arrive_time;
                cur_path_time += to_f32_seconds(keyframes[i].node.delay);
                keyframes[i].departure_time = (cur_path_time * IN_MILLISECONDS) as u32;
            } else {
                cur_path_time -= keyframes[i].time_to;
                keyframes[i].arrive_time = (cur_path_time * IN_MILLISECONDS) as u32;
                keyframes[i - 1].next_arrive_time = keyframes[i].arrive_time;
                keyframes[i].departure_time = keyframes[i].arrive_time;
            }
        }
    }
    keyframes[count - 1].next_arrive_time = keyframes[count - 1].departure_time;
    let path_time = keyframes[count - 1].departure_time;

    Some(TransportPath {
        keyframes,
        splines,
        path_time,
        accel_time,
        accel_dist,
        speed,
        accel,
        maps,
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "dock delays are small second counts"
)]
fn to_f32_seconds(delay: u32) -> f32 {
    delay as f32
}

/// Wraps an angle into `[0, 2π)`. upstream: `MapManager::NormalizeOrientation`.
pub(crate) fn normalize_orientation(o: f32) -> f32 {
    o.rem_euclid(2.0 * std::f32::consts::PI)
}

/// The transport's current map and position, resolved cold from the timetable (a fresh
/// cursor fast-forwarded to `progress`) — the offline-rider login restore: the boat
/// sailed on while the player was offline, possibly to the other continent.
///
/// upstream: `Player::LoadFromDB`'s transport arm (`mapsUsed` picks the map it is on now).
#[must_use]
pub fn locate(spec: &TransportSpec, progress: u32) -> (u32, f32, f32, f32, f32) {
    let mut clock = TransportClock::default();
    let mut step = clock.advance(&spec.path, progress);
    for _ in 0..spec.path.keyframes.len() {
        let TransportStep::Teleport { .. } = step else {
            break;
        };
        step = clock.advance(&spec.path, progress);
    }
    match step {
        TransportStep::Moving {
            x,
            y,
            z,
            orientation,
            map,
        } => (map, x, y, z, orientation),
        TransportStep::Docked | TransportStep::Teleport { .. } => {
            let frame = clock.frame(&spec.path);
            (
                frame.node.map,
                frame.node.x,
                frame.node.y,
                frame.node.z,
                frame.initial_orientation,
            )
        }
    }
}

/// Where an elevator (a `GAMEOBJECT_TYPE_TRANSPORT`) stands `clock_ms` into the world clock: its
/// `TransportAnimation.dbc` path, wrapped by the loop length, interpolated between the nodes on
/// either side of that point, turned by the object's rotation quaternion, the y axis flipped, and
/// offset by its spawn (stationary) position. `None` when the path has no node pair around that
/// point (the loop's first instant, or a path with fewer than two stamps), which upstream leaves
/// the elevator where it was.
///
/// upstream: classic/src/game/Entities/Transports.cpp `ElevatorTransport::Update` (:454-488)
#[must_use]
pub fn elevator_position(
    path: &dbc::TransportAnimationPath,
    clock_ms: u32,
    rotation: [f32; 4],
    stationary: (f32, f32, f32),
) -> Option<Vec3> {
    if path.total_time == 0 {
        return None;
    }
    // `m_movementStarted` is never set for an elevator, so its progress is the bare map clock.
    let progress = clock_ms % path.total_time;
    let (next_time, next) = path.next_node(progress)?;
    let (prev_time, prev) = path.prev_node(progress)?;
    let prev = Vec3 {
        x: prev.0,
        y: prev.1,
        z: prev.2,
    };
    let next = Vec3 {
        x: next.0,
        y: next.1,
        z: next.2,
    };
    let local = if prev == next {
        prev
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "loop stamps are milliseconds, far below f32's integer range"
        )]
        let t = (progress - prev_time) as f32 / (next_time - prev_time) as f32;
        prev.lerp(next, t)
    };
    // `currentPos * rotation`: G3D converts the quaternion to its (unitized) `Matrix3` and
    // multiplies the row vector, `v * M`.
    let [qx, qy, qz, qw] = rotation;
    let norm = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    let (qx, qy, qz, qw) = if norm > 0.0 {
        (qx / norm, qy / norm, qz / norm, qw / norm)
    } else {
        (qx, qy, qz, qw)
    };
    let (xx, xy, xz, xw) = (2.0 * qx * qx, 2.0 * qx * qy, 2.0 * qx * qz, 2.0 * qx * qw);
    let (yy, yz, yw) = (2.0 * qy * qy, 2.0 * qy * qz, 2.0 * qy * qw);
    let (zz, zw) = (2.0 * qz * qz, 2.0 * qz * qw);
    let m = [
        [1.0 - yy - zz, xy - zw, xz + yw],
        [xy + zw, 1.0 - xx - zz, yz - xw],
        [xz - yw, yz + xw, 1.0 - xx - yy],
    ];
    let v = [local.x, local.y, local.z];
    let column = |c: usize| v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c];
    let (sx, sy, sz) = stationary;
    Some(Vec3 {
        x: column(0) + sx,
        // "magical sign flip but it works - vanilla/tbc only"
        y: -column(1) + sy,
        z: column(2) + sz,
    })
}

/// A passenger's world position from its deck-local offset and the transport's position.
///
/// upstream: `GenericTransport::CalculatePassengerPosition`.
#[must_use]
pub fn passenger_position(
    transport: (f32, f32, f32, f32),
    offset: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let (tx, ty, tz, to) = transport;
    let (ox, oy, oz, oo) = offset;
    let (sin, cos) = to.sin_cos();
    (
        ox.mul_add(cos, tx) - oy * sin,
        oy.mul_add(cos, ox.mul_add(sin, ty)),
        tz + oz,
        normalize_orientation(to + oo),
    )
}

/// The deck-local offset that places a passenger standing at `world` onto a transport whose deck is
/// at `transport` — the inverse of [`passenger_position`]. A server-driven boarder (a playerbot)
/// uses it to board where it stands; the returned offset feeds the bot's `ONTRANSPORT` ride state.
/// The offset orientation is `0` (the rider faces along the deck).
#[must_use]
pub fn board_offset(
    transport: (f32, f32, f32, f32),
    world: (f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let (tx, ty, tz, to) = transport;
    let (wx, wy, wz) = world;
    let (dx, dy) = (wx - tx, wy - ty);
    let (sin, cos) = to.sin_cos();
    // `passenger_position` rotates the offset by `+to`; the inverse rotates the world delta by `-to`.
    (
        dx.mul_add(cos, dy * sin),
        dy.mul_add(cos, -dx * sin),
        wz - tz,
        0.0,
    )
}

/// A world position and facing in a transport's local frame — the inverse of
/// [`passenger_position`]. Upstream divides through `cos + sin·tan`, which is the plain rotation by
/// `-to` written the long way; this writes it the short way.
///
/// upstream: `GenericTransport::CalculatePassengerOffset`
#[must_use]
pub fn passenger_offset(
    transport: (f32, f32, f32, f32),
    world: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let (x, y, z, _) = board_offset(transport, (world.0, world.1, world.2));
    (x, y, z, normalize_orientation(world.3 - transport.3))
}

/// One loaded transport: the gameobject identity plus its generated path.
#[derive(Debug)]
pub struct TransportSpec {
    /// `gameobject_template.entry` (also the `MO_TRANSPORT` guid counter, like upstream).
    pub entry: u32,
    /// The route's display name (`transports.name`).
    pub name: String,
    /// `gameobject_template.displayid`.
    pub display_id: u32,
    /// `gameobject_template.size`.
    pub size: f32,
    /// `gameobject_template.flags`.
    pub flags: u32,
    /// `gameobject_template.faction`.
    pub faction: u32,
    /// The generated keyframe path, its period overridden by `transports.period`.
    pub path: TransportPath,
}

/// Loads every `transports` row joined to its `GAMEOBJECT_TYPE_MO_TRANSPORT` template and
/// generates the keyframe paths. Rows whose taxi path cannot generate are logged and
/// skipped.
///
/// upstream: `MapManager::LoadTransports` + `TransportMgr::LoadTransportTemplates`.
///
/// # Errors
/// Returns [`crate::entities::LoadError`] if the query itself fails.
pub async fn load_transports(
    pool: &sqlx::PgPool,
    dbc: &dbc::Dbc,
) -> Result<Vec<TransportSpec>, crate::entities::LoadError> {
    let rows = sqlx::query!(
        r#"SELECT t.entry, t.name, t.period, g.displayid, g.size::real AS "size!", g.flags,
                  g.faction, g.data0, g.data1, g.data2
           FROM vanilla.transports t
           JOIN vanilla.gameobject_template g ON g.entry = t.entry AND g.type = 15"#,
    )
    .fetch_all(pool)
    .await?;
    let mut specs = Vec::with_capacity(rows.len());
    for row in rows {
        let entry = row.entry.unsigned_abs();
        let nodes: Vec<PathNode> = dbc
            .taxi_path_nodes(u32::try_from(row.data0.unsigned_abs()).unwrap_or(0))
            .into_iter()
            .map(|(map, x, y, z, action_flag, delay)| PathNode {
                map,
                x,
                y,
                z,
                action_flag,
                delay,
            })
            .collect();
        #[expect(clippy::cast_precision_loss, reason = "speeds are small integers")]
        let Some(mut path) = generate_waypoints(
            &nodes,
            row.data1.unsigned_abs() as f32,
            row.data2.unsigned_abs() as f32,
        ) else {
            tracing::warn!(entry, path = row.data0, "transport path failed to generate");
            continue;
        };
        // The DB period is authoritative over the computed loop time.
        // upstream: MapManager::LoadTransports (`transportTemplate->pathTime = period`).
        let period = row.period.unsigned_abs();
        path.path_time = period;
        if let Some(last) = path.keyframes.last_mut() {
            last.departure_time = period;
            last.next_arrive_time = period;
        }
        specs.push(TransportSpec {
            entry,
            name: row.name.unwrap_or_default().trim_end().to_owned(),
            display_id: row.displayid.unsigned_abs(),
            size: row.size,
            flags: u32::try_from(row.flags.unsigned_abs()).unwrap_or(0),
            faction: row.faction.unsigned_abs(),
            path,
        });
    }
    Ok(specs)
}

/// The world's transport timetable: the loaded specs plus the shared epoch every map task
/// derives path progress from. The schedule is a pure function of elapsed time, so map
/// tasks on both ends of a route agree on where a boat is without any cross-task message
/// (upstream instead moves one `Transport` object between maps).
#[derive(Debug)]
pub struct TransportSchedule {
    /// Every loaded transport route.
    pub specs: Vec<TransportSpec>,
    /// The shared clock origin (world start).
    pub epoch: std::time::Instant,
    /// The realm's flight-path junction points (`taxi_shortcuts`), read-only and shared by every
    /// map — the other half of the world's scheduled travel data, and what makes a chained taxi
    /// flight cross its interchanges at altitude.
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadTaxiShortcuts`
    pub taxi_shortcuts: crate::taxi::TaxiShortcutStore,
}

impl TransportSchedule {
    /// The nearest boarding dock ON `cur_map` of every transport whose route links `cur_map` to
    /// `dest_map`, nearest-first by planar distance to `bp_xy`. A dock is a stop keyframe
    /// (`action_flag == 2`, [`KeyFrame::is_stop_frame`]) on the current map — where the boat halts and
    /// a passenger can step aboard. A cross-continent follower picks the first of these it can route
    /// to. Empty means no loaded transport bridges the two maps with a dock on this one.
    #[must_use]
    pub fn linking_docks_nearest_first(
        &self,
        cur_map: u32,
        dest_map: u32,
        bp_xy: (f32, f32),
    ) -> Vec<(u32, (f32, f32, f32))> {
        fn dist2_sq(a: (f32, f32), b: (f32, f32)) -> f32 {
            (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
        }
        let mut docks: Vec<(u32, (f32, f32, f32))> = self
            .specs
            .iter()
            .filter(|spec| spec.path.maps.contains(&cur_map) && spec.path.maps.contains(&dest_map))
            .filter_map(|spec| {
                spec.path
                    .keyframes
                    .iter()
                    .filter(|kf| kf.node.map == cur_map && kf.is_stop_frame())
                    .map(|kf| &kf.node)
                    .min_by(|a, b| {
                        dist2_sq((a.x, a.y), bp_xy).total_cmp(&dist2_sq((b.x, b.y), bp_xy))
                    })
                    .map(|node| (spec.entry, (node.x, node.y, node.z)))
            })
            .collect();
        docks.sort_by(|(_, a), (_, b)| {
            dist2_sq((a.0, a.1), bp_xy).total_cmp(&dist2_sq((b.0, b.1), bp_xy))
        });
        docks
    }

    /// Path progress (ms into the loop) for `spec` right now — the frame-lookup form.
    #[must_use]
    pub fn progress(&self, spec: &TransportSpec) -> u32 {
        if spec.path.path_time == 0 {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "wrapped by the period, which is u32 ms"
        )]
        {
            (self.epoch.elapsed().as_millis() % u128::from(spec.path.path_time)) as u32
        }
    }

    /// The unwrapped elapsed clock (ms since world start) — what the create block's
    /// `UPDATEFLAG_TRANSPORT` carries. The client wraps by its OWN computed loop length,
    /// so sending a period-wrapped value would drift its animation away from the server
    /// a little more every loop. upstream: `GetPathProgress()` (continuous ms).
    #[must_use]
    pub fn elapsed_ms(&self) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "wraps at ~49 days, like the reference's GetCurrentMSTime"
        )]
        {
            self.epoch.elapsed().as_millis() as u32
        }
    }
}

/// What a clock tick concluded the transport is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportStep {
    /// Holding at a dock (or no movement this tick).
    Docked,
    /// Sailing: the new position and facing.
    Moving {
        /// World x.
        x: f32,
        /// World y.
        y: f32,
        /// World z.
        z: f32,
        /// Facing along the path.
        orientation: f32,
        /// The map the position is on (the current frame's map).
        map: u32,
    },
    /// Reached a teleport frame: jump to this node (possibly on another map).
    Teleport {
        /// The destination map.
        map: u32,
        /// World x.
        x: f32,
        /// World y.
        y: f32,
        /// World z.
        z: f32,
        /// Facing at the arrival node.
        orientation: f32,
    },
}

/// A live transport's clock: the current frame cursor over a [`TransportPath`].
///
/// upstream: `Transport` — `m_pathProgress`/`m_currentFrame` and `Update`.
#[derive(Debug)]
pub struct TransportClock {
    /// Index of the current frame.
    current: usize,
    /// Whether the transport is between frames (sailing) or holding.
    moving: bool,
}

impl Default for TransportClock {
    fn default() -> Self {
        TransportClock {
            current: 0,
            moving: true,
        }
    }
}

impl TransportClock {
    /// Advances to `path_progress` (ms since the loop origin, already wrapped by the
    /// period) and reports what the transport is doing.
    ///
    /// upstream: `Transport::Update` + `CalculateSegmentPos`.
    pub fn advance(&mut self, path: &TransportPath, path_progress: u32) -> TransportStep {
        loop {
            let frame = &path.keyframes[self.current];
            if path_progress >= frame.arrive_time && path_progress < frame.departure_time {
                self.moving = false;
                return TransportStep::Docked;
            }
            self.moving = true;
            if path_progress >= frame.departure_time && path_progress < frame.next_arrive_time {
                break;
            }
            // Move to the next waypoint.
            let next = (self.current + 1) % path.keyframes.len();
            let teleport = path.keyframes[self.current].teleport;
            self.current = next;
            if teleport {
                let node = &path.keyframes[next];
                return TransportStep::Teleport {
                    map: node.node.map,
                    x: node.node.x,
                    y: node.node.y,
                    z: node.node.z,
                    orientation: node.initial_orientation,
                };
            }
        }
        let frame = &path.keyframes[self.current];
        if path_progress == 0 {
            return TransportStep::Docked;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "ms path times are far inside f32"
        )]
        let t = self.segment_pos(path, path_progress as f32 * 0.001);
        let spline = &path.splines[frame.spline];
        let pos = spline.evaluate_percent(frame.index, t);
        let dir = spline.evaluate_derivative(frame.index, t);
        TransportStep::Moving {
            x: pos.x,
            y: pos.y,
            z: pos.z,
            orientation: normalize_orientation(dir.y.atan2(dir.x) + std::f32::consts::PI),
            map: frame.node.map,
        }
    }

    /// The keyframe the cursor currently sits on (its node holds the docked position/map).
    #[must_use]
    pub fn frame<'path>(&self, path: &'path TransportPath) -> &'path KeyFrame {
        &path.keyframes[self.current]
    }

    /// Progress (0–1) along the current segment, from the accel/brake physics.
    ///
    /// upstream: `Transport::CalculateSegmentPos`.
    fn segment_pos(&self, path: &TransportPath, now_seconds: f32) -> f32 {
        let frame = &path.keyframes[self.current];
        let speed = path.speed;
        let accel = path.accel;
        #[expect(
            clippy::cast_precision_loss,
            reason = "ms path times are far inside f32"
        )]
        let departure = frame.departure_time as f32 / 1000.0;
        let time_since_stop = frame.time_from + (now_seconds - departure);
        let time_until_stop = frame.time_to - (now_seconds - departure);
        let dist = |time: f32| {
            if time < path.accel_time {
                0.5 * accel * time * time
            } else {
                path.accel_dist + (time - path.accel_time) * speed
            }
        };
        let segment_pos = if time_since_stop < time_until_stop {
            dist(time_since_stop) - frame.dist_since_stop
        } else {
            frame.dist_until_stop - dist(time_until_stop)
        };
        segment_pos / frame.next_dist_from_prev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The elevator transform: the lerped node, turned by `v * Matrix3(q)`, y flipped, plus the
    /// spawn point. A 90° yaw quaternion takes local +x to world −y before the flip, +y after it.
    /// No node pair brackets the loop's first instant, so the lift is left where it was.
    ///
    /// upstream: classic/src/game/Entities/Transports.cpp `ElevatorTransport::Update` (:454-488);
    /// dep/g3dlite `Matrix3::Matrix3(const Quat&)`, `operator*(const Vector3&, const Matrix3&)`
    #[test]
    fn an_elevator_node_is_turned_flipped_and_placed() {
        let mut path = dbc::TransportAnimationPath::default();
        path.add_node(0, (0.0, 0.0, 0.0));
        path.add_node(1_000, (2.0, 0.0, 0.0));
        let half = std::f32::consts::FRAC_PI_4;
        let yaw_90 = [0.0, 0.0, half.sin(), half.cos()];
        let at = elevator_position(&path, 500, yaw_90, (10.0, 20.0, 30.0)).expect("mid-segment");
        assert!((at.x - 10.0).abs() < 1e-5, "x {}", at.x);
        assert!((at.y - 21.0).abs() < 1e-5, "y {}", at.y);
        assert!((at.z - 30.0).abs() < 1e-5, "z {}", at.z);
        assert_eq!(
            elevator_position(&path, 1_000, yaw_90, (10.0, 20.0, 30.0)),
            None,
            "progress 0 of the next lap has no previous node"
        );
    }

    #[test]
    #[ignore = "requires MANGOS_DATA_DIR (dbc)"]
    fn cross_continent_zeppelin_has_a_boarding_dock_on_each_continent() {
        // The Orgrimmar<->Undercity zeppelin (gameobject_template 164871, TaxiPath 302) links Kalimdor
        // (map 1) and Eastern Kingdoms (map 0). For `cross_continent_travel` to route a follower onto
        // it, keyframe generation must PRESERVE a stop node (`action_flag == 2`, `is_stop_frame`) on
        // BOTH continents — the raw path has one on each (Orgrimmar on map 1, Undercity on map 0). This
        // pins the boarding-dock detection the cross-continent follow depends on.
        let dir = std::env::var("MANGOS_DATA_DIR").expect("MANGOS_DATA_DIR");
        let dbc = dbc::Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("dbc load");
        let nodes: Vec<PathNode> = dbc
            .taxi_path_nodes(302)
            .into_iter()
            .map(|(map, x, y, z, action_flag, delay)| PathNode {
                map,
                x,
                y,
                z,
                action_flag,
                delay,
            })
            .collect();
        let path = generate_waypoints(&nodes, 100.0, 100.0).expect("waypoints generate");
        assert_eq!(path.maps, vec![1, 0], "the path spans Kalimdor then EK");
        let dock_on = |map: u32| {
            path.keyframes
                .iter()
                .any(|kf| kf.node.map == map && kf.is_stop_frame())
        };
        assert!(dock_on(1), "a Kalimdor (Orgrimmar) boarding dock survives");
        assert!(
            dock_on(0),
            "an Eastern Kingdoms (Undercity) boarding dock survives"
        );
    }

    /// Build a one-route schedule spanning `maps` with a stop dock at `dock` on `dock_map` plus a
    /// non-stop waypoint, for the dock-search test — no DB/dbc needed.
    fn schedule_with(
        entry: u32,
        maps: Vec<u32>,
        dock_map: u32,
        dock: (f32, f32, f32),
    ) -> TransportSchedule {
        let stop = KeyFrame::new(PathNode {
            map: dock_map,
            x: dock.0,
            y: dock.1,
            z: dock.2,
            action_flag: 2,
            delay: 0,
        });
        let cruising = KeyFrame::new(PathNode {
            map: dock_map,
            x: dock.0 + 500.0,
            y: dock.1,
            z: dock.2,
            action_flag: 0,
            delay: 0,
        });
        let path = TransportPath {
            keyframes: vec![stop, cruising],
            splines: Vec::new(),
            path_time: 1000,
            accel_time: 0.0,
            accel_dist: 0.0,
            speed: 1.0,
            accel: 0.0,
            maps,
        };
        TransportSchedule {
            specs: vec![TransportSpec {
                entry,
                name: "test".to_owned(),
                display_id: 0,
                size: 1.0,
                flags: 0,
                faction: 0,
                path,
            }],
            epoch: std::time::Instant::now(),
            taxi_shortcuts: crate::taxi::TaxiShortcutStore::default(),
        }
    }

    #[test]
    fn linking_docks_finds_the_dock_that_bridges_the_two_continents() {
        // A route from Kalimdor (1) to EK (0) with a dock on Kalimdor is a valid boarding point for a
        // bot on Kalimdor heading to EK. This is the query the off-thread follower now runs for REAL
        // (it used to get the intent placeholder `(0, None)` = "no dock" and give up).
        let sched = schedule_with(164_871, vec![1, 0], 1, (100.0, 200.0, 50.0));
        let docks = sched.linking_docks_nearest_first(1, 0, (0.0, 0.0));
        assert_eq!(
            docks,
            vec![(164_871, (100.0, 200.0, 50.0))],
            "the Kalimdor dock of the Kalimdor<->EK route is the boarding point"
        );
    }

    #[test]
    fn linking_docks_ignores_a_route_that_does_not_reach_the_destination() {
        // A purely intra-Kalimdor route (maps == [1]) must NOT be offered to a bot trying to reach EK,
        // and a route with no stop keyframe on the current map yields no dock.
        let intra = schedule_with(1, vec![1], 1, (10.0, 10.0, 0.0));
        assert!(
            intra
                .linking_docks_nearest_first(1, 0, (0.0, 0.0))
                .is_empty(),
            "a route that never touches the destination map is not a crossing"
        );
        let wrong_side = schedule_with(2, vec![1, 0], 0, (10.0, 10.0, 0.0));
        assert!(
            wrong_side
                .linking_docks_nearest_first(1, 0, (0.0, 0.0))
                .is_empty(),
            "a linking route whose only dock sits on the destination map offers no boarding here"
        );
    }

    #[test]
    fn board_offset_inverts_passenger_position() {
        // A deck at an arbitrary position/facing, and a rider standing somewhere in the world.
        let deck = (1234.5, -678.9, 42.0, 1.3);
        let world = (1240.0, -670.0, 44.5);
        // The offset that boards the rider where it stands must round-trip back to that world spot.
        let offset = board_offset(deck, world);
        let (px, py, pz, _po) = passenger_position(deck, offset);
        assert!((px - world.0).abs() < 1e-2, "x: {px} vs {}", world.0);
        assert!((py - world.1).abs() < 1e-2, "y: {py} vs {}", world.1);
        assert!((pz - world.2).abs() < 1e-2, "z: {pz} vs {}", world.2);
    }

    /// A square loop on one map: two docks, no teleport mid-path.
    fn square_path() -> Vec<PathNode> {
        let corner = |x: f32, y: f32, action_flag: u32, delay: u32| PathNode {
            map: 0,
            x,
            y,
            z: 0.0,
            action_flag,
            delay,
        };
        vec![
            corner(0.0, 0.0, 2, 5),
            corner(100.0, 0.0, 0, 0),
            corner(200.0, 0.0, 0, 0),
            corner(200.0, 100.0, 0, 0),
            corner(200.0, 200.0, 2, 5),
            corner(100.0, 200.0, 0, 0),
            corner(0.0, 200.0, 0, 0),
            corner(0.0, 100.0, 0, 0),
            corner(0.0, 0.0, 0, 0),
        ]
    }

    #[test]
    fn catmull_rom_passes_through_its_controls() {
        // Arrange
        let controls = [
            Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            Vec3 {
                x: 10.0,
                y: 0.0,
                z: 0.0,
            },
            Vec3 {
                x: 10.0,
                y: 10.0,
                z: 0.0,
            },
            Vec3 {
                x: 0.0,
                y: 10.0,
                z: 0.0,
            },
        ];
        let spline = CatmullRom::new(&controls);

        // Act / Assert: at t = 0 each segment starts exactly on its control point.
        for (offset, control) in controls.iter().enumerate().take(3) {
            let at = spline.evaluate_percent(spline.first() + offset, 0.0);
            assert!(
                (at.x - control.x).abs() < 1e-3 && (at.y - control.y).abs() < 1e-3,
                "segment start {offset} was {at:?}, control {control:?}"
            );
        }
    }

    #[test]
    fn cumulative_spline_lengths_accumulate_f32_rounded_segments() {
        // Arrange: boat-scale controls, where an f32 segment length has ~1e-5 yd of slack.
        // upstream: `SegLengthCatmullRom` returns a `float`; `initLengths` accumulates each
        // already-rounded segment into the `double` `lengths` array. Doing the whole sum in
        // f64 is strictly more accurate and therefore NOT what the reference computes.
        let controls = [
            Vec3 {
                x: 1_900.37,
                y: -4_207.91,
                z: 61.13,
            },
            Vec3 {
                x: 1_947.62,
                y: -4_189.44,
                z: 60.87,
            },
            Vec3 {
                x: 2_003.18,
                y: -4_151.09,
                z: 59.42,
            },
            Vec3 {
                x: 2_061.75,
                y: -4_098.66,
                z: 58.31,
            },
            Vec3 {
                x: 2_119.04,
                y: -4_033.28,
                z: 57.96,
            },
        ];
        let spline = CatmullRom::new(&controls);

        // Act
        let reference: f64 = (spline.first()..spline.last())
            .map(|i| {
                #[expect(clippy::cast_possible_truncation, reason = "the narrowing IS the port")]
                let rounded = spline.seg_length(i) as f32;
                f64::from(rounded)
            })
            .sum();
        let unrounded: f64 = (spline.first()..spline.last())
            .map(|i| spline.seg_length(i))
            .sum();

        // Assert: the test is non-vacuous (the two sums really do differ) and the spline's
        // own cumulative array is the reference's, not the more accurate one.
        assert!(
            (reference - unrounded).abs() > f64::EPSILON,
            "f32 narrowing must actually change this sum for the test to bite"
        );
        assert!(
            (spline.length_between(spline.first(), spline.last()) - reference).abs() < f64::EPSILON,
            "cumulative length accumulates f32-rounded segments: {} vs {reference}",
            spline.length_between(spline.first(), spline.last())
        );
    }

    #[test]
    fn waypoints_carry_monotonic_clocks() {
        // Arrange / Act
        let path = generate_waypoints(&square_path(), 10.0, 1.0).expect("path generates");

        // Assert: arrival never precedes the previous departure, and the loop has a period.
        for pair in path.keyframes.windows(2) {
            assert!(
                pair[1].arrive_time >= pair[0].departure_time,
                "clock went backwards: {pair:?}"
            );
        }
        assert!(path.path_time > 0, "the loop has a period");
        assert_eq!(path.maps, vec![0], "single-map path");
        assert!(
            path.keyframes.last().expect("frames").teleport,
            "the loop closes with a teleport"
        );
    }

    #[test]
    fn the_clock_docks_then_sails() {
        // Arrange
        let path = generate_waypoints(&square_path(), 10.0, 1.0).expect("path generates");
        let mut clock = TransportClock::default();
        let first_departure = path.keyframes[0].departure_time;

        // Act / Assert: during the first dock delay the transport holds.
        assert_eq!(
            clock.advance(&path, first_departure / 2),
            TransportStep::Docked,
            "holding at the first dock"
        );

        // Act / Assert: shortly after departure it is moving on map 0.
        match clock.advance(&path, first_departure + 1500) {
            TransportStep::Moving { map, x, y, .. } => {
                assert_eq!(map, 0);
                assert!(
                    x.abs() < 250.0 && y.abs() < 250.0,
                    "position stays near the square: ({x}, {y})"
                );
            }
            other => panic!("expected sailing, got {other:?}"),
        }
    }
}
