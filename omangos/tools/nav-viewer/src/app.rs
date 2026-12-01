//! The eframe application: a left control panel and a central 3D viewport.
//!
//! State lives here; the UI reads it and pushes intents (recolour, run a query, recompute
//! reachability), which are handled by `&mut self` methods outside the widget calls — the egui house
//! style. The mesh is drawn by [`MeshRenderer`] into an offscreen texture we blit as an image; the
//! path, gizmos, border and seam lines are egui primitives projected on top via the camera.

use eframe::egui_wgpu::RenderState;
use egui::{
    Align2, Color32, CornerRadius, FontId, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind,
};
use glam::Vec3;

use nav::NavMap;
use nav_geom::{ADT_SIZE, tile_center, tile_of};

use std::path::PathBuf;

use crate::camera::{self, FlyCamera};
use crate::live::{self, LiveState};
use crate::overlay;
use crate::pick;
use crate::render::{DrawParams, MeshRenderer};
use crate::route::{self, RouteEditor, RouteOverlay};
use crate::scene::{self, ColorMode, NAV_FRONT_CCW, SOLID_FRONT_CCW, Scene, SolidTri, ViewFilter};

/// What `main` hands the app beside the map: the route being edited (`--route`) and the collision
/// geometry (`--route` / `--collision`).
pub struct Extras {
    pub editor: Option<RouteEditor>,
    pub solids: Vec<SolidTri>,
    /// Collision geometry is loaded (and reloaded with the map).
    pub collision: bool,
}

/// The route editor session (`--route`).
struct RouteUi {
    editor: RouteEditor,
    /// The overlay model, rebuilt after every edit (`plan` re-run).
    model: RouteOverlay,
    opts: route::DrawOptions,
    /// A left-click on the walkable surface moves the selected pack's pull spot.
    place_pull: bool,
    status: String,
}

impl RouteUi {
    fn new(editor: RouteEditor) -> Self {
        let model = editor.overlay();
        let status = if editor.stale.is_empty() {
            format!(
                "{} packs, {} hand edits",
                editor.route.packs.len(),
                editor.edits.len()
            )
        } else {
            format!(
                "{} edit(s) name a spawn in no pack (stale) — dropped on save",
                editor.stale.len()
            )
        };
        Self {
            editor,
            model,
            opts: route::DrawOptions::default(),
            place_pull: false,
            status,
        }
    }

    fn refresh(&mut self) {
        self.model = self.editor.overlay();
    }
}

/// How far one `PageUp` / `PageDown` moves the height clip, yards (Shift: five times that).
const CLIP_STEP: f32 = 2.0;
/// How far behind a pack the camera lands when the keyboard selects it, yards.
const FRAME_DIST: f32 = 40.0;
/// A click within this many pixels of a pack's marker selects it.
const SELECT_PX: f32 = 12.0;
/// A collision hit this much nearer than the walkable-surface hit occludes it (a wall, not the
/// floor the walkable surface lies on), yards.
const OCCLUDE_SLACK: f32 = 1.0;

/// The `--live` session the app drives: the UI-side model plus the poller's channels.
pub struct LiveUi {
    /// What the server reported and what the user picked.
    pub state: LiveState,
    /// UI → poller.
    pub commands: tokio::sync::mpsc::UnboundedSender<live::Command>,
    /// Poller → UI, drained each frame.
    pub events: tokio::sync::mpsc::UnboundedReceiver<live::Event>,
    /// Where "Save fixture" writes the drawn snapshots.
    pub fixture_path: PathBuf,
    /// What the overlay draws.
    pub opts: overlay::Options,
    /// Keep the camera on the followed bot.
    pub camera_follow: bool,
    /// Camera distance behind the followed bot, yards.
    pub follow_dist: f32,
}

impl LiveUi {
    /// A fresh session over the poller channels.
    #[must_use]
    pub fn new(
        commands: tokio::sync::mpsc::UnboundedSender<live::Command>,
        events: tokio::sync::mpsc::UnboundedReceiver<live::Event>,
        fixture_path: PathBuf,
    ) -> Self {
        Self {
            state: LiveState::default(),
            commands,
            events,
            fixture_path,
            opts: overlay::Options::default(),
            camera_follow: true,
            follow_dist: 45.0,
        }
    }
}

/// Mouse-look sensitivity, radians per pixel of drag.
const LOOK_SENS: f32 = 0.006;
/// Width (px) of the viewport-edge band that drives continuous turning.
const EDGE_MARGIN: f32 = 22.0;
/// Continuous edge-turn rate, radians/second per pixel of edge penetration.
const EDGE_TURN: f32 = 0.12;

/// What a left-click in the viewport sets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickTarget {
    Start,
    Goal,
    Seed,
}

/// The nav-viewer application state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent view toggles bound to checkboxes, not a state machine"
)]
pub struct ViewerApp {
    nav: NavMap,
    scene: Scene,
    map_name: String,
    camera: FlyCamera,
    renderer: MeshRenderer,

    color_mode: ColorMode,
    show_border: bool,
    show_seams: bool,
    /// The vertex colours are stale and must be rebuilt+reuploaded before the next draw.
    dirty: bool,

    pick_target: PickTarget,
    start: Option<Vec3>,
    goal: Option<Vec3>,
    start_text: String,
    goal_text: String,

    /// The last path (server-frame waypoints) and a label for how it was produced.
    path: Vec<Vec3>,
    path_kind: &'static str,
    los: Option<bool>,
    status: String,

    /// Per-triangle reachability flag (parallel to `scene.tris`) for [`ColorMode::Reachability`].
    reach: Option<Vec<bool>>,
    seed_info: String,

    /// Every ADT with nav data on disk (top-down region map), the ADT radius each click loads, and the
    /// tile the current window is centred on — the click-to-load hopping state.
    tiles: Vec<(i32, i32)>,
    window_radius: i32,
    center_tile: (i32, i32),

    /// The nav artifacts root, for loading another map when a followed bot changes map (`--live`).
    nav_dir: PathBuf,
    /// The live bot overlay session (`--live`), if any.
    live: Option<LiveUi>,

