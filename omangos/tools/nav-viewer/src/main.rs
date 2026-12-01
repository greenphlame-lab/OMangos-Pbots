//! `nav-viewer` — an offline 3D inspector for the generated navmesh.
//!
//! It loads the `data/nav` artifacts a map is built from — the exact bytes the server reads — renders
//! the walkable surface in 3D, and lets you click two points to overlay what `NavMap::find_path` /
//! `find_path_smooth` actually return, or flood-fill reachability from a seed polygon. It answers, by
//! eye, the recurring "can a bot reach X from Y" question that the text probe
//! (`crates/nav/tests/org_nav_probe.rs`) can only answer numerically.
//!
//! Standalone: no running server, no gRPC. `cargo run -p nav-viewer -- Kalimdor --center 1634,-4440`.
//! Once open, the side panel's "Regions" map shows every ADT with nav data — click a cell to hop the
//! window there, so you can browse a whole continent without knowing coordinates or restarting.
//!
//! `--live [ADDR]` (design D32) instead polls a running world server's read-only
//! `WorldInspectService` (default `127.0.0.1:50052`) and overlays the picked bots' spatial intent —
//! targets, master, paths, leash, formation slot, flee / pull-return / hold spots, nearby hostiles —
//! loading the navmesh of whichever map the followed bot is on. `--headless --fixture <file>`
//! renders one overlay frame from a recorded snapshot fixture, for CI.
//!
//! `--route <dungeon>.toml` is the dungeon route editor: it opens the route's map (its map id
//! resolved through `Map.dbc`) with the collision geometry, overlays the packs, bosses, walked
//! path, pull spots and the dungeon's Rust overrides, and edits the route's `<dungeon>.edits.toml`
//! (keep / skip a pack, move its pull spot). Backface culling and a height clip see into indoor
//! maps. `docs/bots/adding-a-dungeon.md` walks through it; with `--headless` it renders one
//! overlay frame and exits.

mod app;
mod camera;
mod fixture;
mod headless;
mod live;
mod overlay;
mod pick;
mod render;
mod route;
mod scene;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use nav::NavMap;

use crate::app::{LiveUi, ViewerApp};
use crate::scene::Scene;

/// Offline 3D navmesh inspector.
#[derive(Parser)]
#[command(
    name = "nav-viewer",
    about = "Offline 3D inspector for the generated navmesh"
)]
struct Cli {
    /// Map name — the folder under `<nav-dir>/rnav`, e.g. `Kalimdor` or `WailingCaverns`. Optional
    /// with `--live` (the followed bot's map is loaded) and `--fixture`.
    #[arg(required_unless_present_any = ["model", "live", "fixture", "route"])]
    map: Option<String>,
    /// Live bot overlay: poll the world server's inspection gRPC endpoint (`[inspect]` enabled,
    /// loopback) for bots and their spatial section.
    #[arg(
        long,
        value_name = "ADDR",
        num_args = 0..=1,
        default_missing_value = "127.0.0.1:50052"
    )]
    live: Option<String>,
    /// Live poll interval, milliseconds.
    #[arg(long, default_value_t = 500)]
    poll_ms: u64,
    /// Where the live mode's "Save fixture" button writes the drawn snapshots.
    #[arg(long, default_value = "nav-viewer-fixture.pb")]
    record: PathBuf,
    /// With `--headless`: render one live-overlay frame from this recorded snapshot fixture and
    /// fail if it draws nothing.
    #[arg(long, value_name = "FILE")]
    fixture: Option<PathBuf>,
    /// Probe a transport model's navmesh (`<nav-dir>/gameobjects/go<display>.navtile`) instead of a
    /// map: a boat or zeppelin deck, an elevator car. Always windowless.
    #[arg(long, value_name = "DISPLAY_ID")]
    model: Option<u32>,
    /// Server-frame centre `X,Y` to load an ADT window around (for continents). Ignored with `--all`.
    #[arg(long, value_parser = parse_xy)]
    center: Option<(f32, f32)>,
    /// ADT radius around `--center` (each ADT is ~533 yd). A radius of 2 loads a 5×5 tile window.
    #[arg(long, default_value_t = 2)]
    adt_radius: i32,
    /// Load the whole map (right for instances; heavy for continents). Overrides `--center`.
    #[arg(long)]
    all: bool,
    /// Nav artifacts root — the directory containing `rnav/<map>`.
    #[arg(long, default_value = "data/nav")]
    nav_dir: PathBuf,
    /// Run the windowless smoke probe (load + sample queries, then exit) instead of the GUI.
    #[arg(long)]
    headless: bool,
    /// Review and fix a dungeon route (`crates/playerbot/src/dungeon_route/routes/<dungeon>.toml`):
    /// opens the route's map and overlays its packs, bosses, walked path, pull spots and overrides.
    /// The map name is optional with it (resolved from the route's map id through `Map.dbc`).
    #[arg(long, value_name = "ROUTE_TOML")]
    route: Option<PathBuf>,
    /// The route's edits file, which the editor saves to. Default: the route's sibling
    /// `<name>.edits.toml`.
    #[arg(long, value_name = "EDITS_TOML", requires = "route")]
    edits: Option<PathBuf>,
    /// The `Map.dbc` directory `--route` resolves its map id with.
    #[arg(long, default_value = "data/dbc")]
    dbc_dir: PathBuf,
    /// Also draw the collision geometry (WMO walls, floors, ceilings and doodads from the
    /// `.navbvh` artifacts). Always on with `--route`.
    #[arg(long)]
    collision: bool,
}

