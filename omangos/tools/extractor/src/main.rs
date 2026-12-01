//! `extractor` — the client-data extraction pipeline for OMaNGOS.
//!
//! upstream: classic/contrib/extractor (the C++ map/DBC extractor)
//!
//! Pulls artifacts out of the retail 1.12.1 client's MPQ archives so the server can consume them
//! without depending on a client install at runtime: DBC tables, the cinematic fly-by camera models,
//! terrain height tiles and the navigation meshes. The client data is read with the pure-Rust
//! `wow_mpq` crate, honouring the patch-override chain (`dbc.MPQ` < `patch.MPQ` < `patch-2.MPQ`).

use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use clap::{Args, Parser, Subcommand};
use terrain::{HeightTile, LiquidGrids};
use tracing_subscriber::EnvFilter;
use wow_dbc::DbcTable;
use wow_dbc::vanilla_tables::map::Map;
use wow_mpq::PatchChain;

#[derive(Parser)]
#[command(
    name = "extractor",
    about = "Extract client data (DBC, later maps) from the 1.12.1 client"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Extract the DBC tables into `<out>/dbc`.
    Dbc(DbcArgs),
    /// Extract every map's terrain height tiles into `<out>/maps`.
    Maps(MapsArgs),
    /// Extract the cinematic fly-by camera models into `<out>/cameras`.
    Cameras(CamerasArgs),
    /// Build navigation meshes + line-of-sight geometry into `<out>/nav` (ADR 0005).
    Nav(NavArgs),
    /// Extract the collidable game-object display models into `<out>/nav/gameobject_models.navgo`.
    ///
    /// This is the map-independent half of the nav build: the collision mesh of every
    /// `GameObjectDisplayInfo` model, which the server places into each map's dynamic tree as game
    /// objects spawn (doors, summoned ice blocks). It reads no map data and never touches, deletes
    /// or rebuilds a navmesh tile, so it is safe against a populated `data/` — and it always
    /// overwrites, so re-running it after a client patch refreshes the artifact.
    GameobjectModels(GameobjectModelsArgs),
    /// Rebuild the transport navmeshes (`<out>/nav/gameobjects/go<display>.navtile`) from an
    /// existing `<out>/nav/gameobject_models.navgo`.
    ///
    /// The decks of the boats and the zeppelin and the cars of the elevators, which a passenger the
    /// server walks across one paths on (`gameobject-models` writes them too). Needs no client: it
    /// reads only the model artifact, and it never touches a map's navmesh tiles.
    GameobjectNavmeshes(GameobjectNavmeshesArgs),
    /// Extract everything the server consumes into `<out>/{dbc,cameras,maps,nav}`.
    All(AllArgs),
}

#[derive(Args)]
struct DbcArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root; the `.dbc` files land in `<out>/dbc` (created if absent).
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct MapsArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root; the `.map` height tiles land in `<out>/maps` (created if absent).
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct CamerasArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root; the camera `.m2` models land in `<out>/cameras` (created if absent).
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct NavArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root; the generated `BVH/` and `Nav/` land in `<out>/nav` (created if absent).
    #[arg(long)]
    out: PathBuf,
    /// Map internal names to build; defaults to every map in `Map.dbc`.
    #[arg(long)]
    maps: Vec<String>,
    /// Worker threads per map: a map's 64×64 tiles fan out across this many workers, so one big
    /// continent uses every core instead of one. Maps themselves build one at a time. Peak memory
    /// scales with this (each worker caches the map's models), so match it to cores/RAM — defaults
    /// to the machine's logical core count.
    #[arg(long, default_value_t = default_threads())]
    threads: u32,
    /// The movement-map generator config: per-map and per-tile Recast overrides (slope, climb,
    /// region sizes…) as a JSON object keyed by map id, in the reference `MoveMapGen`'s
    /// `--configInputPath` format. Defaults to the reference's own `config.json`.
    #[arg(long)]
    mmap_config: Option<PathBuf>,
}

#[derive(Args)]
struct GameobjectModelsArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root; the artifact lands at `<out>/nav/gameobject_models.navgo` (created if absent).
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct GameobjectNavmeshesArgs {
    /// Data root holding `nav/gameobject_models.navgo`; the navmeshes land in `<out>/nav/gameobjects`.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct AllArgs {
    /// Path to the 1.12.1 client install (the directory containing `Data/`).
    #[arg(long)]
    client: PathBuf,
    /// Data root the server points at (`<out>/{dbc,cameras,maps,nav}` are created).
    #[arg(long)]
    out: PathBuf,
    /// Worker threads per map: a map's 64×64 tiles fan out across this many workers, so one big
    /// continent uses every core instead of one. Maps themselves build one at a time. Peak memory
    /// scales with this (each worker caches the map's models), so match it to cores/RAM — defaults
    /// to the machine's logical core count.
    #[arg(long, default_value_t = default_threads())]
    threads: u32,
}