    /// The collision geometry (WMO / doodads / terrain) of the loaded tiles, when loaded.
    solids: Vec<SolidTri>,
    /// Collision geometry is loaded (and reloaded with the map).
    collision: bool,
    show_solids: bool,
    /// The collision vertices are stale and must be reuploaded.
    solids_dirty: bool,
    /// Backface culling (both layers): a ceiling seen from above is not drawn.
    cull_back: bool,
    /// The height clip: hide everything above `clip_z`.
    clip_on: bool,
    clip_z: f32,
    /// The route editor (`--route`), if any.
    route: Option<RouteUi>,
}

impl ViewerApp {
    /// Builds the app, taking ownership of the loaded map and extracted scene.
    #[must_use]
    #[expect(
        clippy::too_many_arguments,
        reason = "the one constructor main hands every loaded piece to"
    )]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        nav: NavMap,
        scene: Scene,
        map_name: String,
        window_radius: i32,
        nav_dir: PathBuf,
        live: Option<LiveUi>,
        extras: Extras,
    ) -> Self {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .expect("nav-viewer requires the wgpu backend");
        let route = extras.editor.map(RouteUi::new);
        let camera = match route.as_ref() {
            Some(r) => {
                let (center, radius) = route::bounds(&r.model);
                FlyCamera::framing(center, radius)
            }
            None => FlyCamera::framing(scene.center(), scene.radius()),
        };
        let renderer = MeshRenderer::new(rs);
        let tiles = nav.available_tiles();
        let center = scene.center();
        let center_tile = tile_of(center.x, center.y);
        // Indoors (an instance, not a continent) the ceilings hide the floors: cull by default.
        let cull_back = tiles.len() <= crate::CONTINENT_ADT_THRESHOLD;
        let clip_z = z_range(&scene, &extras.solids).1;
        ViewerApp {
            nav,
            scene,
            map_name,
            camera,
            renderer,
            color_mode: ColorMode::Area,
            show_border: false,
            show_seams: false,
            dirty: true,
            pick_target: PickTarget::Start,
            start: None,
            goal: None,
            start_text: String::new(),
            goal_text: String::new(),
            path: Vec::new(),
            path_kind: "—",
            los: None,
            status: "click the surface to set start/goal, then run a query".into(),
            reach: None,
            seed_info: String::new(),
            tiles,
            window_radius: window_radius.max(0),
            center_tile,
            nav_dir,
            live,
            show_solids: !extras.solids.is_empty(),
            solids: extras.solids,
            collision: extras.collision,
            solids_dirty: true,
            cull_back,
            clip_on: false,
            clip_z,
            route,
        }
    }

    /// The view filters as they stand.
    fn filter(&self) -> ViewFilter {
        ViewFilter {
            cull_back: self.cull_back,
            clip_z: self.clip_on.then_some(self.clip_z),
        }
    }

    /// Reloads the collision geometry for the current map and window, when it is drawn.
    fn reload_solids(&mut self) {
        if !self.collision {
            return;
        }
        let keys: Vec<(i32, i32)> = if self.tiles.len() > crate::CONTINENT_ADT_THRESHOLD {
            self.nav
                .debug_resident_tiles()
                .map(|(key, _)| key)
                .collect()
        } else {
            self.tiles.clone()
        };
        self.solids = scene::load_solids(&self.nav_dir, &self.map_name, keys);
        self.solids_dirty = true;
    }

    // ---- route editor (`--route`) --------------------------------------------------------------

    /// Selects pack `index` and, when `frame`, turns the camera's position onto it.
    fn select_pack(&mut self, index: Option<usize>, frame: bool) {
        let Some(r) = self.route.as_mut() else {
            return;
        };
        r.editor.selected = index;
        if frame && let Some(pack) = index.and_then(|i| r.model.packs.get(i)) {
            self.camera.pos = pack.center - self.camera.dir() * FRAME_DIST;
        }
    }

    /// Steps the selection to the next / previous pack and frames it.
    fn step_pack(&mut self, step: isize) {
        let Some(r) = self.route.as_mut() else {
            return;
        };
        r.editor.select_step(step);
        let selected = r.editor.selected;
        self.select_pack(selected, true);
    }

    /// Flips the selected pack between cleared and skipped.
    fn toggle_selected(&mut self) {
        let Some(r) = self.route.as_mut() else {
            return;
        };
        let Some(i) = r.editor.selected else {
            r.status = "select a pack first".into();
            return;
        };
        match r.editor.toggle_keep(i) {
            Ok(()) => {
                r.refresh();
                r.status = r.model.packs.get(i).map_or_else(String::new, |p| {
                    format!("pack {}: {}", p.id, p.status.word())
                });
            }
            Err(err) => r.status = err,
        }
    }

    /// Moves the selected pack's pull spot to `at`.
    fn move_pull_spot(&mut self, at: Vec3) {
        let Some(r) = self.route.as_mut() else {
            return;
        };
        let Some(i) = r.editor.selected else {
            r.status = "select a pack first".into();
            return;
        };
        r.editor.set_pull_spot(i, at);
        r.refresh();
        r.status = format!(
            "pack {} pulls from {}",
            r.model.packs.get(i).map_or(0, |p| p.id),
            fmt_point(at)
        );
    }

    /// Resets the selected pack's pull-spot edit.
    fn reset_selected_pull(&mut self) {
        if let Some(r) = self.route.as_mut()
            && let Some(i) = r.editor.selected
        {
            r.editor.reset_pull_spot(i);
            r.refresh();
            r.status = "pull-spot edit removed".into();
        }
    }

    /// Writes the edits file.
    fn save_route(&mut self) {
        if let Some(r) = self.route.as_mut() {
            r.status = match r.editor.save() {
                Ok(()) => format!(
                    "saved {} edit(s) → {}",
                    r.editor.edits.len(),
                    r.editor.edits_path.display()
                ),
                Err(err) => format!("{err:#}"),
            };
        }
    }

    /// Re-reads the route and edits files.
    fn reload_route(&mut self) {
        if let Some(r) = self.route.as_mut() {
            r.status = match r.editor.reload() {
                Ok(()) => {
                    r.refresh();
                    "reloaded from disk".into()
                }
                Err(err) => format!("{err:#}"),
            };
        }
    }

    /// The point on the walkable surface under screen position `sp`, skipping what the view filters
    /// hide, and `None` when drawn collision geometry (a wall) is in front of it.
    fn pick_surface(&self, sp: Pos2, rect: Rect) -> Option<Vec3> {
        let (origin, dir) = self.camera.screen_to_ray(sp, rect);
        let filter = self.filter();
        let eye = self.camera.pos;
        let (_, hit) = pick::pick_visible(
            self.scene.tris.iter().map(|t| t.verts),
            origin,
            dir,
            |verts, hit| filter.shows(verts, NAV_FRONT_CCW, hit, eye),
        )?;
        if self.show_solids
            && let Some((_, wall)) = pick::pick_visible(
                self.solids.iter().map(|t| t.verts),
                origin,
                dir,
                |verts, hit| filter.shows(verts, SOLID_FRONT_CCW, hit, eye),
            )
            && wall.distance(origin) + OCCLUDE_SLACK < hit.distance(origin)
        {
            return None;
        }
        Some(hit)
    }

    /// The route editor's side-panel section.
    fn route_panel(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.route.as_mut() else {
            return;
        };
        let mut intent: Option<RouteIntent> = None;
        ui.heading(format!(
            "Route — {} (map {})",
            r.editor.route.name, r.editor.route.map_id
        ));
        ui.small(format!("route  {}", r.editor.route_path.display()));
        ui.small(format!(
            "edits  {}{}",
            r.editor.edits_path.display(),
            if r.editor.unsaved { "  (unsaved)" } else { "" }
        ));
        let cleared = r.model.packs.iter().filter(|p| p.status.cleared()).count();
        ui.label(format!(
            "{} packs · {cleared} cleared · {} bosses · path {}",
            r.model.packs.len(),
            r.model.packs.iter().filter(|p| p.boss.is_some()).count(),
            if r.model.path_from_file {
                format!("{} points", r.model.path.len())
            } else {
                "not in the file (pull spots joined)".into()
            }
        ));
        ui.label(&r.status);
        ui.horizontal(|ui| {
            ui.checkbox(&mut r.opts.labels, "labels");
            ui.checkbox(&mut r.opts.skipped, "skipped packs");
        });
        ui.checkbox(
            &mut r.place_pull,
            "click places the pull spot (P) · right-drag moves it",
        );
        ui.horizontal(|ui| {
            if ui.button("◀ prev [").clicked() {
                intent = Some(RouteIntent::Step(-1));
            }
            if ui.button("next ] ▶").clicked() {
                intent = Some(RouteIntent::Step(1));
            }
            if ui.button("keep / skip (K)").clicked() {
                intent = Some(RouteIntent::Toggle);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("reset pull spot (R)").clicked() {
                intent = Some(RouteIntent::ResetPull);
            }
            if ui.button("save (Ctrl+S)").clicked() {
                intent = Some(RouteIntent::Save);
            }
            if ui.button("reload").clicked() {
                intent = Some(RouteIntent::Reload);
            }
        });
        if let Some(pack) = r.editor.selected.and_then(|i| r.model.packs.get(i)) {
            pack_details(ui, pack);
        }
        egui::CollapsingHeader::new("Route legend")
            .default_open(false)
            .show(ui, |ui| {
                for (color, text) in route::LEGEND {
                    legend_row(ui, *color, text);
                }
                ui.small(
                    "member markers ring the pack centre (the route file has no spawn positions)",
                );
            });
        egui::CollapsingHeader::new("Packs")
            .default_open(false)
            .show(ui, |ui| {
                if let Some(i) = pack_list(ui, &r.model.packs, r.editor.selected) {
                    intent = Some(RouteIntent::Select(i));
                }
            });
        ui.separator();
        match intent {
            Some(RouteIntent::Step(step)) => self.step_pack(step),
            Some(RouteIntent::Toggle) => self.toggle_selected(),
            Some(RouteIntent::ResetPull) => self.reset_selected_pull(),
            Some(RouteIntent::Save) => self.save_route(),
            Some(RouteIntent::Reload) => self.reload_route(),
            Some(RouteIntent::Select(i)) => self.select_pack(Some(i), true),
            None => {}
        }
    }

    /// The indoor view controls: culling, collision geometry, the height clip.
    fn view_panel(&mut self, ui: &mut egui::Ui) {
        ui.label("Indoors");
        if ui
            .checkbox(
                &mut self.cull_back,
                "cull back faces (C) — hides ceilings from above",
            )
            .changed()
        {
            ui.ctx().request_repaint();
        }
        if self.collision {
            ui.checkbox(
                &mut self.show_solids,
                format!("collision geometry ({} triangles)", self.solids.len()),
            );
        }
        let (lo, hi) = z_range(&self.scene, &self.solids);
        ui.checkbox(&mut self.clip_on, "height clip (H) — hide above Z");
        ui.add_enabled(
            self.clip_on,
            egui::Slider::new(&mut self.clip_z, lo..=hi).text("Z (PgUp / PgDn)"),
        );
        ui.small("C cull · H height clip · PgUp/PgDn clip ±2 (Shift ±10)");
        if self.route.is_some() {
            ui.small(
                "route: click a pack = select · [ ] prev/next · K keep/skip · P click places pull spot · right-drag moves it · R reset pull · Ctrl+S save",
            );
        }
        ui.separator();
    }

    /// The viewport's route and view keys (only while the pointer is over the viewport).
    fn handle_keys(&mut self, ui: &egui::Ui) {
        let (shift, keys) = ui.input_mut(|i| {
            let shift = i.modifiers.shift;
            let save = i.consume_key(egui::Modifiers::COMMAND, egui::Key::S);
            let pressed = |k| i.key_pressed(k);
            (
                shift,
                [
                    pressed(egui::Key::CloseBracket),
                    pressed(egui::Key::OpenBracket),
                    pressed(egui::Key::K),
                    pressed(egui::Key::P),
                    pressed(egui::Key::R),
                    save,
                    pressed(egui::Key::C),
                    pressed(egui::Key::H),
                    pressed(egui::Key::PageUp),
                    pressed(egui::Key::PageDown),
                ],
            )
        });
        let [next, prev, toggle, place, reset, save, cull, clip, up, down] = keys;
        if next {
            self.step_pack(1);
        }
        if prev {
            self.step_pack(-1);
        }
        if toggle {
            self.toggle_selected();
        }
        if place && let Some(r) = self.route.as_mut() {
            r.place_pull = !r.place_pull;
        }
        if reset {
            self.reset_selected_pull();
        }
        if save {
            self.save_route();
        }
        if cull {
            self.cull_back = !self.cull_back;
        }
        if clip {
            self.clip_on = !self.clip_on;
        }
        if up || down {
            let (lo, hi) = z_range(&self.scene, &self.solids);
            let step = if shift { CLIP_STEP * 5.0 } else { CLIP_STEP };
            self.clip_on = true;
            self.clip_z = (self.clip_z + if up { step } else { -step }).clamp(lo, hi);
        }
    }

    /// Paints the route overlay.
    fn draw_route(&self, painter: &egui::Painter, rect: Rect) {
        let Some(r) = self.route.as_ref() else {
            return;
        };
        let opts = route::DrawOptions {
            clip_z: self.filter().clip_z,
            ..r.opts
        };
        let prims = route::prims(&r.model, r.editor.selected, opts);
        let frame = overlay::project(&prims, &self.camera, rect);
        painter.extend(frame.shapes);
        for (pos, text, color) in frame.labels {
            painter.text(
                pos + egui::vec2(8.0, -6.0),
                Align2::LEFT_BOTTOM,
                text,
                FontId::monospace(12.0),
                color,
            );
        }
    }

    // ---- live overlay (`--live`, design D32) ---------------------------------------------------

    /// Drains the poller, sends a changed watch set, loads the followed bot's map / window, and
    /// keeps the camera on it. Runs once per frame before drawing.
    fn live_tick(&mut self) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        while let Ok(event) = live.events.try_recv() {
            live.state.apply(event);
        }
        if let Some(set) = live.state.take_watch_change()
            && live.commands.send(live::Command::Watch(set)).is_err()
        {
            live.state.status = "the poller stopped".into();
        }
        let Some((map_id, pos)) = live.state.follow_target() else {
            return;
        };
        let follow_camera = live.camera_follow;
        let follow_dist = live.follow_dist;
        if live.state.map_id == Some(map_id) {
            // Same map: re-centre the window once the bot walks off it.
            let tile = tile_of(pos.x, pos.y);
            let off = (tile.0 - self.center_tile.0)
                .abs()
                .max((tile.1 - self.center_tile.1).abs());
            if self.tiles.len() > crate::CONTINENT_ADT_THRESHOLD && off > self.window_radius {
                self.reload_window(tile);
            }
        } else {
            live.state.map_id = Some(map_id);
            let name = live.state.map_names.get(&map_id).cloned();
            match name
                .as_deref()
                .and_then(|n| live::nav_folder(&self.nav_dir, n))
            {
                Some(folder) => self.switch_map(&folder, pos),
                None => {
                    self.status = format!(
                        "no nav data under {} for map {map_id} ({}) — drawing the overlay only",
                        self.nav_dir.display(),
                        name.as_deref().unwrap_or("unknown name")
                    );
                }
            }
        }
        if follow_camera {
            self.camera.pos = pos + Vec3::Z * 2.0 - self.camera.dir() * follow_dist;
        }
    }

    /// Opens nav map `folder` for a bot at `pos`: an instance loads whole, a continent a window.
    fn switch_map(&mut self, folder: &str, pos: Vec3) {
        let mut nav = match NavMap::load(&self.nav_dir, folder) {
            Ok(nav) => nav,
            Err(err) => {
                self.status = format!("loading nav map {folder}: {err}");
                return;
            }
        };
        let tiles = nav.available_tiles();
        let loaded = if tiles.len() > crate::CONTINENT_ADT_THRESHOLD {
            nav.load_window((pos.x, pos.y), self.window_radius)
        } else {
            match nav.load_all() {
                Ok(n) => n,
                Err(err) => {
                    self.status = format!("loading nav map {folder}: {err}");
                    return;
                }
            }
        };
        tracing::info!(map = folder, tiles = loaded, "live: nav map loaded");
        self.nav = nav;
        self.tiles = tiles;
        self.map_name = folder.to_string();
        self.scene = Scene::extract(&self.nav);
        self.center_tile = tile_of(pos.x, pos.y);
        self.reach = None;
        self.path.clear();
        self.dirty = true;
        self.reload_solids();
        self.status = format!(
            "{folder}: {loaded} tiles, {} triangles",
            self.scene.tris.len()
        );
    }

    /// The live section of the side panel: status, overlay toggles, legend, the bot list.
    fn live_panel(&mut self, ui: &mut egui::Ui) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        ui.heading("Live bots");
        ui.label(&live.state.status);
        ui.horizontal(|ui| {
            ui.checkbox(&mut live.camera_follow, "camera follows");
            ui.checkbox(&mut live.state.all_on_map, "all bots on this map");
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut live.opts.hostiles, "hostiles");
            ui.checkbox(&mut live.opts.labels, "labels");
        });
        if ui
            .button(format!("Save fixture → {}", live.fixture_path.display()))
            .clicked()
        {
            let drawn = live.state.drawn();
            live.state.status = match crate::fixture::save(&live.fixture_path, &drawn) {
                Ok(()) => format!("saved {} snapshot(s)", drawn.len()),
                Err(err) => format!("{err:#}"),
            };
        }
        egui::CollapsingHeader::new("Legend")
            .default_open(false)
            .show(ui, |ui| {
                for (color, text) in overlay::LEGEND {
                    legend_row(ui, *color, text);
                }
            });
        ui.horizontal(|ui| {
            ui.label("filter");
            ui.text_edit_singleline(&mut live.state.filter);
        });
        let filter = live.state.filter.to_lowercase();
        let rows: Vec<(u64, String)> = live
            .state
            .bots
            .iter()
            .filter(|b| filter.is_empty() || b.name.to_lowercase().contains(&filter))
            .map(|b| {
                (
                    b.handle,
                    format!("{} · map {} · {}", b.name, b.map_id, b.active_fsm),
                )
            })
            .collect();
        ui.small("☑ = overlay · ◉ = follow (loads its map)");
        egui::ScrollArea::vertical()
            .id_salt("live-bots")
            .max_height(260.0)
            .show_rows(ui, 18.0, rows.len(), |ui, range| {
                for (guid, text) in rows.get(range).unwrap_or(&[]) {
                    ui.push_id(*guid, |ui| {
                        ui.horizontal(|ui| {
                            let mut picked = live.state.picked.contains(guid);
                            if ui.checkbox(&mut picked, "").changed() {
                                if picked {
                                    live.state.picked.insert(*guid);
                                } else {
                                    live.state.picked.remove(guid);
                                }
                            }
                            let following = live.state.follow == Some(*guid);
                            if ui.radio(following, "").clicked() {
                                live.state.follow = (!following).then_some(*guid);
                            }
                            ui.small(text);
                        });
                    });
                }
            });
        ui.separator();
    }

    /// Paints the live overlay for the drawn bots.
    fn draw_live(&self, painter: &egui::Painter, rect: Rect) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let drawn = live.state.drawn();
        let prims = overlay::build(&drawn, live.state.follow, live.opts);
        let frame = overlay::project(&prims, &self.camera, rect);
        painter.extend(frame.shapes);
        for (pos, text, color) in frame.labels {
            painter.text(
                pos + egui::vec2(6.0, -6.0),
                Align2::LEFT_BOTTOM,
                text,
                FontId::monospace(12.0),
                color,
            );
        }
    }

    /// Drops the current window and loads a fresh one centred on ADT tile `t`, re-extracting the scene
    /// and framing the camera on it. The click-to-load handler for the region map: hopping across a
    /// continent keeps only one bounded window resident.
    fn reload_window(&mut self, t: (i32, i32)) {
        let center = tile_center(t.0, t.1);
        let loaded = self.nav.debug_reload_window(center, self.window_radius);
        self.scene = Scene::extract(&self.nav);
        self.camera = FlyCamera::framing(self.scene.center(), self.scene.radius());
        self.center_tile = t;
        self.reach = None;
        self.path.clear();
        self.path_kind = "—";
        self.los = None;
        self.seed_info.clear();
        self.dirty = true;
        self.reload_solids();
        self.status = if self.scene.tris.is_empty() {
            format!("tile {t:?} (r={}) has no walkable mesh", self.window_radius)
        } else {
            format!(
                "loaded {loaded} tiles around {t:?} (r={}) — {} triangles",
                self.window_radius,
                self.scene.tris.len()
            )
        };
    }

    /// A top-down clickable map of every ADT with nav data: click a cell to load that region. North is
    /// up, west is left (server frame); green = currently resident, cyan dot = the camera.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "ADT indices are small integers (0..64), exact in f32; the floored click cell is a small in-grid index"
    )]
    fn region_map(&mut self, ui: &mut egui::Ui) {
        if self.tiles.is_empty() {
            return;
        }
        egui::CollapsingHeader::new("Regions — click to load")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("window radius");
                    ui.add(egui::Slider::new(&mut self.window_radius, 0..=6));
                });

                let (mut tx0, mut tx1, mut ty0, mut ty1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
                for &(tx, ty) in &self.tiles {
                    tx0 = tx0.min(tx);
                    tx1 = tx1.max(tx);
                    ty0 = ty0.min(ty);
                    ty1 = ty1.max(ty);
                }
                let cols = (ty1 - ty0 + 1).max(1);
                let rows = (tx1 - tx0 + 1).max(1);
                let avail = ui.available_width().clamp(80.0, 320.0);
                let cell = (avail / cols as f32).clamp(3.0, 16.0);
                let size = egui::vec2(cols as f32 * cell, rows as f32 * cell);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(16, 18, 22));

                let resident: std::collections::HashSet<(i32, i32)> =
                    self.nav.debug_resident_tiles().map(|(k, _)| k).collect();
                // Column from ty (west→east, left→right), row from tx (north→south, top→bottom).
                let cell_rect = |tx: i32, ty: i32| {
                    let x = rect.left() + (ty - ty0) as f32 * cell;
                    let y = rect.top() + (tx - tx0) as f32 * cell;
                    Rect::from_min_size(Pos2::new(x, y), egui::vec2(cell - 1.0, cell - 1.0))
                };
                for &(tx, ty) in &self.tiles {
                    let col = if resident.contains(&(tx, ty)) {
                        Color32::from_rgb(70, 155, 95)
                    } else {
                        Color32::from_rgb(56, 62, 72)
                    };
                    p.rect_filled(cell_rect(tx, ty), CornerRadius::ZERO, col);
                }
                p.rect_stroke(
                    cell_rect(self.center_tile.0, self.center_tile.1),
                    CornerRadius::ZERO,
                    Stroke::new(1.5, Color32::from_rgb(240, 200, 80)),
                    StrokeKind::Inside,
                );
                // Camera position as fractional tile coords: row from world-x (north), col from world-y
                // (west), matching the cell layout.
                let cam_row = 32.0 - self.camera.pos.x / ADT_SIZE;
                let cam_col = 32.0 - self.camera.pos.y / ADT_SIZE;
                let cam = Pos2::new(
                    rect.left() + (cam_col - ty0 as f32) * cell,
                    rect.top() + (cam_row - tx0 as f32) * cell,
                );
                if rect.contains(cam) {
                    p.circle_filled(cam, 3.0, Color32::from_rgb(80, 220, 230));
                }

                if resp.clicked()
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    let ty = ((pos.x - rect.left()) / cell).floor() as i32 + ty0;
                    let tx = ((pos.y - rect.top()) / cell).floor() as i32 + tx0;
                    self.reload_window((tx, ty));
                }
                ui.small(format!(
                    "{} ADTs · green = loaded · cyan = camera · north↑ west←",
                    self.tiles.len()
                ));
            });
    }

    /// Applies a picked world point according to the current [`PickTarget`].
    fn on_pick(&mut self, hit: Vec3) {
        match self.pick_target {
            PickTarget::Start => {
                self.start = Some(hit);
                self.start_text = fmt_point(hit);
            }
            PickTarget::Goal => {
                self.goal = Some(hit);
                self.goal_text = fmt_point(hit);
            }
            PickTarget::Seed => self.set_reach_seed(hit),
        }
    }

    /// Floods reachability from the polygon under `hit` and switches to the reachability colouring.
    fn set_reach_seed(&mut self, hit: Vec3) {
        match self.compute_reach(hit) {
            Some((mask, reachable, total)) => {
                self.reach = Some(mask);
                self.color_mode = ColorMode::Reachability;
                self.dirty = true;
                self.seed_info = format!(
                    "seed tile {:?}: {reachable}/{total} polys reachable",
                    tile_of(hit.x, hit.y)
                );
            }
            None => self.seed_info = "no polygon under the picked point".into(),
        }
    }

    /// Per-triangle reachability from the polygon under `hit`, plus the reachable/total poly counts of
    /// the seed's tile. Intra-tile flood: triangles in other tiles are marked unreachable (an island).
    fn compute_reach(&self, hit: Vec3) -> Option<(Vec<bool>, usize, usize)> {
        let key = tile_of(hit.x, hit.y);
        let mesh = self
            .nav
            .debug_resident_tiles()
            .find(|(k, _)| *k == key)
            .map(|(_, m)| m)?;
        let seed = mesh.poly_at((hit.x, hit.y, hit.z))?;
        let poly_mask = mesh.reachable_from(seed);
        let reachable = poly_mask.iter().filter(|&&r| r).count();
        let total = poly_mask.len();
        let per_tri = self
            .scene
            .tris
            .iter()
            .map(|t| t.tile == key && poly_mask.get(t.poly as usize).copied().unwrap_or(false))
            .collect();
        Some((per_tri, reachable, total))
    }

    /// Runs `find_path` (or `find_path_smooth`) between the current start and goal.
    fn run_path(&mut self, smooth: bool) {
        let (Some(s), Some(g)) = (self.start, self.goal) else {
            self.status = "set both a start and a goal first".into();
            return;
        };
        let (from, to) = (to_tuple(s), to_tuple(g));
        let result = if smooth {
            self.nav.find_path_smooth(from, to)
        } else {
            self.nav.find_path(from, to)
        };
        match result {
            Some(p) if p.len() >= 2 => {
                self.path = p.into_iter().map(to_vec).collect();
                self.path_kind = if smooth {
                    "find_path_smooth"
                } else {
                    "find_path"
                };
                self.status = format!("routed: {} waypoints", self.path.len());
            }
            _ => {
                self.path.clear();
                self.path_kind = "none (None)";
                self.status =
                    "no route — find_path returned None (unreachable in loaded tiles)".into();
            }
        }
    }

    /// Runs `line_of_sight` between the current start and goal, both ways round the reference's
    /// `ignoreM2Model` switch — the pair the GM `los` command prints. `self.los` (what the
    /// 3D view draws) tracks the doodads-block answer, the stricter of the two.
    fn run_los(&mut self) {
        let (Some(s), Some(g)) = (self.start, self.goal) else {
            self.status = "set both a start and a goal first".into();
            return;
        };
        let (from, to) = (to_tuple(s), to_tuple(g));
        let with_m2 = self.nav.line_of_sight(from, to, nav::M2_BLOCKS);
        let without_m2 = self.nav.line_of_sight(from, to, nav::IGNORE_M2);
        self.los = Some(with_m2);
        let word = |clear: bool| if clear { "clear" } else { "blocked" };
        self.status = format!(
            "line_of_sight: doodads block = {}, ignoring M2 = {}",
            word(with_m2),
            word(without_m2)
        );
    }

    /// Parses a `"x, y[, z]"` text box into a server point, snapping Z to the mesh when omitted.
    fn parse_point(&mut self, text: &str) -> Option<Vec3> {
        let nums: Vec<f32> = text
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        match nums.as_slice() {
            [x, y, z] => Some(Vec3::new(*x, *y, *z)),
            [x, y] => {
                let z = self.nav.height_at(*x, *y, 0.0)?;
                Some(Vec3::new(*x, *y, z))
            }
            _ => None,
        }
    }

    // ---- rendering ----------------------------------------------------------------------------

    /// Rebuilds and reuploads the vertex colours if a mode/reachability change dirtied them.
    fn sync_vertices(&mut self, rs: &RenderState) {
        if self.solids_dirty {
            self.renderer
                .upload_solids(rs, &scene::solid_vertex_data(&self.solids));
            self.solids_dirty = false;
        }
        if !self.dirty {
            return;
        }
        let data = self
            .scene
            .vertex_data(self.color_mode, self.reach.as_deref());
        self.renderer.upload_vertices(rs, &data);
        self.dirty = false;
    }

    /// The left control panel.
    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading(format!("nav-viewer — {}", self.map_name));
        ui.label(format!(
            "{} triangles · {} border · {} seam",
            self.scene.tris.len(),
            self.scene.border.len(),
            self.scene.seams.len()
        ));
        ui.separator();
        self.region_map(ui);
        ui.separator();

        ui.label("Surface colour");
        let mut mode = self.color_mode;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut mode, ColorMode::Area, "Area");
            ui.selectable_value(&mut mode, ColorMode::Height, "Height");
            ui.selectable_value(&mut mode, ColorMode::Reachability, "Reach");
        });
        if mode != self.color_mode {
            self.color_mode = mode;
            self.dirty = true;
        }
        ui.checkbox(&mut self.show_border, "Border edges (holes / ADT seams)");
        ui.checkbox(&mut self.show_seams, "Sub-tile seam portals");
        ui.separator();

        ui.label("Click sets");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.pick_target, PickTarget::Start, "Start");
            ui.selectable_value(&mut self.pick_target, PickTarget::Goal, "Goal");
            ui.selectable_value(&mut self.pick_target, PickTarget::Seed, "Reach seed");
        });

        egui::Grid::new("coords").num_columns(2).show(ui, |ui| {
            ui.label("start");
            if ui.text_edit_singleline(&mut self.start_text).lost_focus() {
                self.start = self.parse_point(&self.start_text.clone());
            }
            ui.end_row();
            ui.label("goal");
            if ui.text_edit_singleline(&mut self.goal_text).lost_focus() {
                self.goal = self.parse_point(&self.goal_text.clone());
            }
            ui.end_row();
        });

        ui.horizontal(|ui| {
            if ui.button("find_path").clicked() {
                self.run_path(false);
            }
            if ui.button("smooth").clicked() {
                self.run_path(true);
            }
            if ui.button("line_of_sight").clicked() {
                self.run_los();
            }
        });
        if ui.button("clear path / seed").clicked() {
            self.path.clear();
            self.path_kind = "—";
            self.los = None;
            self.reach = None;
            self.seed_info.clear();
            if self.color_mode == ColorMode::Reachability {
                self.dirty = true;
            }
        }
        ui.separator();

        ui.label(&self.status);
        if let Some(clear) = self.los {
            ui.label(format!("LoS: {}", if clear { "clear" } else { "blocked" }));
        }
        if !self.seed_info.is_empty() {
            ui.label(&self.seed_info);
        }
        if !self.path.is_empty() {
            let z_min = self.path.iter().map(|p| p.z).fold(f32::MAX, f32::min);
            let z_max = self.path.iter().map(|p| p.z).fold(f32::MIN, f32::max);
            ui.label(format!(
                "path {} · Z [{z_min:.1}, {z_max:.1}]",
                self.path_kind
            ));
            if let (Some(s), Some(g)) = (self.start, self.goal) {
                let floor = s.z.min(g.z) - 5.0;
                if z_min < floor {
                    ui.colored_label(
                        Color32::from_rgb(240, 120, 60),
                        format!("⚠ path dips to Z {z_min:.1}, below the endpoints — under-floor?"),
                    );
                }
            }
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    for (i, p) in self.path.iter().enumerate() {
                        ui.monospace(format!("{i:>3}: {:.1}, {:.1}, {:.1}", p.x, p.y, p.z));
                    }
                });
        }
        ui.separator();
        ui.small(format!(
            "WASD fly · E/Q up/down · Shift boost · drag = look (push to edge to keep turning) · scroll = speed ({:.0}/s)",
            self.camera.speed
        ));
    }

    /// Handles pointer + keyboard input over the viewport `resp` for the fly camera and picking.
    fn handle_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect) {
        let dt = ui.input(|i| i.stable_dt).min(0.1);

        // Mouse-drag looks around (1:1). Shoving the cursor to a viewport edge keeps turning past a
        // single mouse sweep, so rotation is unbounded — a warp-free approach that also works on
        // Wayland, where the OS denies the cursor recentering an FPS mouselock would need.
        if resp.dragged_by(PointerButton::Primary) {
            let d = resp.drag_delta();
            self.camera.yaw -= d.x * LOOK_SENS;
            self.camera.pitch -= d.y * LOOK_SENS;
            if let Some(p) = resp.interact_pointer_pos() {
                // Signed penetration into the edge margin (0 in the interior, up to EDGE_MARGIN at
                // the very edge), per axis.
                let ex = (p.x - (rect.right() - EDGE_MARGIN)).max(0.0)
                    - ((rect.left() + EDGE_MARGIN) - p.x).max(0.0);
                let ey = (p.y - (rect.bottom() - EDGE_MARGIN)).max(0.0)
                    - ((rect.top() + EDGE_MARGIN) - p.y).max(0.0);
                if ex != 0.0 || ey != 0.0 {
                    self.camera.yaw -= ex * EDGE_TURN * dt;
                    self.camera.pitch -= ey * EDGE_TURN * dt;
                    ui.ctx().request_repaint();
                }
            }
        }
        // Scroll tunes the base fly speed (a flycam has no "zoom").
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                // While the camera follows a live bot, scroll zooms the follow distance instead.
                match self
                    .live
                    .as_mut()
                    .filter(|l| l.camera_follow && l.state.follow.is_some())
                {
                    Some(live) => {
                        live.follow_dist =
                            (live.follow_dist * (1.0 - scroll * 0.001)).clamp(5.0, 2_000.0);
                    }
                    None => self.camera.speed *= 1.0 + scroll * 0.001,
                }
            }
        }

        // WASD flight — only while the pointer is over the viewport, so typing coordinates in the
        // side panel never moves the camera. Keys read live each frame, so we keep repainting while
        // any is held (egui is otherwise idle between input events).
        if resp.hovered() {
            let (fwd, strafe, lift, shift) = ui.input(|i| {
                let axis = |a: egui::Key, b: egui::Key| {
                    f32::from(i.key_down(a)) - f32::from(i.key_down(b))
                };
                (
                    axis(egui::Key::W, egui::Key::S),
                    axis(egui::Key::D, egui::Key::A),
                    axis(egui::Key::E, egui::Key::Q),
                    i.modifiers.shift,
                )
            });
            let motion = self.camera.dir() * fwd + self.camera.right() * strafe + Vec3::Z * lift;
            if motion.length_squared() > 0.0 {
                let boost = if shift { camera::BOOST } else { 1.0 };
                self.camera.pos += motion.normalize() * self.camera.speed * boost * dt;
                ui.ctx().request_repaint();
            }
        }
        if resp.hovered() {
            self.handle_keys(ui);
        }
        self.camera.clamp();

        // Right-drag moves the selected pack's pull spot along the walkable surface.
        if resp.dragged_by(PointerButton::Secondary)
            && self
                .route
                .as_ref()
                .is_some_and(|r| r.editor.selected.is_some())
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some(hit) = self.pick_surface(pos, rect)
        {
            self.move_pull_spot(hit);
        }

        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            self.on_click(pos, rect);
        }
    }

    /// A left-click in the viewport: place the selected pack's pull spot (in placing mode), select
    /// the pack under the cursor, or else set the current [`PickTarget`].
    fn on_click(&mut self, pos: Pos2, rect: Rect) {
        let placing = self
            .route
            .as_ref()
            .is_some_and(|r| r.place_pull && r.editor.selected.is_some());
        let on_pack = self.route.as_ref().and_then(|r| {
            let opts = route::DrawOptions {
                clip_z: self.filter().clip_z,
                ..r.opts
            };
            route::pack_under(&r.model, pos, SELECT_PX, opts, |p| {
                self.camera.world_to_screen(p, rect)
            })
        });
        let hit = self.pick_surface(pos, rect);
        match (placing, on_pack, hit) {
            (true, _, Some(hit)) => self.move_pull_spot(hit),
            (true, _, None) => {
                if let Some(r) = self.route.as_mut() {
                    r.status = "no walkable surface under the click".into();
                }
            }
            (false, Some(i), _) => {
                self.select_pack(Some(i), false);
                if let Some(r) = self.route.as_mut() {
                    r.status = r
                        .model
                        .packs
                        .get(i)
                        .map_or_else(String::new, |p| format!("pack {} selected", p.id));
                }
            }
            (false, None, Some(hit)) => self.on_pick(hit),
            (false, None, None) => {}
        }
    }

    /// Projects and paints the 2D overlays (lines, path, gizmos) over the mesh image.
    fn draw_overlays(&self, painter: &egui::Painter, rect: Rect) {
        let clip = self.filter().clip_z;
        let seg = |a: Vec3, b: Vec3, stroke: Stroke| {
            if clip.is_some_and(|z| a.z > z || b.z > z) {
                return;
            }
            if let (Some(pa), Some(pb)) = (
                self.camera.world_to_screen(a, rect),
                self.camera.world_to_screen(b, rect),
            ) {
                painter.line_segment([pa, pb], stroke);
            }
        };
        if self.show_border {
            let stroke = Stroke::new(1.0, Color32::from_rgb(210, 70, 70));
            for edge in &self.scene.border {
                seg(edge[0], edge[1], stroke);
            }
        }
        if self.show_seams {
            let stroke = Stroke::new(1.0, Color32::from_rgb(230, 200, 60));
            for edge in &self.scene.seams {
                seg(edge[0], edge[1], stroke);
            }
        }
        // The path corridor.
        let cyan = Color32::from_rgb(60, 220, 230);
        for pair in self.path.windows(2) {
            if let [a, b] = pair {
                seg(*a, *b, Stroke::new(2.5, cyan));
            }
        }
        for p in &self.path {
            if let Some(sp) = self.camera.world_to_screen(*p, rect) {
                painter.circle_filled(sp, 3.0, cyan);
            }
        }
        // Start / goal gizmos.
        self.gizmo(
            painter,
            rect,
            self.start,
            Color32::from_rgb(80, 230, 120),
            "S",
        );
        self.gizmo(
            painter,
            rect,
            self.goal,
            Color32::from_rgb(250, 170, 60),
            "G",
        );
        self.draw_route(painter, rect);
        self.draw_live(painter, rect);
    }

    /// Draws a labelled marker at a server point, if it projects into the viewport.
    fn gizmo(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        p: Option<Vec3>,
        color: Color32,
        label: &str,
    ) {
        if let Some(p) = p
            && let Some(sp) = self.camera.world_to_screen(p, rect)
        {
            painter.circle_filled(sp, 5.0, color);
            painter.text(
                sp + egui::vec2(8.0, -8.0),
                Align2::LEFT_BOTTOM,
                label,
                FontId::monospace(14.0),
                color,
            );
        }
    }
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let Some(rs) = frame.wgpu_render_state() else {
            ui.label("nav-viewer requires the wgpu backend (eframe Renderer::Wgpu).");
            return;
        };
        self.live_tick();

        egui::Panel::left("controls")
            .default_size(320.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.route_panel(ui);
                    self.view_panel(ui);
                    self.live_panel(ui);
                    self.side_panel(ui);
                });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let size = ui.available_size();
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
            self.handle_input(ui, &resp, rect);

            self.sync_vertices(rs);
            let ppp = ui.ctx().pixels_per_point();
            let (w, h) = (to_px(rect.width(), ppp), to_px(rect.height(), ppp));
            self.renderer.ensure_target(rs, w, h);
            let vp = self
                .camera
                .view_proj(rect.width().max(1.0) / rect.height().max(1.0));
            self.renderer.render(
                rs,
                vp,
                DrawParams {
                    filter: self.filter(),
                    solids: self.show_solids,
                },
            );

            if let Some(id) = self.renderer.texture_id {
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                ui.painter().image(id, rect, uv, Color32::WHITE);
            }
            self.draw_overlays(&ui.painter_at(rect), rect);
        });
    }
}