/// The nav folder of route map `map_id`: its `Map.dbc` internal name, matched case-insensitively
/// against the folders under `<nav_dir>/rnav`.
fn route_map_folder(
    nav_dir: &std::path::Path,
    dbc_dir: &std::path::Path,
    map_id: u32,
) -> Result<String> {
    let dbc = dbc::Dbc::load(dbc_dir).with_context(|| {
        format!(
            "loading the DBCs from {} to resolve route map {map_id} (or pass the nav folder name as the MAP argument)",
            dbc_dir.display()
        )
    })?;
    let internal = dbc
        .map_internal_name(map_id)
        .with_context(|| format!("map {map_id} is not in Map.dbc"))?;
    live::nav_folder(nav_dir, internal).with_context(|| {
        format!(
            "no nav folder for {internal} (map {map_id}) under {}",
            nav_dir.join("rnav").display()
        )
    })
}

/// Above this many ADTs, a map is treated as a continent: too big to load whole, so the no-`--center`
/// default loads a bounded window instead. Well clear of the largest instance and far below a continent.
pub(crate) const CONTINENT_ADT_THRESHOLD: usize = 128;

/// The server-frame centre of the ADT nearest the centroid of `tiles` — a sensible default view for a
/// continent loaded without `--center`, landing on real mesh near the middle of the data.
#[expect(
    clippy::cast_precision_loss,
    reason = "ADT indices are small integers (0..64), exact in f32"
)]
fn default_center(tiles: &[(i32, i32)]) -> (f32, f32) {
    let n = tiles.len().max(1) as f32;
    let (sx, sy) = tiles.iter().fold((0.0, 0.0), |(ax, ay), &(tx, ty)| {
        (ax + tx as f32, ay + ty as f32)
    });
    let (cx, cy) = (sx / n, sy / n);
    let best = tiles
        .iter()
        .min_by(|a, b| {
            let da = (a.0 as f32 - cx).hypot(a.1 as f32 - cy);
            let db = (b.0 as f32 - cx).hypot(b.1 as f32 - cy);
            da.total_cmp(&db)
        })
        .copied()
        .unwrap_or((32, 32));
    nav_geom::tile_center(best.0, best.1)
}

/// Parses a `"X,Y"` server coordinate pair.
fn parse_xy(s: &str) -> Result<(f32, f32), String> {
    let (x, y) = s.split_once(',').ok_or_else(|| "expected X,Y".to_owned())?;
    let x = x.trim().parse().map_err(|err| format!("X: {err}"))?;
    let y = y.trim().parse().map_err(|err| format!("Y: {err}"))?;
    Ok((x, y))
}

