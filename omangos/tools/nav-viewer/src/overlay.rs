//! The live bot overlay (design D32 "See why": a 3D overlay of targets, paths, leash and formation
//! slots). Own tooling, not a port.
//!
//! Two pure stages, so the whole drawing path runs without a GPU or a window:
//!
//! 1. [`build`] turns the polled `BotBrainSnapshot`s (their `SpatialView` section) into world-space
//!    [`Prim`]itives — lines, rings, markers, labels — coloured per [`LEGEND`].
//! 2. [`project`] maps those through the [`FlyCamera`] into screen-space `egui::Shape`s (plus text
//!    labels, which need fonts and are painted separately).
//!
//! The GUI paints the projected frame over the mesh image; the headless check (`--headless
//! --fixture`) runs the same two stages on a recorded snapshot fixture and asserts it drew.

use admin_proto::v1 as pb;
use egui::{Color32, Pos2, Rect, Shape, Stroke};
use glam::Vec3;

use crate::camera::FlyCamera;

/// The bot itself (selected bots are drawn larger).
pub const BOT: Color32 = Color32::from_rgb(245, 245, 245);
/// The facing tick.
pub const FACING: Color32 = Color32::from_rgb(250, 220, 70);
/// Line to the current attack target.
pub const TARGET: Color32 = Color32::from_rgb(235, 60, 60);
/// Line to the master.
pub const MASTER: Color32 = Color32::from_rgb(80, 220, 110);
/// Line to the group focus (main-assist target).
pub const FOCUS: Color32 = Color32::from_rgb(220, 90, 230);
/// Pull target line and pull-return spot.
pub const PULL: Color32 = Color32::from_rgb(250, 150, 40);
/// The movement arbiter's winning goal.
pub const GOAL: Color32 = Color32::from_rgb(60, 220, 230);
/// The in-flight spline's remaining waypoints.
pub const PATH: Color32 = Color32::from_rgb(70, 140, 250);
/// The core travel route.
pub const TRAVEL: Color32 = Color32::from_rgb(160, 110, 250);
/// The combat leash (outer ring) and its return radius (inner ring).
pub const LEASH: Color32 = Color32::from_rgb(120, 200, 120);
/// The formation slot.
pub const SLOT: Color32 = Color32::from_rgb(190, 250, 150);
/// The flee destination.
pub const FLEE: Color32 = Color32::from_rgb(255, 90, 160);
/// The coordinator hold-behind spot.
pub const HOLD: Color32 = Color32::from_rgb(60, 200, 170);
/// A nearby hostile (an aggro'd one gets a ring in [`TARGET`]).
pub const HOSTILE: Color32 = Color32::from_rgb(200, 70, 50);

/// Colour → meaning, for the side-panel legend.
pub const LEGEND: &[(Color32, &str)] = &[
    (BOT, "bot (facing tick in yellow)"),
    (TARGET, "→ attack target / hostile with aggro on the bot"),
    (MASTER, "→ master"),
    (FOCUS, "→ group focus (main assist)"),
    (PULL, "→ pull target · R = pull return spot"),
    (GOAL, "winning movement goal (G)"),
    (PATH, "in-flight spline waypoints"),
    (TRAVEL, "travel route legs · D = destination"),
    (LEASH, "combat leash (outer) / return radius (inner)"),
    (SLOT, "formation slot"),
    (FLEE, "flee destination"),
    (HOLD, "hold-behind-tank spot"),
    (HOSTILE, "nearby hostile (threat in label)"),
];

/// Segments per leash ring.
const RING_SEGMENTS: usize = 48;
/// Length of the facing tick, yards.
const FACING_LEN: f32 = 3.0;
/// Lift every marker this far above the reported (ground) Z so it does not sink into the mesh.
const LIFT: f32 = 0.5;

