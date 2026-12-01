//! `route-gen` — the offline dungeon route generator (design §16 D28).
//!
//! Reads one instance map's creature spawns, their pack bonds, its bosses and its entrance from the
//! content DB, routes between them over the instance navmesh (`data/nav`, the artifacts the server
//! reads), and writes the route TOML that `playerbot::dungeon_route` compiles into the server.
//! The output is deterministic for the same input, so a regenerate reviews as a diff.
//!
//! ```text
//! cargo run -p route-gen -- --map 36 --db-url postgres://mangos:mangos@127.0.0.1:5432/mangos \
//!     --data-dir data --out crates/playerbot/src/dungeon_route/routes/deadmines.toml
//! ```
//!
//! `--db-url` has no environment fallback on purpose: a developer's `DATABASE_URL` may point at a
//! production server. The tool only runs `SELECT`s. See `docs/bots/adding-a-dungeon.md`.

mod source;

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;
use tracing_subscriber::EnvFilter;

use route_gen::{PathOracle, Point};

/// Generate one dungeon's route file.
#[derive(Parser)]
#[command(
    name = "route-gen",
    about = "Generate a dungeon route (packs in clearing order) from the content DB and the navmesh"
)]
struct Cli {
    /// The instance map id (`Map.dbc`), e.g. 36 for the Deadmines.
    #[arg(long)]
    map: u32,
    /// The content Postgres URL. Required, with no environment fallback.
    #[arg(long)]
    db_url: String,
    /// The world content schema.
    #[arg(long, default_value = "vanilla")]
    schema: String,
    /// The server data directory: `dbc/` and `nav/` under it.
    #[arg(long, default_value = "data")]
    data_dir: PathBuf,
    /// Where to write the route TOML.
    #[arg(long)]
    out: PathBuf,
    /// The route's display name; defaults to the `Map.dbc` name.
    #[arg(long)]
    name: Option<String>,
    /// Spawns this close, in sight of each other, are one pack (yards).
    #[arg(long, default_value_t = route_gen::DEFAULT_PACK_RADIUS)]
    pack_radius: f32,
}

/// The instance navmesh as a [`PathOracle`].
struct Navmesh(nav::NavMap);

impl PathOracle for Navmesh {
    fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
        self.0
            .find_path((from.x, from.y, from.z), (to.x, to.y, to.z))
            .map(|points| {
                points
                    .into_iter()
                    .map(|(x, y, z)| Point { x, y, z })
                    .collect()
            })
    }

    fn line_of_sight(&mut self, from: Point, to: Point) -> bool {
        // `IsWithinLOSInMap` raises both ends by the collision height (a humanoid's, here), and
        // the aggro checks (`UnitAI::DetectOrAttack`, `CheckForHelp`) ignore doodads (M2s).
        // upstream: classic/src/game/Entities/Object.cpp [WorldObject::IsWithinLOSInMap]
        // upstream: classic/src/game/AI/BaseAI/UnitAI.cpp [UnitAI::DetectOrAttack]
        const COLLISION_HEIGHT: f32 = 2.0;
        self.0.line_of_sight(
            (from.x, from.y, from.z + COLLISION_HEIGHT),
            (to.x, to.y, to.z + COLLISION_HEIGHT),
            true,
        )
    }

    fn ground(&mut self, at: Point) -> Option<f32> {
        self.0.height_at(at.x, at.y, at.z)
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();

    let dbc = dbc::Dbc::load(cli.data_dir.join("dbc")).context("loading the DBCs")?;
    let Some(internal) = dbc.map_internal_name(cli.map) else {
        bail!("map {} is not in Map.dbc", cli.map);
    };
    let name = cli
        .name
        .clone()
        .unwrap_or_else(|| dbc.map_name(cli.map, 0).to_owned());

    let content = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the tokio runtime")?
        .block_on(async {
            let pool = sqlx::postgres::PgPoolOptions::new()
                .max_connections(1)
                .connect(&cli.db_url)
                .await
                .context("connecting to the content DB")?;
            source::load(&pool, &cli.schema, cli.map).await
        })?;
    for (guid, why) in &content.excluded {
        tracing::debug!(guid, why, "spawn left out of the route");
    }
    tracing::info!(
        spawns = content.spawns.len(),
        excluded = content.excluded.len(),
        links = content.links.len(),
        bosses = content.spawns.iter().filter(|s| s.boss.is_some()).count(),
        "content read"
    );

    let mut navmap = nav::NavMap::load(&cli.data_dir.join("nav"), internal)
        .with_context(|| format!("opening the {internal} navmesh"))?;
    let tiles = navmap.load_all().context("loading the navmesh tiles")?;
    if tiles == 0 {
        bail!(
            "no nav tiles for {internal} under {}",
            cli.data_dir.display()
        );
    }
    let mut oracle = Navmesh(navmap);

    let route = route_gen::generate(
        &route_gen::Input {
            map_id: cli.map,
            name: &name,
            entrance: content.entrance,
            spawns: &content.spawns,
            links: &content.links,
            pack_radius: cli.pack_radius,
        },
        &mut oracle,
    );
    for pack in &route.packs {
        if pack.crowded {
            tracing::warn!(pack = pack.id, members = %pack.summary, "no pull spot clears every threat");
        }
        if pack.unreachable {
            tracing::warn!(pack = pack.id, members = %pack.summary, "the navmesh cannot route to this pack");
        }
    }
    let header = [
        format!(
            "The {name} route (map {}), generated by `route-gen --map {} --pack-radius {}`.",
            cli.map, cli.map, cli.pack_radius
        ),
        "Regenerate rather than hand-edit; authored changes belong in the dungeon's overrides"
            .to_owned(),
        "(crates/playerbot/src/dungeon_route/<dungeon>.rs). See docs/bots/adding-a-dungeon.md."
            .to_owned(),
    ];
    let text = route_gen::render(&route, &header);
    let parsed = playerbot::dungeon_route::parse(&text)
        .context("the generated route does not parse under the contract")?;
    std::fs::write(&cli.out, &text).with_context(|| format!("writing {}", cli.out.display()))?;
    tracing::info!(
        out = %cli.out.display(),
        packs = parsed.packs.len(),
        bosses = ?parsed.packs.iter().filter_map(|p| p.boss.as_deref()).collect::<Vec<_>>(),
        "route written"
    );
    Ok(())
}