/// Opens `--route` and its edits file (`--edits`, default the sibling `<name>.edits.toml`).
fn open_route(cli: &Cli) -> Result<Option<route::RouteEditor>> {
    let Some(path) = cli.route.as_deref() else {
        return Ok(None);
    };
    let edits = cli
        .edits
        .clone()
        .unwrap_or_else(|| route::default_edits_path(path));
    let editor = route::RouteEditor::open(path, &edits)?;
    tracing::info!(
        route = %path.display(),
        edits = %edits.display(),
        map_id = editor.route.map_id,
        packs = editor.route.packs.len(),
        hand_edits = editor.edits.len(),
        stale_edits = editor.stale.len(),
        "route opened"
    );
    Ok(Some(editor))
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    let cli = Cli::parse();
    if let Some(display_id) = cli.model {
        return headless::probe_model(&cli.nav_dir, display_id);
    }
    if let Some(path) = cli.fixture.as_deref() {
        anyhow::ensure!(
            cli.headless,
            "--fixture renders a headless overlay frame; pass --headless with it"
        );
        let snapshots = fixture::load(path)?;
        let stats = headless::render_overlay(&snapshots)?;
        tracing::info!(?stats, fixture = %path.display(), "overlay fixture rendered");
        return Ok(());
    }
    let editor = open_route(&cli)?;
    // `--live` without a map starts empty and loads the followed bot's map on demand; the
    // placeholder name resolves to no nav folder (an absent map opens empty, it is not an error).
    let map = match (cli.map.clone(), editor.as_ref(), cli.live.is_some()) {
        (Some(map), _, _) => map,
        (None, Some(editor), _) => {
            route_map_folder(&cli.nav_dir, &cli.dbc_dir, editor.route.map_id)?
        }
        (None, None, true) => "(no map — follow a bot)".to_string(),
        (None, None, false) => {
            anyhow::bail!("a map name is required without --model / --live / --route")
        }
    };

    let mut nav =
        NavMap::load(&cli.nav_dir, &map).with_context(|| format!("loading nav map {map}"))?;
    let loaded = if cli.all {
        nav.load_all().context("load_all")?
    } else if let Some(center) = cli.center {
        nav.load_window(center, cli.adt_radius)
    } else {
        // No `--center` and not `--all`: an instance (a handful of ADTs) loads fully, but a continent
        // is gigabytes of mesh — loading it all is unusably slow and overruns the GPU buffer limit — so
        // load a bounded window at a central ADT and let the in-app "Regions" map drive the rest.
        let tiles = nav.available_tiles();
        if tiles.len() > CONTINENT_ADT_THRESHOLD {
            let center = default_center(&tiles);
            tracing::info!(
                adts = tiles.len(),
                center = ?center,
                "large map — loading a window at a central ADT; use the Regions map or --center to move"
            );
            nav.load_window(center, cli.adt_radius)
        } else {
            nav.load_all().context("load_all")?
        }
    };
    tracing::info!(map = %map, tiles = loaded, "nav loaded");

    let scene = Scene::extract(&nav);
    tracing::info!(
        triangles = scene.tris.len(),
        border_edges = scene.border.len(),
        seam_portals = scene.seams.len(),
        "scene extracted"
    );
    if scene.tris.is_empty() && cli.live.is_none() {
        tracing::warn!(
            "no walkable triangles loaded — check the map name and that --center/--all covers nav data"
        );
    }

    let collision = cli.collision || editor.is_some();
    let solids = if collision {
        let solids = scene::load_solids(&cli.nav_dir, &map, solid_tiles(&nav));
        tracing::info!(triangles = solids.len(), "collision geometry loaded");
        solids
    } else {
        Vec::new()
    };

    if cli.headless {
        headless::probe(&mut nav, &scene);
        if let Some(editor) = editor.as_ref() {
            headless::render_route(editor, &solids)?;
        }
        return Ok(());
    }
    let extras = app::Extras {
        editor,
        solids,
        collision,
    };
    run_gui(&cli, nav, scene, map, extras)
}

/// The tiles whose collision geometry is drawn: every tile of an instance (it loads whole), the
/// resident window of a continent.
fn solid_tiles(nav: &NavMap) -> Vec<(i32, i32)> {
    let tiles = nav.available_tiles();
    if tiles.len() > CONTINENT_ADT_THRESHOLD {
        nav.debug_resident_tiles().map(|(key, _)| key).collect()
    } else {
        tiles
    }
}

/// Opens the viewer window (and, with `--live`, the inspection poller) over the loaded map.
fn run_gui(
    cli: &Cli,
    nav: NavMap,
    scene: Scene,
    map_name: String,
    extras: app::Extras,
) -> Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("OMaNGOS nav-viewer — {map_name}"))
            .with_inner_size([1280.0, 820.0]),
        ..Default::default()
    };
    let radius = cli.adt_radius;
    let nav_dir = cli.nav_dir.clone();
    // The live poller's runtime outlives `run_native` (which blocks until the window closes); the
    // app only holds the channel ends.
    let runtime = match cli.live {
        Some(_) => Some(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .thread_name("nav-viewer-live")
                .build()
                .context("build Tokio runtime")?,
        ),
        None => None,
    };
    let live = runtime
        .as_ref()
        .zip(cli.live.as_deref())
        .map(|(runtime, addr)| {
            (
                runtime.handle().clone(),
                live::endpoint_uri(addr),
                Duration::from_millis(cli.poll_ms.max(50)),
            )
        });
    let record = cli.record.clone();
    eframe::run_native(
        "nav-viewer",
        options,
        Box::new(move |cc| {
            let live_ui = live.as_ref().map(|(runtime, endpoint, poll)| {
                let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
                let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
                tracing::info!(%endpoint, ?poll, "live: polling the inspection service");
                runtime.spawn(live::run(
                    endpoint.clone(),
                    *poll,
                    command_rx,
                    event_tx,
                    cc.egui_ctx.clone(),
                ));
                LiveUi::new(command_tx, event_rx, record.clone())
            });
            Ok(Box::new(ViewerApp::new(
                cc, nav, scene, map_name, radius, nav_dir, live_ui, extras,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("eframe: {err}"))?;
    Ok(())
}
