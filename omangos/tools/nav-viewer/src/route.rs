//! The dungeon route editor's model (`--route`): a generated route file, the dungeon's authored
//! (Rust-declared, read-only) overrides and its hand edits file, turned into what the overlay
//! draws — and the edits the viewer makes, written back through `dungeon_route::write_edits`.
//!
//! Plain data, no egui or GPU: [`RouteEditor`] holds the three inputs and applies edits;
//! [`RouteEditor::overlay`] re-runs `dungeon_route::plan` (authored overrides, then the edits, the
//! order the server applies them in) and describes every pack as a [`PackView`]; [`prims`] turns
//! that into the same world-space [`Prim`]itives the live bot overlay projects. Own tooling, not a
//! port.
//!
//! **Member markers are placed around the pack centre, not at the spawns.** The route file names
//! each member by `creature.guid` but carries only the pack's centre, and the viewer has no content
//! DB access, so each member is a marker on a small ring around `center` (one member: at it).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use egui::Color32;
use glam::Vec3;
use playerbot::dungeon_route::{self, DungeonRoute, PackEdit, Point, RouteOverride};

use crate::overlay::Prim;

/// How far member markers sit from the pack centre, yards.
const MEMBER_RING: f32 = 2.5;
/// Lift every marker this far above its (ground) Z so it does not sink into the mesh.
const LIFT: f32 = 0.5;

/// A pack that is cleared.
pub const PLANNED: Color32 = Color32::from_rgb(80, 220, 110);
/// An off-path pack an override or edit brings back.
pub const KEPT: Color32 = Color32::from_rgb(60, 200, 230);
/// An off-path pack the plan walks past.
pub const OFF_PATH: Color32 = Color32::from_rgb(130, 130, 140);
/// A pack the dungeon's Rust overrides skip.
pub const SKIP_AUTHORED: Color32 = Color32::from_rgb(170, 60, 60);
/// A pack the edits file skips.
pub const SKIP_EDIT: Color32 = Color32::from_rgb(250, 110, 60);
/// The boss ring and label.
pub const BOSS: Color32 = Color32::from_rgb(250, 210, 60);
/// A generated pull spot.
pub const PULL: Color32 = Color32::from_rgb(250, 150, 40);
/// A pull spot the Rust overrides or the edits file moved.
pub const PULL_MOVED: Color32 = Color32::from_rgb(240, 90, 230);
/// The walked path.
pub const PATH: Color32 = Color32::from_rgb(70, 140, 250);
/// The selected pack's ring.
pub const SELECTED: Color32 = Color32::from_rgb(250, 250, 250);
/// The entrance marker.
pub const ENTRANCE: Color32 = Color32::from_rgb(190, 250, 150);

/// Colour → meaning, for the side-panel legend.
pub const LEGEND: &[(Color32, &str)] = &[
    (PLANNED, "cleared pack"),
    (KEPT, "off-path pack kept (override / edit)"),
    (OFF_PATH, "off-path pack, walked past"),
    (SKIP_AUTHORED, "skipped by the dungeon's Rust overrides"),
    (SKIP_EDIT, "skipped by the edits file"),
    (BOSS, "boss (B<n> = boss order)"),
    (PULL, "pull spot (line to its pack)"),
    (PULL_MOVED, "pull spot moved by an override / edit"),
    (
        PATH,
        "walked path (dashed: none in the file, joins the pull spots)",
    ),
    (ENTRANCE, "entrance"),
];

/// Whether a pack is cleared, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackStatus {
    /// On the path and cleared.
    Planned,
    /// Off the path, cleared because an override or edit keeps it.
    Kept,
    /// Off the path and walked past.
    OffPath,
    /// Skipped by the dungeon's Rust overrides (an edit cannot bring it back).
    SkippedAuthored,
    /// Skipped by the edits file.
    SkippedEdit,
}

impl PackStatus {
    /// Whether the plan clears the pack.
    #[must_use]
    pub const fn cleared(self) -> bool {
        matches!(self, Self::Planned | Self::Kept)
    }

    /// The overlay colour.
    #[must_use]
    pub const fn color(self) -> Color32 {
        match self {
            Self::Planned => PLANNED,
            Self::Kept => KEPT,
            Self::OffPath => OFF_PATH,
            Self::SkippedAuthored => SKIP_AUTHORED,
            Self::SkippedEdit => SKIP_EDIT,
        }
    }

    /// A short word for the side panel.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Planned => "cleared",
            Self::Kept => "kept (off path)",
            Self::OffPath => "off path, skipped",
            Self::SkippedAuthored => "skipped (Rust override)",
            Self::SkippedEdit => "skipped (edit)",
        }
    }
}

/// Where a pack's pull spot comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullSource {
    /// The route file's.
    Generated,
    /// A Rust `PullSpot` override.
    Authored,
    /// The edits file.
    Edited,
}