/// The MPQ archives that hold DBC data, lowest priority first; later patches override earlier files.
///
/// upstream: the client's load order — `dbc.MPQ` is the base, `patch.MPQ`/`patch-2.MPQ` override it.
/// Higher priority wins in `wow_mpq`'s `PatchChain`.
const DBC_ARCHIVES: [(&str, i32); 3] = [("dbc.MPQ", 0), ("patch.MPQ", 100), ("patch-2.MPQ", 200)];

/// The locale directories a 1.12 client may carry under `Data/`, and the names their DBC tables are
/// extracted into under `<out>/dbc/`.
///
/// This is upstream's `fullLocaleNameList` verbatim — `enGB` included, because the European English
/// client installs to `Data/enGB/` and the server probes both names for the same slot 0.
///
/// upstream: classic/src/game/Globals/Locales.cpp `fullLocaleNameList`
const LOCALE_NAMES: [&str; 8] = [
    "enUS", "enGB", "koKR", "frFR", "deDE", "zhCN", "zhTW", "esES",
];

/// The MPQ archives that hold the cinematic camera models, lowest priority first.
/// `CinematicCamera.dbc` (which names them) lives in `dbc.MPQ`, the `Cameras\*.m2` models
/// themselves in `model.MPQ`; the patches override both.
const CAMERA_ARCHIVES: [(&str, i32); 4] = [
    ("dbc.MPQ", 0),
    ("model.MPQ", 1),
    ("patch.MPQ", 100),
    ("patch-2.MPQ", 200),
];

/// The MPQ archives that hold map data, lowest priority first. `Map.dbc` lives in `dbc.MPQ`, the
/// `World\Maps\*` ADT/WDT terrain in `terrain.MPQ`; the patches override both.
const MAP_ARCHIVES: [(&str, i32); 4] = [
    ("dbc.MPQ", 0),
    ("terrain.MPQ", 1),
    ("patch.MPQ", 100),
    ("patch-2.MPQ", 200),
];