/// One world-space overlay primitive.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// A straight segment.
    Line {
        a: Vec3,
        b: Vec3,
        color: Color32,
        width: f32,
    },
    /// A polyline through `points`.
    Polyline {
        points: Vec<Vec3>,
        color: Color32,
        width: f32,
    },
    /// A horizontal circle of `radius` yards around `center`.
    Ring {
        center: Vec3,
        radius: f32,
        color: Color32,
        width: f32,
    },
    /// A filled screen-space dot of `px` pixels at `at`.
    Dot { at: Vec3, px: f32, color: Color32 },
    /// A text label next to `at`.
    Label {
        at: Vec3,
        text: String,
        color: Color32,
    },
}

/// What to draw.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Draw the nearby-hostile markers.
    pub hostiles: bool,
    /// Draw name / marker labels.
    pub labels: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hostiles: true,
            labels: true,
        }
    }
}

fn v(p: Option<&pb::SpatialPoint>) -> Option<Vec3> {
    p.map(|p| Vec3::new(p.x, p.y, p.z + LIFT))
}

fn unit_pos(u: Option<&pb::SpatialUnit>) -> Option<Vec3> {
    u.and_then(|u| v(u.pos.as_ref()))
}

/// Build the world-space primitives for `snapshots` (only those carrying a spatial section).
/// `selected` is drawn emphasised.
#[must_use]
pub fn build(
    snapshots: &[&pb::BotBrainSnapshot],
    selected: Option<u64>,
    opts: Options,
) -> Vec<Prim> {
    let mut out = Vec::new();
    for snap in snapshots {
        if let Some(spatial) = snap.spatial.as_ref() {
            build_one(&mut out, snap, spatial, selected == Some(snap.handle), opts);
        }
    }
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "one flat list of overlay layers reads better than a dozen tiny helpers"
)]
fn build_one(
    out: &mut Vec<Prim>,
    snap: &pb::BotBrainSnapshot,
    s: &pb::SpatialView,
    selected: bool,
    opts: Options,
) {
    let Some(me) = v(s.position.as_ref()) else {
        return;
    };
    let line = |out: &mut Vec<Prim>, b: Vec3, color: Color32, width: f32| {
        out.push(Prim::Line {
            a: me,
            b,
            color,
            width,
        });
    };
    let label = |out: &mut Vec<Prim>, at: Vec3, text: String, color: Color32| {
        if opts.labels {
            out.push(Prim::Label { at, text, color });
        }
    };

    // The bot and its facing.
    out.push(Prim::Dot {
        at: me,
        px: if selected { 7.0 } else { 4.5 },
        color: BOT,
    });
    let facing = me + Vec3::new(s.orientation.cos(), s.orientation.sin(), 0.0) * FACING_LEN;
    line(out, facing, FACING, 2.0);
    let name = if snap.name.is_empty() {
        format!("{:#x}", snap.handle)
    } else {
        snap.name.clone()
    };
    let caption = if s.captured {
        format!("{name} [{}]", snap.active_fsm)
    } else {
        format!("{name} (capturing…)")
    };
    label(out, me, caption, BOT);

    if let Some(leash) = s.leash.as_ref()
        && let Some(center) = v(leash.center.as_ref())
    {
        out.push(Prim::Ring {
            center,
            radius: leash.radius,
            color: LEASH,
            width: if leash.returning { 2.5 } else { 1.2 },
        });
        out.push(Prim::Ring {
            center,
            radius: leash.return_radius,
            color: LEASH.gamma_multiply(0.5),
            width: 1.0,
        });
    }
    if let Some(p) = unit_pos(s.master.as_ref()) {
        line(out, p, MASTER, 1.5);
    }
    if let Some(p) = unit_pos(s.target.as_ref()) {
        line(out, p, TARGET, 2.5);
    }
    if let Some(p) = unit_pos(s.focus.as_ref()) {
        line(out, p, FOCUS, 1.5);
    }
    if let Some(pull) = s.pull.as_ref() {
        if let Some(p) = unit_pos(pull.target.as_ref()) {
            line(out, p, PULL, 2.0);
        }
        if let Some(r) = v(pull.return_pos.as_ref()) {
            out.push(Prim::Dot {
                at: r,
                px: 5.0,
                color: PULL,
            });
            label(out, r, format!("R {}", pull.phase), PULL);
        }
    }

    // Path: the in-flight spline, then the travel route, then the winning goal.
    let path: Vec<Vec3> = s.path.iter().filter_map(|p| v(Some(p))).collect();
    if path.len() >= 2 {
        for p in &path {
            out.push(Prim::Dot {
                at: *p,
                px: 2.5,
                color: PATH,
            });
        }
        out.push(Prim::Polyline {
            points: path,
            color: PATH,
            width: 2.0,
        });
    }
    if let Some(travel) = s.travel.as_ref() {
        let legs: Vec<Vec3> = std::iter::once(me)
            .chain(
                travel
                    .waypoints
                    .iter()
                    .skip(usize::try_from(travel.leg).unwrap_or(usize::MAX))
                    .filter_map(|p| v(Some(p))),
            )
            .collect();
        if legs.len() >= 2 {
            out.push(Prim::Polyline {
                points: legs,
                color: TRAVEL,
                width: 1.5,
            });
        }
        if let Some(d) = v(travel.dest.as_ref()) {
            out.push(Prim::Dot {
                at: d,
                px: 5.0,
                color: TRAVEL,
            });
            label(out, d, format!("D map {}", travel.dest_map), TRAVEL);
        }
    }
    if let Some(goal) = s.move_goal.as_ref()
        && let Some(p) = v(goal.point.as_ref())
    {
        line(out, p, GOAL, 1.0);
        out.push(Prim::Dot {
            at: p,
            px: 5.0,
            color: GOAL,
        });
        label(out, p, format!("G {} {}", goal.class, goal.kind), GOAL);
    }
    for (point, color, text) in [
        (s.formation_slot.as_ref(), SLOT, "slot"),
        (s.flee_dest.as_ref(), FLEE, "flee"),
        (s.hold_spot.as_ref(), HOLD, "hold"),
    ] {
        if let Some(p) = v(point) {
            out.push(Prim::Dot {
                at: p,
                px: 5.5,
                color,
            });
            label(out, p, text.to_string(), color);
        }
    }

    if opts.hostiles {
        for h in &s.hostiles {
            let Some(p) = v(h.pos.as_ref()) else {
                continue;
            };
            out.push(Prim::Dot {
                at: p,
                px: 3.5,
                color: HOSTILE,
            });
            if h.targets_me {
                out.push(Prim::Ring {
                    center: p,
                    radius: 1.5,
                    color: TARGET,
                    width: 2.0,
                });
            }
            if h.threat > 0.0 {
                label(out, p, format!("{:.0}", h.threat), HOSTILE);
            }
        }
    }
}