/// One pack as the overlay draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct PackView {
    /// The route's pack id.
    pub id: u32,
    /// The pack's centre (as in the route file).
    pub center: Vec3,
    /// Each member's `creature.guid` and its marker (around the centre, see the module doc).
    pub members: Vec<(u32, Vec3)>,
    /// `(boss order from 1, name)` for a boss pack.
    pub boss: Option<(usize, String)>,
    /// A member walks a waypoint path.
    pub patrol: bool,
    /// The generator found the pack off the walked path.
    pub off_path: bool,
    pub status: PackStatus,
    /// The 1-based position in the plan, when cleared.
    pub plan_order: Option<usize>,
    /// The pull spot the plan uses (the generated one when the pack is not cleared).
    pub pull_spot: Vec3,
    pub pull_source: PullSource,
    /// The authored overrides on the pack (doors, objects, waits, skips), then its edits.
    pub labels: Vec<String>,
}

/// Everything the route overlay draws.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteOverlay {
    pub entrance: Vec3,
    /// In route (clearing) order.
    pub packs: Vec<PackView>,
    /// The walked path — the route file's, or, when it has none, entrance → each cleared pack's
    /// pull spot (`path_from_file` false).
    pub path: Vec<Vec3>,
    pub path_from_file: bool,
}

/// The route being reviewed: the route file, its authored overrides, and the edits being made.
pub struct RouteEditor {
    pub route: DungeonRoute,
    /// The dungeon's Rust overrides (`authored_overrides_for_map`), shown read-only.
    pub authored: Vec<RouteOverride>,
    /// The edits that name a spawn of the route, in file order.
    pub edits: Vec<PackEdit>,
    /// Edits whose spawn is in no pack (written against an older route); dropped on save.
    pub stale: Vec<PackEdit>,
    pub route_path: PathBuf,
    pub edits_path: PathBuf,
    /// Edited since the last load or save.
    pub unsaved: bool,
    /// The selected pack, as an index into `route.packs`.
    pub selected: Option<usize>,
}

/// The default edits file of `route_path`: the sibling `<name>.edits.toml`.
#[must_use]
pub fn default_edits_path(route_path: &Path) -> PathBuf {
    let stem = route_path
        .file_stem()
        .map_or_else(|| "route".into(), |s| s.to_string_lossy().into_owned());
    route_path.with_file_name(format!("{stem}.edits.toml"))
}

fn vec3(p: Point) -> Vec3 {
    Vec3::new(p.x, p.y, p.z)
}