/// What a route-panel widget asked for, handled after the widgets (the egui house style).
#[derive(Clone, Copy)]
enum RouteIntent {
    Step(isize),
    Toggle,
    ResetPull,
    Save,
    Reload,
    Select(usize),
}

/// The selected pack's details.
fn pack_details(ui: &mut egui::Ui, pack: &route::PackView) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.colored_label(
            pack.status.color(),
            format!(
                "pack {} · {} · plan {}",
                pack.id,
                pack.status.word(),
                pack.plan_order
                    .map_or_else(|| "—".to_owned(), |n| n.to_string())
            ),
        );
        if let Some((order, name)) = &pack.boss {
            ui.colored_label(route::BOSS, format!("boss {order}: {name}"));
        }
        if pack.patrol {
            ui.label("patrol");
        }
        ui.small(format!(
            "members: {}",
            pack.members
                .iter()
                .map(|(guid, _)| guid.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        ui.small(format!(
            "pull spot {} ({:?})",
            fmt_point(pack.pull_spot),
            pack.pull_source
        ));
        for label in &pack.labels {
            ui.small(label);
        }
    });
}

/// Every pack as a selectable row; the one clicked, if any.
fn pack_list(
    ui: &mut egui::Ui,
    packs: &[route::PackView],
    selected: Option<usize>,
) -> Option<usize> {
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("route-packs")
        .max_height(260.0)
        .show(ui, |ui| {
            for (i, pack) in packs.iter().enumerate() {
                let boss = pack
                    .boss
                    .as_ref()
                    .map(|(order, name)| format!(" · B{order} {name}"))
                    .unwrap_or_default();
                let text = format!("#{} {}{boss}", pack.id, pack.status.word());
                if ui
                    .selectable_label(
                        selected == Some(i),
                        egui::RichText::new(text).color(pack.status.color()),
                    )
                    .clicked()
                {
                    clicked = Some(i);
                }
            }
        });
    clicked
}