/// A projected frame: font-free shapes plus the text labels painted with the UI's fonts.
#[derive(Default)]
pub struct Frame {
    /// Lines, polylines, rings and dots in screen space.
    pub shapes: Vec<Shape>,
    /// `(screen position, text, colour)` labels.
    pub labels: Vec<(Pos2, String, Color32)>,
}

/// Project `prims` through `camera` into `rect`. Anything behind the eye is dropped (a line or
/// polyline keeps the visible pieces).
#[must_use]
pub fn project(prims: &[Prim], camera: &FlyCamera, rect: Rect) -> Frame {
    let to = |p: Vec3| camera.world_to_screen(p, rect);
    let polyline = |frame: &mut Frame, points: &[Vec3], stroke: Stroke| {
        let mut run: Vec<Pos2> = Vec::new();
        for p in points {
            if let Some(sp) = to(*p) {
                run.push(sp);
            } else if run.len() >= 2 {
                frame
                    .shapes
                    .push(Shape::line(std::mem::take(&mut run), stroke));
            } else {
                run.clear();
            }
        }
        if run.len() >= 2 {
            frame.shapes.push(Shape::line(run, stroke));
        }
    };
    let mut frame = Frame::default();
    for prim in prims {
        match prim {
            Prim::Line { a, b, color, width } => {
                if let (Some(pa), Some(pb)) = (to(*a), to(*b)) {
                    frame
                        .shapes
                        .push(Shape::line_segment([pa, pb], Stroke::new(*width, *color)));
                }
            }
            Prim::Polyline {
                points,
                color,
                width,
            } => polyline(&mut frame, points, Stroke::new(*width, *color)),
            Prim::Ring {
                center,
                radius,
                color,
                width,
            } => {
                let ring: Vec<Vec3> = (0..=RING_SEGMENTS)
                    .map(|i| {
                        let a = core::f32::consts::TAU * ring_frac(i);
                        *center + Vec3::new(a.cos(), a.sin(), 0.0) * *radius
                    })
                    .collect();
                polyline(&mut frame, &ring, Stroke::new(*width, *color));
            }
            Prim::Dot { at, px, color } => {
                if let Some(sp) = to(*at) {
                    frame.shapes.push(Shape::circle_filled(sp, *px, *color));
                }
            }
            Prim::Label { at, text, color } => {
                if let Some(sp) = to(*at) {
                    frame.labels.push((sp, text.clone(), *color));
                }
            }
        }
    }
    frame
}