fn point(v: Vec3) -> Point {
    Point {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl RouteEditor {
    /// Opens `route_path` and its `edits_path` (a missing edits file is no edits), with the
    /// dungeon's authored overrides.
    ///
    /// # Errors
    /// Fails when the route file is missing or invalid, or the edits file is unreadable or invalid.
    pub fn open(route_path: &Path, edits_path: &Path) -> Result<Self> {
        let route_src = std::fs::read_to_string(route_path)
            .with_context(|| format!("reading {}", route_path.display()))?;
        let route = dungeon_route::parse(&route_src)
            .with_context(|| format!("parsing {}", route_path.display()))?;
        let edits_src = match std::fs::read_to_string(edits_path) {
            Ok(src) => src,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                return Err(err).with_context(|| format!("reading {}", edits_path.display()));
            }
        };
        let edits = dungeon_route::parse_edits(&edits_src)
            .with_context(|| format!("parsing {}", edits_path.display()))?;
        let authored = dungeon_route::authored_overrides_for_map(route.map_id).to_vec();
        Ok(Self::new(
            route,
            authored,
            edits,
            route_path.to_path_buf(),
            edits_path.to_path_buf(),
        ))
    }

    /// An editor over already-parsed inputs; edits naming no spawn of `route` go to
    /// [`Self::stale`].
    #[must_use]
    pub fn new(
        route: DungeonRoute,
        authored: Vec<RouteOverride>,
        edits: Vec<PackEdit>,
        route_path: PathBuf,
        edits_path: PathBuf,
    ) -> Self {
        let (edits, stale) = edits
            .into_iter()
            .partition(|edit| route.pack_of_spawn(edit.spawn).is_some());
        Self {
            route,
            authored,
            edits,
            stale,
            route_path,
            edits_path,
            unsaved: false,
            selected: None,
        }
    }

    /// The edits' overrides on the route (every edit names a spawn of it, so this cannot fail).
    fn edit_overrides(&self) -> Vec<RouteOverride> {
        dungeon_route::edit_overrides(&self.route, &self.edits).unwrap_or_default()
    }

    /// The authored overrides, then the edits' — the order the server applies them in.
    #[must_use]
    pub fn all_overrides(&self) -> Vec<RouteOverride> {
        let mut all = self.authored.clone();
        all.extend(self.edit_overrides());
        all
    }

    /// The pack ids the plan clears, in order.
    #[must_use]
    pub fn planned_ids(&self) -> Vec<u32> {
        dungeon_route::plan(&self.route, &self.all_overrides())
            .iter()
            .map(|step| step.pack.id)
            .collect()
    }

    /// The overlay model: `plan` re-run over the authored overrides and the current edits.
    #[must_use]
    pub fn overlay(&self) -> RouteOverlay {
        let edit_overrides = self.edit_overrides();
        let mut all = self.authored.clone();
        all.extend(edit_overrides.iter().copied());
        let plan = dungeon_route::plan(&self.route, &all);
        let mut boss_order = 0;
        let packs: Vec<PackView> = self
            .route
            .packs
            .iter()
            .map(|pack| {
                let step = plan
                    .iter()
                    .position(|s| s.pack.id == pack.id)
                    .and_then(|i| plan.get(i).map(|s| (i, s)));
                let has = |list: &[RouteOverride], o: RouteOverride| list.contains(&o);
                let status = match step {
                    Some(_) if pack.off_path => PackStatus::Kept,
                    Some(_) => PackStatus::Planned,
                    None if has(&self.authored, RouteOverride::SkipPack(pack.id)) => {
                        PackStatus::SkippedAuthored
                    }
                    None if has(&edit_overrides, RouteOverride::SkipPack(pack.id)) => {
                        PackStatus::SkippedEdit
                    }
                    None => PackStatus::OffPath,
                };
                let moved_by = |list: &[RouteOverride]| {
                    list.iter().rev().find_map(|o| match *o {
                        RouteOverride::PullSpot { pack: id, at } if id == pack.id => Some(at),
                        _ => None,
                    })
                };
                let (pull_spot, pull_source) =
                    match (moved_by(&edit_overrides), moved_by(&self.authored)) {
                        (Some(at), _) => (at, PullSource::Edited),
                        (None, Some(at)) => (at, PullSource::Authored),
                        (None, None) => (pack.pull_spot, PullSource::Generated),
                    };
                let boss = pack.boss.as_ref().map(|name| {
                    boss_order += 1;
                    (boss_order, name.clone())
                });
                let mut labels: Vec<String> = self
                    .authored
                    .iter()
                    .filter_map(|o| authored_label(*o, pack.id))
                    .collect();
                labels.extend(
                    self.edits
                        .iter()
                        .filter(|edit| pack.spawns.contains(&edit.spawn))
                        .flat_map(edit_labels),
                );
                let center = vec3(pack.center);
                let count = pack.spawns.len();
                let members = pack
                    .spawns
                    .iter()
                    .enumerate()
                    .map(|(i, &guid)| (guid, member_marker(center, i, count)))
                    .collect();
                PackView {
                    id: pack.id,
                    center,
                    members,
                    boss,
                    patrol: pack.patrol,
                    off_path: pack.off_path,
                    status,
                    plan_order: step.map(|(i, _)| i + 1),
                    pull_spot: vec3(pull_spot),
                    pull_source,
                    labels,
                }
            })
            .collect();
        let entrance = vec3(self.route.entrance);
        let (path, path_from_file) = if self.route.path.is_empty() {
            let mut path = vec![entrance];
            path.extend(plan.iter().map(|s| vec3(s.pull_spot)));
            (path, false)
        } else {
            (self.route.path.iter().copied().map(vec3).collect(), true)
        };
        RouteOverlay {
            entrance,
            packs,
            path,
            path_from_file,
        }
    }

    /// Selects the next (`step` 1) or previous (`step` -1) pack, wrapping.
    pub fn select_step(&mut self, step: isize) {
        let n = self.route.packs.len();
        if n == 0 {
            return;
        }
        let next = match self.selected {
            None if step >= 0 => 0,
            None => n - 1,
            Some(i) => (i.cast_signed() + step)
                .rem_euclid(n.cast_signed())
                .cast_unsigned(),
        };
        self.selected = Some(next);
    }

    /// The edit for pack `index`, merging every edit that names one of its members into one (at the
    /// first one's place), created on its first member when it has none.
    fn edit_mut(&mut self, index: usize) -> Option<&mut PackEdit> {
        let pack = self.route.packs.get(index)?;
        let mine = |edit: &PackEdit| pack.spawns.contains(&edit.spawn);
        let Some(at) = self.edits.iter().position(mine) else {
            self.edits.push(PackEdit {
                spawn: *pack.spawns.first()?,
                keep: None,
                pull_spot: None,
            });
            return self.edits.last_mut();
        };
        // A skip beats a keep in `plan`, and the last pull spot wins: merge accordingly.
        let has_keep = |want: bool| {
            self.edits
                .iter()
                .any(|edit| mine(edit) && edit.keep == Some(want))
        };
        let keep = if has_keep(false) {
            Some(false)
        } else if has_keep(true) {
            Some(true)
        } else {
            None
        };
        let merged = PackEdit {
            spawn: self.edits.get(at)?.spawn,
            keep,
            pull_spot: self
                .edits
                .iter()
                .rev()
                .filter(|edit| mine(edit))
                .find_map(|edit| edit.pull_spot),
        };
        let mut i = 0;
        self.edits.retain(|edit| {
            let first = i == at;
            i += 1;
            first || !mine(edit)
        });
        let slot = self.edits.get_mut(at)?;
        *slot = merged;
        Some(slot)
    }

    /// Drops edits that change nothing.
    fn prune(&mut self) {
        self.edits
            .retain(|edit| edit.keep.is_some() || edit.pull_spot.is_some());
    }

    /// Flips pack `index` between cleared and skipped, through the edits file. An edit that would
    /// only restore what the route and the Rust overrides already say is removed, not written.
    ///
    /// # Errors
    /// The reason, when the pack cannot be brought back: the Rust overrides skip it, and a skip
    /// wins over any keep.
    pub fn toggle_keep(&mut self, index: usize) -> Result<(), String> {
        let Some(id) = self.route.packs.get(index).map(|p| p.id) else {
            return Err(format!("no pack at index {index}"));
        };
        let cleared = self.planned_ids().contains(&id);
        if !cleared && self.authored.contains(&RouteOverride::SkipPack(id)) {
            return Err(format!(
                "pack {id} is skipped by the dungeon's Rust overrides; an edit cannot keep it"
            ));
        }
        // What the pack does with no keep/skip edit of its own.
        let edit = self.edit_mut(index).ok_or("pack has no spawns")?;
        let saved = edit.keep.take();
        let by_default = self.planned_ids().contains(&id);
        let want = !cleared;
        let edit = self.edit_mut(index).ok_or("pack has no spawns")?;
        edit.keep = if want == by_default { None } else { Some(want) };
        if saved != edit.keep {
            self.unsaved = true;
        }
        self.prune();
        Ok(())
    }

    /// Pulls pack `index` from `at`, through the edits file.
    pub fn set_pull_spot(&mut self, index: usize, at: Vec3) {
        if let Some(edit) = self.edit_mut(index) {
            let at = Some(point(at));
            if edit.pull_spot != at {
                edit.pull_spot = at;
                self.unsaved = true;
            }
        }
    }

    /// Removes pack `index`'s pull-spot edit (back to the Rust override's or the generated spot).
    pub fn reset_pull_spot(&mut self, index: usize) {
        if let Some(edit) = self.edit_mut(index)
            && edit.pull_spot.take().is_some()
        {
            self.unsaved = true;
        }
        self.prune();
    }

    /// Writes the edits file (`write_edits`); stale edits are dropped.
    ///
    /// # Errors
    /// Fails when the file cannot be written.
    pub fn save(&mut self) -> Result<()> {
        let text = dungeon_route::write_edits(&self.edits);
        std::fs::write(&self.edits_path, text)
            .with_context(|| format!("writing {}", self.edits_path.display()))?;
        self.stale.clear();
        self.unsaved = false;
        Ok(())
    }

    /// Re-reads the route and edits files from disk, keeping the selection.
    ///
    /// # Errors
    /// As [`Self::open`].
    pub fn reload(&mut self) -> Result<()> {
        let selected = self.selected;
        *self = Self::open(&self.route_path, &self.edits_path)?;
        self.selected = selected.filter(|&i| i < self.route.packs.len());
        Ok(())
    }
}

/// A member's marker: on a ring around the centre (one member: at it).
#[expect(
    clippy::cast_precision_loss,
    reason = "a pack has a handful of members, exact in f32"
)]
fn member_marker(center: Vec3, i: usize, count: usize) -> Vec3 {
    if count <= 1 {
        return center;
    }
    let a = core::f32::consts::TAU * i as f32 / count as f32;
    center + Vec3::new(a.cos(), a.sin(), 0.0) * MEMBER_RING
}