/// Default nav worker count: the machine's logical cores, or 4 if the platform won't report them.
fn default_threads() -> u32 {
    std::thread::available_parallelism().map_or(4, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    match Cli::parse().command {
        Command::Dbc(args) => extract_dbc(&args.client, &args.out.join("dbc")),
        Command::Maps(args) => extract_maps(&args.client, &args.out.join("maps")),
        Command::Cameras(args) => {
            extract_cameras(&args.client, &args.out.join("cameras")).map(|_| ())
        }
        Command::Nav(args) => build_nav(
            &args.client,
            &args.out.join("nav"),
            &args.maps,
            args.threads,
            args.mmap_config.as_deref(),
        ),
        Command::GameobjectModels(args) => {
            build_gameobject_models(&args.client, &args.out.join("nav"))
        }
        Command::GameobjectNavmeshes(args) => {
            let nav_dir = args.out.join("nav");
            let written = nav::build_gameobject_navmeshes(&nav_dir, nav::ModelArtifact::Regenerate)
                .map_err(|err| anyhow!("building transport navmeshes: {err}"))?;
            tracing::info!(written, nav = %nav_dir.display(), "transport navmeshes built");
            Ok(())
        }
        Command::All(args) => {
            extract_dbc(&args.client, &args.out.join("dbc"))?;
            extract_cameras(&args.client, &args.out.join("cameras"))?;
            extract_maps(&args.client, &args.out.join("maps"))?;
            // Ahead of the nav pass, and unconditionally: `nav` skips an already-built map before it
            // would reach the model pass, so on a populated data root this is the only thing that
            // refreshes the artifact. The reference orders it the same way — `vmap_extractor`'s
            // `main` runs `ExtractGameobjectModels()` on every invocation.
            build_gameobject_models(&args.client, &args.out.join("nav"))?;
            build_nav(&args.client, &args.out.join("nav"), &[], args.threads, None)
        }
    }
}

/// Extracts the collidable game-object display models into `<out>/gameobject_models.navgo`.
///
/// Map-independent and self-contained: it reads only `GameObjectDisplayInfo.dbc` and the models it
/// names, so nothing under `rnav/` is read, written or removed. It always overwrites — an operator
/// re-running after a client patch wants the fresh models, and unlike the per-map nav build there is
/// no repeated-work reason to keep a stale file.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/vmapexport.cpp` (`ExtractGameobjectModels()`
/// in `main`, a whole binary invocation of its own, writing its output with `"wb"` every run)
fn build_gameobject_models(client: &Path, out: &Path) -> Result<()> {
    let data = client.join("Data");
    tracing::info!(client = %client.display(), out = %out.display(), "extracting gameobject collision models");
    nav::build_gameobject_models(&data, out, nav::ModelArtifact::Regenerate)
        .map_err(|err| anyhow!("extracting gameobject collision models: {err}"))?;
    Ok(())
}

/// Builds the navigation artifacts (`rnav/<map>`) from the client install with the pure-Rust nav
/// stack. With no explicit list, every map in `Map.dbc` is built; already-built maps (a non-empty
/// `rnav/<map>/`) are skipped, so re-runs are incremental — delete a map's directory to force its
/// rebuild. A map that fails to build (WMO-only test maps, unused ids) is logged and skipped rather
/// than aborting the rest. The skip happens before the map's build, so it also skips the
/// map-independent game-object model artifact that build would otherwise write — `gameobject-models`
/// is the path that produces that against an already-built data root.
///
/// Each map builds in its own child `extractor nav --maps <one> --threads <threads>` process, one
/// map at a time: the extractor's model cache grows for the life of a process and never shrinks, so
/// a 40-map loop in one process climbs into the OOM killer — the child exit is what returns the
/// memory. Within a child, the map's 64×64 tiles fan out across `--threads` workers, so a single
/// continent (Kalimdor is ~1000 populated tiles, its long pole) uses every core instead of one.
/// Peak memory ≈ `threads` × one map's model set; the child exit reclaims it before the next map.
fn build_nav(
    client: &Path,
    out: &Path,
    maps: &[String],
    threads: u32,
    mmap_config: Option<&Path>,
) -> Result<()> {
    let data = client.join("Data");
    // A single named map builds in-process: this is the child (and the manual one-map) form.
    if let [map] = maps {
        let built = out.join("rnav").join(map);
        if std::fs::read_dir(&built).is_ok_and(|mut dir| dir.next().is_some()) {
            tracing::info!(map = %map, built = %built.display(), "navigation data already built; skipping (delete the directory to rebuild)");
            return Ok(());
        }
        let generator = generator_config(mmap_config)?;
        // The generator config is keyed by `Map.dbc` id.
        let mut chain = open_chain(client, &MAP_ARCHIVES)?;
        let map_id = map_directories(&mut chain)?
            .into_iter()
            .find_map(|(id, name)| (name == *map).then_some(id))
            .with_context(|| format!("{map} is not a map in Map.dbc"))?;
        tracing::info!(map = %map, map_id, threads, "building navigation data (this takes a while)");
        let started = std::time::Instant::now();
        let target = nav::NavBuildMap {
            id: map_id,
            name: map,
        };
        nav::build_nav_data(&data, out, target, &generator, threads)
            .map_err(|err| anyhow::anyhow!("building nav data for {map}: {err}"))?;
        tracing::info!(map = %map, elapsed = ?started.elapsed(), "navigation data built");
        return Ok(());
    }
    let maps: Vec<String> = if maps.is_empty() {
        let mut chain = open_chain(client, &MAP_ARCHIVES)?;
        map_directories(&mut chain)?
            .into_iter()
            .map(|(_, name)| name)
            .collect()
    } else {
        maps.to_vec()
    };
    let exe = std::env::current_exe().context("resolving the extractor binary path")?;
    let nav_root = out
        .parent()
        .context("the nav output directory has no parent to pass to child builds")?;

    // Queue the maps that still need building (a non-empty `rnav/<map>/` means it's already done;
    // delete the directory to force a rebuild).
    let mut todo: VecDeque<&String> = VecDeque::new();
    for map in &maps {
        let built = out.join("rnav").join(map);
        if std::fs::read_dir(&built).is_ok_and(|mut dir| dir.next().is_some()) {
            tracing::info!(map = %map, built = %built.display(), "navigation data already built; skipping (delete the directory to rebuild)");
        } else {
            todo.push_back(map);
        }
    }

    // Build one map at a time, each child fanning its tiles across `threads` workers. Running maps
    // serially keeps the cores saturated by intra-map parallelism without oversubscribing them (or
    // multiplying peak memory) the way concurrent continents would; the child exit reclaims the
    // model cache before the next map starts.
    let total = todo.len();
    let threads = threads.max(1);
    tracing::info!(
        maps = total,
        threads,
        "building navigation data (this takes a while)"
    );
    let mut failed = 0usize;
    while let Some(map) = todo.pop_front() {
        tracing::info!(map = %map, "nav build started");
        let mut child = std::process::Command::new(&exe);
        child
            .arg("nav")
            .arg("--client")
            .arg(client)
            .arg("--out")
            .arg(nav_root)
            .arg("--maps")
            .arg(map)
            .arg("--threads")
            .arg(threads.to_string());
        if let Some(config) = mmap_config {
            child.arg("--mmap-config").arg(config);
        }
        let status = child
            .status()
            .with_context(|| format!("spawning the nav build for {map}"))?;
        if status.success() {
            tracing::info!(map = %map, "nav build finished");
        } else {
            failed += 1;
            tracing::warn!(map = %map, %status, "navigation build failed; skipping map");
        }
    }
    tracing::info!(maps = total, failed, "navigation pass complete");
    Ok(())
}

/// The movement-map generator config: the file at `path`, or the reference's own `config.json`.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::MapBuilder` (`configInputPath`)
fn generator_config(path: Option<&Path>) -> Result<nav::GeneratorConfig> {
    let Some(path) = path else {
        return Ok(nav::GeneratorConfig::upstream());
    };
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the mmap generator config {}", path.display()))?;
    nav::GeneratorConfig::from_json(&text).map_err(|err| anyhow!("{}: {err}", path.display()))
}

/// Opens the client's MPQ patch chain from the given `(archive, priority)` set under `<client>/Data`.
fn open_chain(client: &Path, archives: &[(&str, i32)]) -> Result<PatchChain> {
    let data = client.join("Data");
    let mut chain = PatchChain::new();
    for &(archive, priority) in archives {
        let path = data.join(archive);
        if path.exists() {
            chain
                .add_archive(&path, priority)
                .with_context(|| format!("opening {}", path.display()))?;
            tracing::info!(archive, priority, "added MPQ to chain");
        } else {
            tracing::warn!(archive, "MPQ not found; skipping");
        }
    }
    ensure!(
        chain.archive_count() > 0,
        "no source archives found under {}",
        data.display()
    );
    Ok(chain)
}

/// Extracts every `DBFilesClient\*.dbc` entry from the client's MPQ chain into `out`, then each
/// installed locale's tables into `<out>/<locale>/`.
fn extract_dbc(client: &Path, out: &Path) -> Result<()> {
    let mut chain = open_chain(client, &DBC_ARCHIVES)?;
    dump_dbc_entries(&mut chain, out)?;
    extract_locale_dbc(client, out);
    Ok(())
}

/// Writes every `DBFilesClient\*.dbc` entry of `chain` into `out`, flattened to its basename.
fn dump_dbc_entries(chain: &mut PatchChain, out: &Path) -> Result<usize> {
    let dbc_files: Vec<String> = chain
        .list()
        .context("listing MPQ contents")?
        .into_iter()
        .map(|entry| entry.name)
        .filter(|name| is_dbc(name))
        .collect();
    ensure!(
        !dbc_files.is_empty(),
        r"no DBFilesClient\*.dbc entries found — is the listfile present and is this a vanilla client?"
    );

    fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    for name in &dbc_files {
        let bytes = chain
            .read_file(name)
            .with_context(|| format!("reading {name} from the MPQ chain"))?;
        let dest = out.join(basename(name));
        fs::write(&dest, &bytes).with_context(|| format!("writing {}", dest.display()))?;
    }
    tracing::info!(count = dbc_files.len(), out = %out.display(), "extracted DBC files");
    Ok(dbc_files.len())
}

/// The MPQ entry name of `CinematicCamera.dbc`, which names every cinematic fly-by camera model.
const CINEMATIC_CAMERA_DBC: &str = r"DBFilesClient\CinematicCamera.dbc";

/// Rewrites a `CinematicCamera.dbc` `Model` value into the MPQ entry name of the model that ships
/// with the client: the table stores the authoring-time `.mdx` name, the archives hold `.m2`.
/// The suffix compare is exact, as upstream's `find(".mdx")` is.
///
/// upstream: classic/contrib/extractor/System.cpp `ExtractCameraFiles` (the `.mdx` → `.m2` replace)
fn camera_model_entry(model: &str) -> String {
    match model.rfind(".mdx") {
        Some(at) => {
            let mut entry = String::with_capacity(model.len().saturating_sub(1));
            entry.push_str(model.get(..at).unwrap_or_default());
            entry.push_str(".m2");
            entry.push_str(model.get(at + ".mdx".len()..).unwrap_or_default());
            entry
        }
        None => model.to_owned(),
    }
}

/// Extracts the cinematic fly-by camera models into `out`, one `.m2` per `CinematicCamera.dbc` row.
///
/// These are the camera paths the server flies its remote-sight object along while a client plays a
/// cinematic (`CinematicMgr`): the DBC row carries the path's world origin and facing, and the model
/// carries the timestamped position spline. The server reads them from `<data_dir>/cameras`, so the
/// file name on disk is the model's basename — `Cameras\FlyByHuman.mdx` becomes
/// `cameras/FlyByHuman.m2`.
///
/// A model the DBC names but the archives do not carry is warned about and skipped rather than
/// failing the pass, and an already-extracted model is left alone — both upstream's behaviour. The
/// returned count is how many camera models are on disk afterwards (not how many were freshly
/// written), so a re-run against a populated data root still reports the full set.
///
/// upstream: classic/contrib/extractor/System.cpp `ExtractCameraFiles`
fn extract_cameras(client: &Path, out: &Path) -> Result<usize> {
    use wow_dbc::vanilla_tables::cinematic_camera::CinematicCamera;

    let mut chain = open_chain(client, &CAMERA_ARCHIVES)?;
    let bytes = chain
        .read_file(CINEMATIC_CAMERA_DBC)
        .with_context(|| format!("reading {CINEMATIC_CAMERA_DBC} from the MPQ chain"))?;
    let table =
        CinematicCamera::read(&mut Cursor::new(bytes)).context("parsing CinematicCamera.dbc")?;
    ensure!(
        !table.rows.is_empty(),
        "CinematicCamera.dbc carries no rows — is this a vanilla client?"
    );

    fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let (mut written, mut present) = (0_usize, 0_usize);
    for row in &table.rows {
        let entry = camera_model_entry(&row.model);
        let dest = out.join(basename(&entry));
        if dest.exists() {
            present += 1;
            continue;
        }
        match chain.read_file(&entry) {
            Ok(model) => {
                fs::write(&dest, &model).with_context(|| format!("writing {}", dest.display()))?;
                written += 1;
                present += 1;
            }
            Err(err) => tracing::warn!(
                camera = row.id.id,
                model = %entry,
                ?err,
                "cinematic camera model not in the client archives; skipping it"
            ),
        }
    }
    tracing::info!(
        rows = table.rows.len(),
        written,
        present,
        out = %out.display(),
        "extracted cinematic camera models"
    );
    Ok(present)
}

/// Extracts the localized DBC tables of every locale the client has installed into
/// `<out>/<locale>/`.
///
/// # Why the base extraction is not enough
///
/// A vanilla DBC localized string column is eight slots wide (see `dbc::DBC_LOCALE_SLOTS`), but no
/// single file fills more than one of them: `Data/dbc.MPQ` carries the English text in slot 0 and
/// leaves the rest blank, and each translation lives in its own `Data/<locale>/locale-<locale>.MPQ`
/// with its text in *that locale's* slot. The server assembles the full array by loading the base
/// table and then overlaying one table per locale — `DBCStorage::LoadStringsFrom` against
/// `dbc/<locale>/<Table>.dbc` — so a data root without these sub-directories can only ever answer
/// DBC strings in the base client's language, whatever a session's locale is.
///
/// Best-effort per locale: a client installed in one language has exactly one of these directories,
/// and the absence of the other seven is the normal case rather than a fault. A locale whose
/// archives are present but unreadable is warned about and skipped, leaving the base extraction —
/// which is complete on its own — intact.
///
/// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBC` (the `fullLocaleNameList` loop that
/// reads `dbc_path + fullLocaleNameList[i].name + "/" + filename`)
fn extract_locale_dbc(client: &Path, out: &Path) {
    let data = client.join("Data");
    let mut extracted = 0_usize;
    for locale in LOCALE_NAMES {
        let locale_data = data.join(locale);
        if !locale_data.is_dir() {
            continue;
        }
        extracted += 1;
        let archives = [
            (format!("locale-{locale}.MPQ"), 0),
            (format!("patch-{locale}.MPQ"), 100),
            (format!("patch-2-{locale}.MPQ"), 200),
        ];
        let mut chain = PatchChain::new();
        for (archive, priority) in &archives {
            let path = locale_data.join(archive);
            if !path.exists() {
                continue;
            }
            if let Err(err) = chain.add_archive(&path, *priority) {
                tracing::warn!(
                    locale,
                    archive,
                    ?err,
                    "opening locale MPQ failed; skipping it"
                );
            }
        }
        if chain.archive_count() == 0 {
            tracing::warn!(
                locale,
                dir = %locale_data.display(),
                "locale directory has no readable locale-*.MPQ; skipping"
            );
            continue;
        }
        match dump_dbc_entries(&mut chain, &out.join(locale)) {
            Ok(count) => tracing::info!(locale, count, "extracted localized DBC files"),
            Err(err) => tracing::warn!(locale, ?err, "extracting locale DBC files failed"),
        }
    }
    // Say so when there was nothing to do. A client with no `Data/<locale>/` at all is the normal
    // shape of a repacked single-language install — the localized strings are baked into the base
    // MPQs instead of split out — and no amount of re-extracting will produce a locale directory
    // from it. Skipping all eight in silence is indistinguishable from the feature being broken,
    // which is exactly the conclusion an operator draws when `dbc/` comes back with no
    // sub-directories.
    if extracted == 0 {
        tracing::warn!(
            data = %data.display(),
            looked_for = ?LOCALE_NAMES,
            "no per-locale client data found: this install keeps its DBC strings in the base \
             archives rather than in Data/<locale>/locale-<locale>.MPQ, so no dbc/<locale>/ \
             directories were written and the server will serve DBC strings in the client's own \
             language to every session. That is expected for a repacked or single-language client; \
             a second language needs that language's Data/<locale>/ installed."
        );
    }
}

/// Extracts terrain height tiles for every map in `Map.dbc` into `<out>/<map_id>/<a>_<b>.map`.
///
/// A map with no `World\Maps\<Dir>\*.adt` terrain (instances that are entirely WMO interiors) is
/// skipped. Tile extraction is best-effort: an ADT that fails to parse is logged and skipped rather
/// than aborting the whole run.
fn extract_maps(client: &Path, out: &Path) -> Result<()> {
    let mut chain = open_chain(client, &MAP_ARCHIVES)?;
    let maps = map_directories(&mut chain)?;
    tracing::info!(count = maps.len(), "extracting terrain for all maps");

    let mut tiles_total = 0usize;
    for (map_id, dir_name) in &maps {
        let written = extract_one_map(&mut chain, out, *map_id, dir_name)?;
        tiles_total += written;
    }
    tracing::info!(
        maps = maps.len(),
        tiles = tiles_total,
        out = %out.display(),
        "extracted all map terrain"
    );
    Ok(())
}

/// Extracts one map's ADT tiles, returning the number of `.map` files written.
fn extract_one_map(
    chain: &mut PatchChain,
    out: &Path,
    map_id: u32,
    dir_name: &str,
) -> Result<usize> {
    let prefix = format!(r"World\Maps\{dir_name}\").to_ascii_uppercase();
    let tiles: Vec<(String, u8, u8)> = chain
        .list()
        .context("listing MPQ contents")?
        .into_iter()
        .map(|entry| entry.name)
        .filter_map(|name| {
            let normalized = name.replace('/', r"\").to_ascii_uppercase();
            let rest = normalized.strip_prefix(&prefix)?;
            let (a, b) = parse_tile_indices(rest, dir_name)?;
            Some((name, a, b))
        })
        .collect();
    if tiles.is_empty() {
        tracing::debug!(map_id, directory = dir_name, "no ADT terrain; skipping map");
        return Ok(0);
    }
    tracing::info!(
        map_id,
        directory = dir_name,
        tiles = tiles.len(),
        "extracting map terrain"
    );

    let dest_dir = out.join(map_id.to_string());
    fs::create_dir_all(&dest_dir).with_context(|| format!("creating {}", dest_dir.display()))?;
    let (mut written, mut empty, mut failed) = (0usize, 0usize, 0usize);
    for (name, a, b) in &tiles {
        let bytes = chain
            .read_file(name)
            .with_context(|| format!("reading {name} from the MPQ chain"))?;
        // The client ships zero-byte ADTs for ocean/unused tiles that the WDT marks as absent; they
        // carry no terrain, so skip them quietly rather than treating them as parse failures.
        if bytes.is_empty() {
            tracing::debug!(name, "empty ADT (no terrain); skipping");
            empty += 1;
            continue;
        }
        let tile = match tile_from_adt(&bytes) {
            Ok(tile) => tile,
            Err(err) => {
                tracing::warn!(name, ?err, "failed to parse ADT");
                failed += 1;
                continue;
            }
        };
        let dest = dest_dir.join(format!("{a}_{b}.map"));
        let file =
            fs::File::create(&dest).with_context(|| format!("creating {}", dest.display()))?;
        tile.write(std::io::BufWriter::new(file))
            .with_context(|| format!("writing {}", dest.display()))?;
        written += 1;
    }
    tracing::info!(map_id, written, empty, failed, "extracted height tiles");
    Ok(written)
}

/// Reads `Map.dbc` from the chain and returns every `(map_id, internal_name)` pair (ADT directory).
fn map_directories(chain: &mut PatchChain) -> Result<Vec<(u32, String)>> {
    let bytes = chain
        .read_file(r"DBFilesClient\Map.dbc")
        .context("reading Map.dbc from the MPQ chain")?;
    let maps = Map::read(&mut Cursor::new(bytes)).context("parsing Map.dbc")?;
    let directories = maps
        .rows()
        .iter()
        .map(|row| (row.id.id, row.internal_name.clone()))
        .collect();
    Ok(directories)
}

/// Parses the `<a>_<b>.adt` suffix (after the `World\Maps\<Dir>\<Dir>` prefix has been stripped to
/// `_<a>_<b>.adt`) into the two tile indices. `dir_name` is upper-cased to match the normalised input.
fn parse_tile_indices(rest: &str, dir_name: &str) -> Option<(u8, u8)> {
    let suffix = rest
        .strip_prefix(&dir_name.to_ascii_uppercase())?
        .strip_suffix(".ADT")?;
    // `suffix` is now `_<a>_<b>`; take the last two `_`-separated numbers (robust to names with `_`).
    let mut parts = suffix.rsplitn(3, '_');
    let b = parts.next()?.parse().ok()?;
    let a = parts.next()?.parse().ok()?;
    Some((a, b))
}

/// Flattens a vanilla ADT's terrain into the `V9` (129×129) and `V8` (128×128) height grids.
///
/// upstream: classic/contrib/extractor/System.cpp (`ConvertADT`). Each `MCNK` at chunk index
/// (`ix`, `iy`) contributes a 9×9 block of outer vertices to `V9` and an 8×8 block of cell centres to
/// `V8`, both offset by the chunk's base height (`position[2]`, the file's `ypos`); the 145-entry
/// `MCVT` is row-interleaved as 9 outer then 8 inner per row.
fn tile_from_adt(bytes: &[u8]) -> Result<HeightTile> {
    let parsed = wow_adt::parse_adt(&mut Cursor::new(bytes)).context("parsing ADT")?;
    let wow_adt::ParsedAdt::Root(root) = parsed else {
        return Err(anyhow!("ADT is not a monolithic vanilla root file"));
    };
    ensure!(
        !root.mcnk_chunks.is_empty(),
        "ADT has no MCNK terrain chunks"
    );

    let mut v9 = vec![0f32; 129 * 129];
    let mut v8 = vec![0f32; 128 * 128];
    let mut areas = vec![0u32; 16 * 16];
    let mut liquid = LiquidGrids {
        kinds: vec![0; 16 * 16],
        show: vec![0; 128 * 128 / 8],
        heights: vec![0.0; 129 * 129],
    };
    for chunk in &root.mcnk_chunks {
        let (ix, iy) = (chunk.header.index_x, chunk.header.index_y);
        let mcvt = chunk
            .heights
            .as_ref()
            .ok_or_else(|| anyhow!("MCNK ({ix}, {iy}) has no MCVT height chunk"))?;
        ensure!(
            mcvt.heights.len() == 145,
            "MCNK ({ix}, {iy}) has {} heights, expected 145",
            mcvt.heights.len()
        );
        // cmangos places cells by `getMCNK(i, j) = cells[i][j]`, where `i` (the V9 first index, world
        // X) is the chunk's `index_y` and `j` (second index, world Y) is its `index_x`. The base
        // height is the file's `ypos` — raw `position[2]` (wow-adt stores it in file order [Z, X, Y]).
        let base = chunk.header.position[2];
        let (row0, col0) = (iy as usize * 8, ix as usize * 8);
        place_chunk(&mut v9, &mut v8, &mcvt.heights, base, row0, col0);
        let cell = (iy as usize) * 16 + ix as usize;
        if let Some(slot) = areas.get_mut(cell) {
            *slot = chunk.header.area_id;
        }
        place_liquid(&mut liquid, chunk, cell, row0, col0);
    }
    HeightTile::from_grids(v9, v8, areas, liquid).map_err(Into::into)
}

/// Writes one chunk's MCLQ liquid into the tile grids: the per-cell kind from the MCNK
/// flags, per-subcell presence from the tile flags (`0x0F` = dry, bit 7 = deep), and the
/// 9×9 surface heights.
///
/// upstream: classic/contrib/extractor/System.cpp (the "Get from MCLQ chunk" loop).
// Index bounds match `place_chunk`: row/col peak at 15*8+8 = 128 < 129.
#[expect(clippy::indexing_slicing)]
fn place_liquid(
    liquid: &mut LiquidGrids,
    chunk: &wow_adt::McnkChunk,
    cell: usize,
    row0: usize,
    col0: usize,
) {
    let Some(mclq) = &chunk.liquid else {
        return;
    };
    if mclq.vertices.len() < 81 {
        return;
    }
    // Cell kind from the MCNK flags. upstream: lq_river 0x4 → water, lq_ocean 0x8 → ocean,
    // lq_magma 0x10 → magma, lq_slime 0x20 → slime (kept distinct from magma).
    let flags = chunk.header.flags.value;
    let mut kind = 0u8;
    if flags & 0x4 != 0 {
        kind |= terrain::LIQUID_WATER;
    }
    if flags & 0x8 != 0 {
        kind |= terrain::LIQUID_OCEAN;
    }
    if flags & 0x10 != 0 {
        kind |= terrain::LIQUID_MAGMA;
    }
    if flags & 0x20 != 0 {
        kind |= terrain::LIQUID_SLIME;
    }
    let mut any = false;
    for y in 0..8 {
        for x in 0..8 {
            let tile_flag = mclq.tile_flags[y * 8 + x];
            if tile_flag == 0x0F {
                continue;
            }
            any = true;
            let bit = (row0 + y) * 128 + (col0 + x);
            liquid.show[bit / 8] |= 1 << (bit % 8);
            if tile_flag & 0x80 != 0 {
                kind |= terrain::LIQUID_DARK;
            }
        }
    }
    if !any {
        return;
    }
    liquid.kinds[cell] = kind;
    for y in 0..=8 {
        for x in 0..=8 {
            liquid.heights[(row0 + y) * 129 + (col0 + x)] = mclq.vertices[y * 9 + x].height;
        }
    }
}

/// Writes one chunk's 9×9 outer vertices into `v9` and 8×8 cell centres into `v8` at grid offset
/// (`row0`, `col0`), each raised by `base`.
// Indices are bounded: row0, col0 <= 15*8 = 120, plus y,x <= 8, so v9 indices reach 128*129+128 <
// 129*129 and v8 indices 127*128+127 < 128*128; the MCVT index peaks at 7*17+9+7 = 135 < 145.
#[expect(clippy::indexing_slicing)]
fn place_chunk(
    v9: &mut [f32],
    v8: &mut [f32],
    heights: &[f32],
    base: f32,
    row0: usize,
    col0: usize,
) {
    for y in 0..=8 {
        for x in 0..=8 {
            v9[(row0 + y) * 129 + (col0 + x)] = base + heights[y * 17 + x];
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            v8[(row0 + y) * 128 + (col0 + x)] = base + heights[y * 17 + 9 + x];
        }
    }
}

/// Whether an MPQ entry name is a DBC table (`DBFilesClient\<Table>.dbc`, case-insensitively).
fn is_dbc(name: &str) -> bool {
    let normalized = name.replace('/', r"\");
    let in_dbc_dir = normalized
        .to_ascii_uppercase()
        .starts_with(r"DBFILESCLIENT\");
    let has_dbc_ext = Path::new(&normalized)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dbc"));
    in_dbc_dir && has_dbc_ext
}

/// The final path component of an MPQ entry name (which uses `\` separators).
fn basename(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_dbc_entries_case_insensitively() {
        assert!(is_dbc(r"DBFilesClient\Map.dbc"));
        assert!(is_dbc(r"dbfilesclient\chrraces.DBC"));
        assert!(is_dbc("DBFilesClient/AreaTable.dbc"), "forward slashes too");
    }

    #[test]
    fn rejects_non_dbc_entries() {
        assert!(!is_dbc(r"Interface\Glues\Models\foo.m2"));
        assert!(!is_dbc(r"DBFilesClient\readme.txt"));
        assert!(!is_dbc("(listfile)"));
    }

    #[test]
    fn parses_tile_indices_from_a_normalised_adt_name() {
        // `rest` is what remains after the `World\MAPS\AZEROTH\` prefix is stripped (upper-cased).
        assert_eq!(
            parse_tile_indices("AZEROTH_32_48.ADT", "Azeroth"),
            Some((32, 48))
        );
        assert_eq!(
            parse_tile_indices("KALIMDOR_0_0.ADT", "Kalimdor"),
            Some((0, 0))
        );
    }

    #[test]
    fn rejects_non_tile_names() {
        assert_eq!(parse_tile_indices("AZEROTH.WDT", "Azeroth"), None);
        assert_eq!(parse_tile_indices("AZEROTH_32_48.ADT", "Kalimdor"), None);
    }

    #[test]
    fn basename_takes_the_final_component() {
        assert_eq!(basename(r"DBFilesClient\Map.dbc"), "Map.dbc");
        assert_eq!(basename("Map.dbc"), "Map.dbc");
    }

    #[test]
    fn camera_model_entries_swap_the_authoring_extension_for_the_shipped_one() {
        // Every 1.12 `CinematicCamera.dbc` row names an `.mdx`; the archives carry `.m2`.
        assert_eq!(
            camera_model_entry(r"Cameras\FlyByHuman.mdx"),
            r"Cameras\FlyByHuman.m2"
        );
        assert_eq!(
            basename(&camera_model_entry(r"Cameras\FlybyNightElf.mdx")),
            "FlybyNightElf.m2"
        );
    }

    #[test]
    fn a_camera_model_without_the_authoring_extension_is_left_alone() {
        assert_eq!(
            camera_model_entry(r"Cameras\Scry_cam.m2"),
            r"Cameras\Scry_cam.m2"
        );
        assert_eq!(camera_model_entry(""), "");
    }
}