#[expect(
    clippy::cast_precision_loss,
    reason = "ring indices are tiny (0..=48), exact in f32"
)]
fn ring_frac(i: usize) -> f32 {
    i as f32 / RING_SEGMENTS as f32
}

/// The world-space centre and radius of every bot position in `snapshots` — what the camera frames
/// when nothing is followed (the headless check, a fresh live session).
#[must_use]
pub fn bounds(snapshots: &[&pb::BotBrainSnapshot]) -> Option<(Vec3, f32)> {
    let points: Vec<Vec3> = snapshots
        .iter()
        .filter_map(|s| s.spatial.as_ref())
        .filter_map(|s| v(s.position.as_ref()))
        .collect();
    let first = *points.first()?;
    let (lo, hi) = points
        .iter()
        .fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    Some(((lo + hi) * 0.5, ((hi - lo) * 0.5).length().max(30.0)))
}

#[cfg(test)]
pub mod tests {
    use admin_proto::v1 as pb;
    use egui::{Pos2, Rect, Shape};

    use super::{Options, Prim, bounds, build, project};
    use crate::camera::FlyCamera;

    #[expect(
        clippy::unnecessary_wraps,
        reason = "fills the optional proto point fields directly"
    )]
    fn p(x: f32, y: f32, z: f32) -> Option<pb::SpatialPoint> {
        Some(pb::SpatialPoint { x, y, z })
    }

    /// A recorded-style fixture: one fighting, leashed, pulling bot with a path and a hostile, and
    /// one bot whose capture has not started yet.
    #[must_use]
    pub fn fixture() -> Vec<pb::BotBrainSnapshot> {
        let fighting = pb::BotBrainSnapshot {
            handle: 0x11,
            name: "Tankbot".into(),
            active_fsm: "Combat".into(),
            spatial: Some(pb::SpatialView {
                captured: true,
                map_id: 1,
                position: p(100.0, 100.0, 10.0),
                orientation: 0.0,
                target: Some(pb::SpatialUnit {
                    guid: 0xF1,
                    pos: p(110.0, 100.0, 10.0),
                }),
                master: Some(pb::SpatialUnit {
                    guid: 0x22,
                    pos: p(90.0, 100.0, 10.0),
                }),
                pull: Some(pb::SpatialPull {
                    target: Some(pb::SpatialUnit {
                        guid: 0xF1,
                        pos: p(110.0, 100.0, 10.0),
                    }),
                    return_pos: p(95.0, 95.0, 10.0),
                    return_after: true,
                    phase: "Pulled".into(),
                }),
                move_goal: Some(pb::SpatialMoveGoal {
                    class: "Combat".into(),
                    kind: "Chase".into(),
                    point: p(108.0, 100.0, 10.0),
                    target: 0xF1,
                    dist: 2.0,
                    ..Default::default()
                }),
                path: vec![
                    pb::SpatialPoint {
                        x: 100.0,
                        y: 100.0,
                        z: 10.0,
                    },
                    pb::SpatialPoint {
                        x: 108.0,
                        y: 100.0,
                        z: 10.0,
                    },
                ],
                leash: Some(pb::SpatialLeash {
                    center: p(90.0, 100.0, 10.0),
                    radius: 40.0,
                    return_radius: 20.0,
                    returning: false,
                }),
                formation_slot: p(88.0, 102.0, 10.0),
                hostiles: vec![pb::SpatialHostile {
                    guid: 0xF1,
                    pos: p(110.0, 100.0, 10.0),
                    threat: 340.0,
                    targets_me: true,
                    in_combat: true,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let warming = pb::BotBrainSnapshot {
            handle: 0x12,
            spatial: Some(pb::SpatialView {
                captured: false,
                position: p(120.0, 90.0, 10.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        vec![fighting, warming]
    }

    fn camera_on(snaps: &[&pb::BotBrainSnapshot]) -> FlyCamera {
        let (center, radius) = bounds(snaps).expect("bots in the fixture");
        FlyCamera::framing(center, radius)
    }

    #[test]
    fn every_overlay_layer_of_a_captured_bot_is_built() {
        let snaps = fixture();
        let refs: Vec<&pb::BotBrainSnapshot> = snaps.iter().collect();
        let prims = build(&refs, Some(0x11), Options::default());
        let has_line = |color| {
            prims
                .iter()
                .any(|p| matches!(p, Prim::Line { color: c, .. } if *c == color))
        };
        assert!(has_line(super::TARGET), "target line");
        assert!(has_line(super::MASTER), "master line");
        assert!(has_line(super::PULL), "pull line");
        assert!(has_line(super::GOAL), "goal line");
        assert!(has_line(super::FACING), "facing tick");
        let rings = prims
            .iter()
            .filter(|p| matches!(p, Prim::Ring { .. }))
            .count();
        assert_eq!(rings, 3, "leash + return radius + the aggro ring");
        assert!(
            prims
                .iter()
                .any(|p| matches!(p, Prim::Dot { color, .. } if *color == super::SLOT)),
            "formation slot"
        );
        assert!(
            prims
                .iter()
                .any(|p| matches!(p, Prim::Polyline { color, .. } if *color == super::PATH)),
            "spline path"
        );
        let labels: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Label { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"Tankbot [Combat]"), "{labels:?}");
        assert!(labels.contains(&"0x12 (capturing…)"), "{labels:?}");
        assert!(labels.contains(&"340"), "threat label: {labels:?}");

        let quiet = build(
            &refs,
            None,
            Options {
                hostiles: false,
                labels: false,
            },
        );
        assert!(quiet.iter().all(|p| !matches!(p, Prim::Label { .. })));
        assert_eq!(
            quiet
                .iter()
                .filter(|p| matches!(p, Prim::Ring { .. }))
                .count(),
            2,
            "no aggro ring with hostiles off"
        );
    }

    #[test]
    fn a_framed_fixture_projects_onto_the_viewport() {
        let snaps = fixture();
        let refs: Vec<&pb::BotBrainSnapshot> = snaps.iter().collect();
        let prims = build(&refs, Some(0x11), Options::default());
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 820.0));
        let frame = project(&prims, &camera_on(&refs), rect);
        let segments = frame
            .shapes
            .iter()
            .filter(|s| matches!(s, Shape::LineSegment { .. }))
            .count();
        let polylines = frame
            .shapes
            .iter()
            .filter(|s| matches!(s, Shape::Path(_)))
            .count();
        assert!(segments >= 5, "the bot's lines are on screen: {segments}");
        assert!(polylines >= 3, "path + rings: {polylines}");
        assert!(!frame.labels.is_empty());
        // The framed bots land inside the viewport.
        assert!(
            frame
                .labels
                .iter()
                .all(|(pos, _, _)| rect.expand(200.0).contains(*pos))
        );

        // A camera looking away from everything draws nothing.
        let mut away = camera_on(&refs);
        away.yaw += core::f32::consts::PI;
        away.pitch = 0.0;
        away.pos += away.dir() * 5.0;
        let behind = project(&prims, &away, rect);
        assert!(behind.labels.is_empty(), "everything is behind the eye");
    }
}