/// The label an authored override puts on pack `id`, if it is about that pack.
fn authored_label(o: RouteOverride, id: u32) -> Option<String> {
    match o {
        RouteOverride::SkipPack(p) if p == id => Some("skip (Rust)".into()),
        RouteOverride::KeepPack(p) if p == id => Some("keep (Rust)".into()),
        RouteOverride::PullSpot { pack, .. } if pack == id => Some("pull spot (Rust)".into()),
        RouteOverride::WaitBefore { pack, ms } if pack == id => {
            Some(format!("wait {:.1} s", f64::from(ms) / 1000.0))
        }
        RouteOverride::UseObject { pack, object } if pack == id => {
            Some(format!("use object {object}"))
        }
        RouteOverride::AwaitDoor { pack, door } if pack == id => Some(format!("await door {door}")),
        _ => None,
    }
}

/// The labels one edit puts on its pack.
fn edit_labels(edit: &PackEdit) -> Vec<String> {
    let mut out = Vec::new();
    match edit.keep {
        Some(true) => out.push(format!("edit: keep (spawn {})", edit.spawn)),
        Some(false) => out.push(format!("edit: skip (spawn {})", edit.spawn)),
        None => {}
    }
    if edit.pull_spot.is_some() {
        out.push(format!("edit: pull spot (spawn {})", edit.spawn));
    }
    out
}