/// One colour-swatch legend row.
fn legend_row(ui: &mut egui::Ui, color: Color32, text: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 10.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::ZERO, color);
        ui.small(text);
    });
}

/// The Z span of the walkable surface and the collision geometry together (the height clip's
/// range).
fn z_range(scene: &Scene, solids: &[SolidTri]) -> (f32, f32) {
    let (lo, hi) = solids
        .iter()
        .flat_map(|t| t.verts)
        .fold((scene.z_min, scene.z_max), |(lo, hi), v| {
            (lo.min(v.z), hi.max(v.z))
        });
    if hi > lo {
        (lo, hi)
    } else {
        (lo - 1.0, lo + 1.0)
    }
}

/// A path point in the nav facade's `(f32, f32, f32)` shape.
fn to_tuple(v: Vec3) -> (f32, f32, f32) {
    (v.x, v.y, v.z)
}

/// The inverse of [`to_tuple`].
fn to_vec(p: (f32, f32, f32)) -> Vec3 {
    Vec3::new(p.0, p.1, p.2)
}

/// Formats a point for a coordinate text box.
fn fmt_point(v: Vec3) -> String {
    format!("{:.1}, {:.1}, {:.1}", v.x, v.y, v.z)
}

/// A points-to-physical-pixels conversion for the offscreen target size (>=1, clamped non-negative).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a viewport dimension in pixels is a small non-negative integer"
)]
fn to_px(points: f32, pixels_per_point: f32) -> u32 {
    (points * pixels_per_point).round().max(1.0) as u32
}