/// The world-space centre and radius of everything the overlay draws.
#[must_use]
pub fn bounds(overlay: &RouteOverlay) -> (Vec3, f32) {
    let points: Vec<Vec3> = std::iter::once(overlay.entrance)
        .chain(overlay.packs.iter().flat_map(|p| [p.center, p.pull_spot]))
        .chain(overlay.path.iter().copied())
        .collect();
    let (lo, hi) = points.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    ((lo + hi) * 0.5, ((hi - lo) * 0.5).length().max(10.0))
}

/// What [`prims`] draws.
#[derive(Clone, Copy, Debug)]
pub struct DrawOptions {
    /// Draw pack labels (id, boss, overrides).
    pub labels: bool,
    /// Draw packs the plan does not clear.
    pub skipped: bool,
    /// Hide everything above this Z (the height clip), when set.
    pub clip_z: Option<f32>,
}

impl Default for DrawOptions {
    fn default() -> Self {
        Self {
            labels: true,
            skipped: true,
            clip_z: None,
        }
    }
}

/// One pack's primitives: member markers, its ring (plus a boss ring and the selection ring), its
/// pull spot with a line to it, and its label (id, plan order, boss, override labels).
fn pack_prims(out: &mut Vec<Prim>, pack: &PackView, is_selected: bool, opts: DrawOptions) {
    let lift = |p: Vec3| p + Vec3::Z * LIFT;
    let color = pack.status.color();
    let center = lift(pack.center);
    for (_, at) in &pack.members {
        out.push(Prim::Dot {
            at: lift(*at),
            px: if is_selected { 5.5 } else { 4.0 },
            color,
        });
    }
    let ring = |radius: f32, color: Color32, width: f32| Prim::Ring {
        center,
        radius,
        color,
        width,
    };
    let width = if pack.status.cleared() { 2.0 } else { 1.0 };
    out.push(ring(MEMBER_RING + 1.5, color, width));
    if pack.boss.is_some() {
        out.push(ring(MEMBER_RING + 3.5, BOSS, 2.5));
    }
    if is_selected {
        out.push(ring(MEMBER_RING + 5.0, SELECTED, 2.5));
    }
    if opts.clip_z.is_none_or(|z| pack.pull_spot.z <= z) && (pack.status.cleared() || is_selected) {
        let pull_color = match pack.pull_source {
            PullSource::Generated => PULL,
            PullSource::Authored | PullSource::Edited => PULL_MOVED,
        };
        let at = lift(pack.pull_spot);
        out.push(Prim::Line {
            a: at,
            b: center,
            color: pull_color.gamma_multiply(0.7),
            width: 1.2,
        });
        out.push(Prim::Dot {
            at,
            px: if is_selected { 6.5 } else { 4.5 },
            color: pull_color,
        });
    }
    if opts.labels || is_selected {
        let order = pack
            .plan_order
            .map_or_else(|| "—".to_owned(), |n| n.to_string());
        let patrol = if pack.patrol { " patrol" } else { "" };
        let mut lines = vec![format!("#{} [{order}]{patrol}", pack.id)];
        if let Some((order, name)) = &pack.boss {
            lines.push(format!("B{order} {name}"));
        }
        lines.extend(pack.labels.iter().cloned());
        out.push(Prim::Label {
            at: center,
            text: lines.join("\n"),
            color: if pack.boss.is_some() { BOSS } else { color },
        });
    }
}

/// The overlay's world-space primitives. `selected` (an index into `overlay.packs`) is ringed.
#[must_use]
pub fn prims(overlay: &RouteOverlay, selected: Option<usize>, opts: DrawOptions) -> Vec<Prim> {
    let shown = |p: Vec3| opts.clip_z.is_none_or(|z| p.z <= z);
    let lift = |p: Vec3| p + Vec3::Z * LIFT;
    let mut out = Vec::new();

    // The path, split where it rises above the clip.
    let mut run: Vec<Vec3> = Vec::new();
    let path_width = if overlay.path_from_file { 2.0 } else { 1.0 };
    let flush = |run: &mut Vec<Vec3>, out: &mut Vec<Prim>| {
        if run.len() >= 2 {
            out.push(Prim::Polyline {
                points: std::mem::take(run),
                color: PATH,
                width: path_width,
            });
        }
        run.clear();
    };
    for p in &overlay.path {
        if shown(*p) {
            run.push(lift(*p));
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    if shown(overlay.entrance) {
        out.push(Prim::Dot {
            at: lift(overlay.entrance),
            px: 6.0,
            color: ENTRANCE,
        });
        if opts.labels {
            out.push(Prim::Label {
                at: lift(overlay.entrance),
                text: "entrance".into(),
                color: ENTRANCE,
            });
        }
    }

    for (i, pack) in overlay.packs.iter().enumerate() {
        let is_selected = selected == Some(i);
        if shown(pack.center) && (opts.skipped || pack.status.cleared() || is_selected) {
            pack_prims(&mut out, pack, is_selected, opts);
        }
    }
    out
}

/// The pack (index into `overlay.packs`) whose centre or a member marker `pick` lands within
/// `radius_px` of on screen, nearest first. `to_screen` projects a world point, `None` when off
/// screen.
#[must_use]
pub fn pack_under(
    overlay: &RouteOverlay,
    pick: egui::Pos2,
    radius_px: f32,
    opts: DrawOptions,
    to_screen: impl Fn(Vec3) -> Option<egui::Pos2>,
) -> Option<usize> {
    let shown = |p: Vec3| opts.clip_z.is_none_or(|z| p.z <= z);
    overlay
        .packs
        .iter()
        .enumerate()
        .filter(|(_, pack)| shown(pack.center) && (opts.skipped || pack.status.cleared()))
        .filter_map(|(i, pack)| {
            std::iter::once(pack.center)
                .chain(pack.members.iter().map(|(_, at)| *at))
                .filter_map(|p| to_screen(p + Vec3::Z * LIFT))
                .map(|sp| sp.distance(pick))
                .min_by(f32::total_cmp)
                .map(|d| (i, d))
        })
        .filter(|(_, d)| *d <= radius_px)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A route with a boss, an off-path pack, a pack the Rust overrides skip and a walked path.
    pub(crate) const ROUTE: &str = r#"
        map_id = 36
        name = "Test Mine"
        entrance = { x = 0.0, y = 0.0, z = 10.0 }
        path = [ { x = 0.0, y = 0.0, z = 10.0 }, { x = 20.0, y = 0.0, z = 10.0 }, { x = 40.0, y = 0.0, z = 30.0 } ]

        [[pack]]
        id = 1
        center = { x = 10.0, y = 0.0, z = 10.0 }
        pull_spot = { x = 5.0, y = 0.0, z = 10.0 }
        spawns = [ 100, 101, 102 ]

        [[pack]]
        id = 2
        center = { x = 15.0, y = 30.0, z = 10.0 }
        pull_spot = { x = 15.0, y = 20.0, z = 10.0 }
        spawns = [ 103 ]
        off_path = true

        [[pack]]
        id = 3
        center = { x = 25.0, y = 0.0, z = 12.0 }
        pull_spot = { x = 20.0, y = 0.0, z = 10.0 }
        spawns = [ 104 ]
        boss = "Rhahk'Zor"

        [[pack]]
        id = 4
        center = { x = 40.0, y = 0.0, z = 30.0 }
        pull_spot = { x = 35.0, y = 0.0, z = 28.0 }
        spawns = [ 105, 106 ]
        boss = "Sneed"
        patrol = true
    "#;

    pub(crate) fn authored() -> Vec<RouteOverride> {
        vec![
            RouteOverride::SkipPack(1),
            RouteOverride::AwaitDoor { pack: 3, door: 900 },
            RouteOverride::UseObject {
                pack: 3,
                object: 901,
            },
            RouteOverride::WaitBefore { pack: 4, ms: 8_000 },
        ]
    }

    fn editor(edits: &str) -> RouteEditor {
        RouteEditor::new(
            dungeon_route::parse(ROUTE).expect("valid route"),
            authored(),
            dungeon_route::parse_edits(edits).expect("valid edits"),
            PathBuf::from("test.toml"),
            PathBuf::from("test.edits.toml"),
        )
    }

    fn pack(o: &RouteOverlay, id: u32) -> &PackView {
        o.packs
            .iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("pack {id}"))
    }

    #[test]
    fn the_overlay_describes_packs_bosses_path_pull_spots_and_override_labels() {
        let edits = "[[pack]]\nspawn = 103\nkeep = true\n\n[[pack]]\nspawn = 106\npull_spot = { x = 36.0, y = 1.0, z = 29.0 }\n\n[[pack]]\nspawn = 999\nkeep = false\n";
        let ed = editor(edits);
        assert_eq!(
            ed.stale.len(),
            1,
            "the edit naming no spawn of the route is stale"
        );
        let o = ed.overlay();
        assert_eq!(o.packs.len(), 4);
        assert!(o.path_from_file);
        assert_eq!(o.path.len(), 3);

        let one = pack(&o, 1);
        assert_eq!(one.status, PackStatus::SkippedAuthored);
        assert_eq!(one.plan_order, None);
        assert_eq!(one.members.len(), 3, "one marker per member spawn");
        assert!(
            one.members
                .iter()
                .all(|(_, at)| (at.distance(one.center) - MEMBER_RING).abs() < 1e-3),
            "members ring the centre"
        );
        assert_eq!(one.labels, ["skip (Rust)"]);

        let two = pack(&o, 2);
        assert_eq!(two.status, PackStatus::Kept, "off path, kept by the edit");
        assert_eq!(two.plan_order, Some(1));
        assert_eq!(two.labels, ["edit: keep (spawn 103)"]);
        assert_eq!(two.members, [(103, two.center)]);

        let three = pack(&o, 3);
        assert_eq!(three.status, PackStatus::Planned);
        assert_eq!(three.boss, Some((1, "Rhahk'Zor".to_owned())));
        assert_eq!(three.labels, ["await door 900", "use object 901"]);
        assert_eq!(three.pull_source, PullSource::Generated);
        assert_eq!(three.pull_spot, Vec3::new(20.0, 0.0, 10.0));

        let four = pack(&o, 4);
        assert_eq!(four.boss, Some((2, "Sneed".to_owned())));
        assert!(four.patrol);
        assert_eq!(four.plan_order, Some(3));
        assert_eq!(four.pull_source, PullSource::Edited);
        assert_eq!(four.pull_spot, Vec3::new(36.0, 1.0, 29.0));
        assert_eq!(four.labels, ["wait 8.0 s", "edit: pull spot (spawn 106)"]);

        // Without the edits, the off-path pack is walked past.
        let bare = editor("").overlay();
        assert_eq!(pack(&bare, 2).status, PackStatus::OffPath);
        assert_eq!(
            bare.packs.iter().filter_map(|p| p.plan_order).count(),
            2,
            "packs 3 and 4"
        );
    }

    #[test]
    fn a_route_without_a_walked_path_joins_the_planned_pull_spots() {
        let route = dungeon_route::parse(&ROUTE.replace(
            "path = [ { x = 0.0, y = 0.0, z = 10.0 }, { x = 20.0, y = 0.0, z = 10.0 }, { x = 40.0, y = 0.0, z = 30.0 } ]",
            "",
        ))
        .expect("valid");
        let ed = RouteEditor::new(
            route,
            authored(),
            Vec::new(),
            PathBuf::new(),
            PathBuf::new(),
        );
        let o = ed.overlay();
        assert!(!o.path_from_file);
        assert_eq!(
            o.path,
            [
                Vec3::new(0.0, 0.0, 10.0),
                Vec3::new(20.0, 0.0, 10.0),
                Vec3::new(35.0, 0.0, 28.0)
            ]
        );
    }

    #[test]
    fn toggling_a_pack_writes_only_the_edit_that_changes_the_plan() {
        let mut ed = editor("");
        // Off path → kept → back to the default (no edit at all).
        ed.toggle_keep(1).expect("pack 2 can be kept");
        assert_eq!(ed.planned_ids(), [2, 3, 4]);
        assert_eq!(ed.edits.len(), 1);
        assert_eq!(ed.edits.first().and_then(|edit| edit.keep), Some(true));
        ed.toggle_keep(1).expect("and skipped again");
        assert_eq!(ed.planned_ids(), [3, 4]);
        assert!(ed.edits.is_empty(), "the default needs no edit");
        // A cleared pack is skipped by an edit.
        ed.toggle_keep(2).expect("pack 3 can be skipped");
        assert_eq!(ed.planned_ids(), [4]);
        assert_eq!(
            ed.overlay().packs.get(2).map(|p| p.status),
            Some(PackStatus::SkippedEdit)
        );
        // The Rust overrides' skip cannot be undone by an edit.
        assert!(ed.toggle_keep(0).is_err());
        assert!(ed.unsaved);
    }

    #[test]
    fn edits_of_one_pack_merge_into_one_on_change() {
        let mut ed = editor(
            "[[pack]]\nspawn = 105\nkeep = true\n\n[[pack]]\nspawn = 106\npull_spot = { x = 1.0, y = 2.0, z = 3.0 }\n",
        );
        ed.set_pull_spot(3, Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(ed.edits.len(), 1);
        let edit = ed.edits.first().expect("one edit");
        assert_eq!(edit.spawn, 105);
        assert_eq!(edit.keep, Some(true));
        assert_eq!(
            edit.pull_spot,
            Some(Point {
                x: 4.0,
                y: 5.0,
                z: 6.0
            })
        );
        ed.reset_pull_spot(3);
        assert_eq!(ed.edits.first().and_then(|edit| edit.pull_spot), None);
    }

    #[test]
    fn an_edit_saved_to_disk_reloads_to_the_same_overlay() {
        let dir = std::env::temp_dir().join(format!("nav-viewer-route-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let route_path = dir.join("mine.toml");
        std::fs::write(&route_path, ROUTE).expect("route written");
        let edits_path = default_edits_path(&route_path);
        assert_eq!(edits_path, dir.join("mine.edits.toml"));

        let mut ed = RouteEditor::open(&route_path, &edits_path).expect("no edits file yet");
        ed.authored = authored();
        assert!(ed.edits.is_empty());
        ed.toggle_keep(1).expect("keep the off-path pack");
        ed.set_pull_spot(2, Vec3::new(18.24, -1.5, 10.04));
        ed.save().expect("saved");
        assert!(!ed.unsaved);
        let before = ed.overlay();

        let mut back = RouteEditor::open(&route_path, &edits_path).expect("reloads");
        back.authored = authored();
        let text = std::fs::read_to_string(&edits_path).expect("edits file");
        std::fs::remove_dir_all(&dir).expect("temp dir removed");
        assert_eq!(
            back.edits,
            ed.edits
                .iter()
                .map(|edit| PackEdit {
                    pull_spot: edit.pull_spot.map(|p| Point {
                        x: (p.x * 10.0).round() / 10.0,
                        y: (p.y * 10.0).round() / 10.0,
                        z: (p.z * 10.0).round() / 10.0,
                    }),
                    ..*edit
                })
                .collect::<Vec<_>>()
        );
        let after = back.overlay();
        assert_eq!(
            after
                .packs
                .iter()
                .map(|p| (p.id, p.status))
                .collect::<Vec<_>>(),
            before
                .packs
                .iter()
                .map(|p| (p.id, p.status))
                .collect::<Vec<_>>()
        );
        assert_eq!(pack(&after, 3).pull_spot, Vec3::new(18.2, -1.5, 10.0));
        assert!(text.contains("spawn = 103\nkeep = true"), "{text}");
        assert!(
            text.contains("spawn = 104\npull_spot = { x = 18.2, y = -1.5, z = 10.0 }"),
            "{text}"
        );
    }

    #[test]
    fn the_height_clip_hides_what_is_above_it_and_skipped_packs_can_be_hidden() {
        let o = editor("").overlay();
        let count = |opts: DrawOptions| {
            prims(&o, None, opts)
                .iter()
                .filter(|p| matches!(p, Prim::Ring { .. }))
                .count()
        };
        // Rings: pack ring per pack (4) + a boss ring per boss (2).
        assert_eq!(count(DrawOptions::default()), 6);
        // Pack 4 (and its boss ring) sits at Z 30.
        let clipped = DrawOptions {
            clip_z: Some(20.0),
            ..DrawOptions::default()
        };
        assert_eq!(count(clipped), 4);
        let path_points: usize = prims(&o, None, clipped)
            .iter()
            .map(|p| match p {
                Prim::Polyline { points, .. } => points.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(path_points, 2, "the path point at Z 30 is cut off");
        // Packs 1 (Rust skip) and 2 (off path) are not cleared.
        let cleared_only = DrawOptions {
            skipped: false,
            ..DrawOptions::default()
        };
        assert_eq!(count(cleared_only), 4);
    }

    /// The checked-in Deadmines route opens with its sibling edits file and its Rust overrides:
    /// seven bosses in order, the Iron Clad Door's guard pack carrying its cannon, door, wait and
    /// moved pull spot, and the beach packs skipped.
    #[test]
    fn the_deadmines_route_opens_with_its_rust_overrides_as_labels() {
        let route_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/playerbot/src/dungeon_route/routes/deadmines.toml");
        let ed = RouteEditor::open(&route_path, &default_edits_path(&route_path))
            .expect("the checked-in route and edits open");
        assert!(ed.stale.is_empty(), "no edit names a vanished spawn");
        let o = ed.overlay();
        let bosses: Vec<(usize, &str)> = o
            .packs
            .iter()
            .filter_map(|p| p.boss.as_ref().map(|(n, name)| (*n, name.as_str())))
            .collect();
        assert_eq!(bosses.len(), 7);
        assert_eq!(bosses.first(), Some(&(1, "Rhahk'Zor")));
        assert_eq!(bosses.last(), Some(&(7, "Edwin VanCleef")));
        let guard = ed
            .route
            .pack_of_spawn(3_600_148)
            .map(|p| p.id)
            .expect("the Iron Clad Door's guard is in a pack");
        let guard = pack(&o, guard);
        assert!(
            guard.labels.contains(&"use object 3600003".to_owned()),
            "{:?}",
            guard.labels
        );
        assert!(
            guard.labels.contains(&"await door 3600002".to_owned()),
            "{:?}",
            guard.labels
        );
        assert!(
            guard.labels.contains(&"wait 15.0 s".to_owned()),
            "{:?}",
            guard.labels
        );
        assert_eq!(guard.pull_source, PullSource::Authored);
        let beach = ed
            .route
            .pack_of_spawn(3_600_182)
            .map(|p| p.id)
            .expect("a beach pirate is in a pack");
        assert_eq!(pack(&o, beach).status, PackStatus::SkippedAuthored);
        assert_eq!(
            ed.planned_ids().len(),
            o.packs.iter().filter(|p| p.status.cleared()).count()
        );
    }

    #[test]
    fn selecting_walks_the_packs_and_wraps() {
        let mut ed = editor("");
        ed.select_step(-1);
        assert_eq!(ed.selected, Some(3));
        ed.select_step(1);
        assert_eq!(ed.selected, Some(0));
        ed.select_step(1);
        assert_eq!(ed.selected, Some(1));
    }
}
