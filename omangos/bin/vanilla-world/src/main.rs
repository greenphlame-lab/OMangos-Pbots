//! vanilla-world — the vanilla (1.12.1) world server.
//!
//! A headless daemon: it performs the world-session handshake (validating the realmd-negotiated
//! session key) and serves the game protocol, logging via `tracing`. It reads no console input;
//! control is out-of-band (future REST/gRPC API).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use dbc::DbcTable;
use tokio::task::JoinError;

use vanilla_world::config::WorldConfig;
use vanilla_world::{admin, server};
use world_core::shutdown;

/// jemalloc as the global allocator: lower fragmentation and better multi-threaded throughput for
/// this long-lived daemon, and it links cleanly into the static musl build.
///
/// The `dhat-heap` profiling feature swaps it for dhat's heap profiler (exact per-call-site
/// allocation accounting); the two are mutually exclusive since each is a `#[global_allocator]`.
// Recommended jemalloc tuning for this server, set via the environment (this crate denies
// `unsafe_code`, so we can't export a `malloc_conf` symbol; jemalloc reads `_RJEM_MALLOC_CONF`):
//
//     _RJEM_MALLOC_CONF=background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0
//
// A background thread that promptly returns freed pages to the OS, instead of jemalloc's stock 10 s
// dirty decay. The navmesh builder churns a lot of short-lived memory per tile (decoding + flattening
// each ADT's coarse polygon + detail meshes); with the stock decay that freed churn
// lingered and resident memory read as multiple GB while roaming even though the live set is a few
// hundred MB. With prompt decay, RSS tracks the live working set (measured ~600 MB–1.8 GB vs ~5 GB
// on the defaults). The deployment containers set this; see docs/deploy and the run notes.
#[cfg(not(feature = "dhat-heap"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// dhat's heap profiler as the global allocator (the `dhat-heap` feature). Records every allocation's
/// call site; the profiler guard in `main` writes `dhat-heap.json` when it drops at a clean shutdown.
#[cfg(feature = "dhat-heap")]
#[global_allocator]
static GLOBAL: dhat::Alloc = dhat::Alloc;

/// Command-line arguments.
#[derive(Parser)]
#[command(name = "vanilla-world", about = "Vanilla (1.12.1) world server")]
struct Cli {
    /// Optional TOML configuration file (defaults fill any absent fields).
    #[arg(long)]
    config: Option<PathBuf>,
}

/// Worker-thread stack size for the world runtime. Tokio's default is 2 MiB, which is too small for
/// this server's deep, large-frame combat cascades: a single nested cast drags `land_spell` →
/// `apply_damage` → `kill_creature` → `trigger_procs` (all many-hundred-line `#[allow(too_many_lines)]`
/// frames) plus a cloned `SpellTemplate` per level, and dense bot combat (`AoE` → proc → `AoE`, damage →
/// death → on-death cast) chains these deep enough to overflow 2 MiB. 16 MiB gives comfortable
/// headroom on top of the `MaxSpellCastsInChain` cast-chain fuse
/// (`server.max_spell_casts_in_chain`, default 20). Linux reserves stack address space lazily
/// (committed only on touch), so the idle memory cost is nil.
const THREAD_STACK_SIZE: usize = 16 * 1024 * 1024;

/// Ceiling on tokio's blocking-thread pool. `thread_stack_size` above applies to blocking threads
/// too, so tokio's default cap of 512 would be a 512 × 16 MiB = 8 GiB address-space exposure. The
/// known `spawn_blocking` users (startup data install, nav tile opens, `tokio::fs`) are nowhere
/// near 64 concurrent; excess tasks queue rather than fail.
const MAX_BLOCKING_THREADS: usize = 64;

/// How long the gRPC admin endpoint is given to wind down *after* the world has drained.
///
/// The control plane is deliberately the last thing to stop, so a `ShutdownAndWait` client can be
/// told the shutdown completed. Tonic's graceful shutdown then waits for that in-flight stream —
/// which normally ends within a round-trip — but a wedged or vanished watcher must not be able to
/// hold the process open, so the wait is bounded like the drain's own 15 s / 30 s backstops.
const GRPC_DRAIN_BUDGET: Duration = Duration::from_secs(10);

fn main() -> Result<()> {
    // Build the runtime explicitly (rather than `#[tokio::main]`) so the worker-thread stack can be
    // widened past tokio's 2 MiB default — see `THREAD_STACK_SIZE`. `enable_all` matches the driver
    // set `#[tokio::main]` would have installed.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(THREAD_STACK_SIZE)
        .max_blocking_threads(MAX_BLOCKING_THREADS)
        .build()
        .context("building the world tokio runtime")?;
    let outcome = runtime.block_on(run());
    // A plain drop waits for every blocking thread, unbounded: a task wedged inside a
    // `block_in_place` (a map blocked on a reply that never comes) would hold the process open after
    // the drain and the final save. The shutdown is done by now; give stragglers a bounded moment.
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_BUDGET);
    outcome
}

/// How long the runtime's teardown waits for tasks still blocking after the shutdown completed.
const RUNTIME_SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

#[expect(
    clippy::too_many_lines,
    reason = "top-level server orchestration: config, DBC, plugin wiring, the two servers, shutdown"
)]
async fn run() -> Result<()> {
    // dhat heap profiler (the `dhat-heap` feature): installs the recording hooks for the whole run;
    // the guard writes `dhat-heap.json` on drop at the clean Ctrl-C shutdown below. Must be first in
    // `main` so it captures startup allocations too.
    #[cfg(feature = "dhat-heap")]
    let _dhat = dhat::Profiler::new_heap();

    telemetry::init();

    // Silvermoon sandbox diagnosis: the world froze during the bot login burst with every thread in
    // futex wait. Name any parking_lot lock cycle with its threads' backtraces.
    spawn_deadlock_watch();

    // On `heap-prof` builds, dump a jemalloc heap profile on each SIGUSR1 (`kill -USR1 <pid>`) so a
    // profiling session can snapshot at a window's start and end and diff with `jeprof --base`.
    #[cfg(feature = "heap-prof")]
    spawn_heap_dump_listener();

    let cli = Cli::parse();
    let config = WorldConfig::load(cli.config.as_deref())?;

    // First line out, before anything can fail: whatever else the log says, it says which build
    // said it. An unstamped release is only ever discovered later, when a report needs tying to a
    // build and cannot be — so it warns rather than passing quietly.
    let build = shared::build_info::describe(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    if shared::build_info::is_stamped() {
        tracing::info!(%build, "starting");
    } else {
        tracing::warn!(
            %build,
            "starting an UNSTAMPED build — pass `--build-arg GIT_SHA=$(git rev-parse --short=12 \
             HEAD)` so uptime rows and bug reports name the revision they came from"
        );
    }

    // The configured `RLIMIT_AS` ceiling (see `address_space_cap_gib`): applied before the data
    // loads and map tasks spawn so every later allocation lives under it. A runaway allocation
    // then aborts with `memory allocation of N bytes failed` and a core instead of growing until
    // the kernel's OOM killer SIGKILLs the process without a trace.
    if config.address_space_cap_gib > 0 {
        let cap_bytes = u64::from(config.address_space_cap_gib) << 30;
        rlimit::setrlimit(rlimit::Resource::AS, cap_bytes, cap_bytes)
            .context("applying address_space_cap_gib (RLIMIT_AS)")?;
        tracing::info!(
            cap_gib = config.address_space_cap_gib,
            "address-space cap applied (a runaway allocation now aborts with a core)"
        );
    }

    let pool = config
        .database
        .connect()
        .await
        .context("connecting to Postgres")?;

    // The world server owns the `vanilla` schema's dynamic character tables. It reads — but does not
    // migrate — the shared `realm` schema (realmd owns that) and the transpiled world *content* (loaded
    // by `dbtool import`). Create the schema before migrating, since sqlx puts its tracking table in
    // the connection's `search_path` (`vanilla`), which must already exist.
    sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
        .execute(&pool)
        .await
        .context("ensuring the vanilla schema exists")?;
    db::CHARACTER_MIGRATIONS
        .run(&pool)
        .await
        .context("applying character migrations")?;

    // The world server also owns the `plugins` schema's structure (ADR 0007). The WASM mod host runs
    // in-process, and — feature on or off — the creature loader joins the `plugins.creature_template_all`
    // union view on every map load, so the schema is a hard runtime dependency, not just mod state.
    // Apply its migrations here rather than only in `dbtool import`. A dedicated connection carries
    // `search_path = plugins` so sqlx's tracking table lands in `plugins._sqlx_migrations`, isolated
    // from the character migrator's in `vanilla` (the two must not share one — see `db`'s module docs).
    // The view migration reads `vanilla.creature_template`, which `dbtool import` provisions before the
    // server ever runs.
    let plugins_pool = db::DbConfig {
        search_path: "plugins".to_owned(),
        ..config.database.clone()
    }
    .connect()
    .await
    .context("connecting to Postgres (plugins schema)")?;
    sqlx::query("CREATE SCHEMA IF NOT EXISTS plugins")
        .execute(&plugins_pool)
        .await
        .context("ensuring the plugins schema exists")?;
    db::PLUGINS_MIGRATIONS
        .run(&plugins_pool)
        .await
        .context("applying plugin migrations")?;
    plugins_pool.close().await;

    // Seed the in-memory item-GUID allocator from the persisted maximum before anything can create
    // an item. The server (not Postgres) owns item identity from here on, matching CMaNGOS's
    // in-memory `m_hiItemGuid` counter (see `db::item_ids`).
    db::item_ids::seed_from_db(&pool)
        .await
        .context("seeding the item GUID allocator")?;
    // Likewise, pet numbers are now server-assigned in memory (see `db::pet_ids`) instead of via the
    // `pet_number_seq` round-trip, so a pet's number is known synchronously on first save.
    db::pet_ids::seed_from_db(&pool)
        .await
        .context("seeding the pet number allocator")?;
    // GM-spawned creature/gameobject GUIDs are assigned in memory too, replacing a racy
    // `SELECT MAX(guid)+1` (see `db::spawn_ids`).
    db::spawn_ids::seed_from_db(&pool)
        .await
        .context("seeding the spawn GUID allocators")?;
    // Mail and auction ids are server-assigned in memory as well (see `db::mail_ids` /
    // `db::auction_ids`), so a post/listing exists synchronously and only its row write is deferred.
    db::mail_ids::seed_from_db(&pool)
        .await
        .context("seeding the mail id allocator")?;
    db::auction_ids::seed_from_db(&pool)
        .await
        .context("seeding the auction id allocator")?;

    // The reserved-name table and the antispam blacklist, which every name a player picks (character,
    // pet, charter, guild) is checked against. upstream: `ObjectMgr::LoadReservedPlayersNames`
    // (World.cpp `SetInitialWorldSettings`) and `AnticheatLib::Reload` → `AntispamMgr::LoadFromDB`.
    // Upstream treats a failed load as an empty list, and so does this: the antispam table is
    // realmd's, so a world started before realmd has migrated still boots.
    match world_core::names::NameBlocklists::load(&pool).await {
        Ok(blocklists) => world_core::names::install(blocklists),
        Err(err) => tracing::error!(
            ?err,
            "could not load the reserved names and the antispam blacklist; both are empty"
        ),
    }

    // Load the static client data (DBC) the server needs, failing loud if the data dir is wrong or
    // the tables are missing. `bin/extractor dbc` populates `<data_dir>/dbc`.
    let dbc_dir = config.data_dir.join("dbc");
    let stores = std::sync::Arc::new(
        dbc::Dbc::load(&dbc_dir)
            .with_context(|| format!("loading DBC data from {}", dbc_dir.display()))?,
    );
    tracing::info!(
        maps = stores.maps.rows().len(),
        races = stores.races.rows().len(),
        classes = stores.classes.rows().len(),
        dir = %dbc_dir.display(),
        "loaded DBC tables",
    );

    // Rebuild `creature_zone` / `gameobject_zone` from the static spawn tables when the operator asks
    // for it (`[spawns] zone_area`, off by default). Upstream runs this from
    // `World::SetInitialWorldSettings` (World.cpp:1077) once the spawn data is loaded and before the
    // world starts ticking; here it sits after the DBC load — the probe needs `Map.dbc` to name the
    // navigation data — and before the maps spawn, so nothing is serving players while it works. It
    // truncates and rewrites both tables and reads a large amount of navigation data, so it takes
    // minutes; that is exactly why it is opt-in and logs per map.
    if config.game.spawns.zone_area {
        let (creatures, gameobjects) =
            world_core::entities::spawn_zone::regenerate_zone_and_area_ids(
                &pool,
                &stores,
                &config.data_dir,
            )
            .await
            .context("regenerating the spawn zone and area ids")?;
        tracing::info!(
            creature_zone = creatures,
            gameobject_zone = gameobjects,
            "regenerated the spawn zone/area lookup tables",
        );
    }

    // The world registry owns the DBC stores and the per-map tasks; connections route logins to it.
    // Terrain, navigation, and height artifacts come from `<data_dir>/{maps,nav}` (`bin/extractor all`).
    // The character-create path also needs the DBC stores (starting outfit from `CharStartOutfit`).
    let game_config = std::sync::Arc::new(config.game.clone());
    // One process-wide shutdown flag, shared by the playerbot manager thread and every in-map bot
    // host. Set once at shutdown (before the map drain) so both stop driving synchronous `block_on`
    // DB work before the Tokio runtime is torn down ("A Tokio 1.x context ... is being shutdown").
    #[cfg(feature = "playerbots")]
    let bot_shutdown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The per-map bot-host factory (`playerbots`): each map task builds its own host to tick the
    // bots on it. Absent (None) when the feature is off — the in-map bot tick is then inert.
    #[cfg(feature = "playerbots")]
    let bot_host_factory: Option<std::sync::Arc<dyn world_core::bot_host::BotHostFactory>> = Some(
        std::sync::Arc::new(playerbot_host::HostFactory::new(bot_shutdown.clone())),
    );
    #[cfg(not(feature = "playerbots"))]
    let bot_host_factory: Option<std::sync::Arc<dyn world_core::bot_host::BotHostFactory>> = None;
    // The `.bot` control plane (`playerbots`): the GM command dispatcher submits requests through
    // this seam, drained on the manager thread via the paired receiver. Absent (None) when the
    // feature is off — `.bot` then replies that playerbots are disabled.
    #[cfg(feature = "playerbots")]
    let (bot_control, bot_control_rx) = vanilla_world::playerbots::control_channel();
    #[cfg(feature = "playerbots")]
    let bot_control: Option<std::sync::Arc<dyn world_core::bot_host::BotControl>> =
        Some(bot_control);
    #[cfg(not(feature = "playerbots"))]
    let bot_control: Option<std::sync::Arc<dyn world_core::bot_host::BotControl>> = None;
    // Install the playerbot reference data before any bot factory runs, so gear/enchant/consumable
    // selection has the datasets: the item pool (Phase F), the hand-placed fishing spots (so the
    // in-map fishing strategy can find open water) and the travel index. Each loader queries the DB synchronously via
    // `Handle::block_on`, which panics on a runtime worker thread — so they run on a `spawn_blocking`
    // thread (a dedicated blocking thread where blocking on the runtime is valid, matching the
    // documented "off the bot-manager thread" design); we await so the data is ready before the
    // world spawns. upstream: `PlayerbotFactory`'s `sRandomItemMgr` / item-pool init.
    #[cfg(feature = "playerbots")]
    {
        let pool = pool.clone();
        let stores = stores.clone();
        let maps_root = config.data_dir.join("maps");
        let rt = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            // Whose land a spot is (the AreaTable team of its zone) — the population planner, the
            // random teleport and the travel index all gate on it, so it goes in before the index.
            playerbot_host::area_team::install(&maps_root, stores.clone());
            playerbot_host::item_world::install(pool.clone(), stores.clone(), rt.clone());
            playerbot_host::fishing::load_and_install(&pool, &rt);
            playerbot_host::meeting_stones::load_and_install(&pool, &stores, &rt);
            playerbot_host::texts::load_and_install(&pool, &rt);
            playerbot_host::travel::load_and_install(&pool, &stores, &rt);
        })
        .await
        .context("installing the playerbot reference data")?;
    }

    // Wire the WASM plugin layer (compiled in via the default `plugins` feature; opt-in at runtime
    // via `[plugins].enabled`). Registering the dispatch factory before the world spawns lets each
    // map task discover and load the enabled plugins from the configured directory; when the layer
    // is off we skip building the host entirely.
    #[cfg(feature = "plugins")]
    if game_config.plugins.enabled {
        let plugin_host = std::sync::Arc::new(
            wasm_host::PluginHost::new()
                .map_err(|err| anyhow::anyhow!("initializing the WASM plugin host: {err}"))?,
        );
        // The world plugin host loads the enabled plugins a second time into their own Stores and
        // serves world-scoped events (character create/delete) that have no map task to dispatch
        // from. Built before the map dispatch factory takes ownership of the host Arc.
        match wasm_host::spawn_world_plugins(&plugin_host, &pool, &game_config.plugins) {
            Ok(Some(handle)) => {
                // upstream Eluna: SERVER_EVENT_ON_CONFIG_LOAD — the config is loaded; `reload` is
                // false on the initial startup load (this server has no runtime reload).
                handle.config_load(false);
                // world-core fires the auction events (resolved in the world-registry loop, with no
                // map task) through the WorldEvents sink — back it with a cloned host handle.
                world_core::plugins::register_world_events(Box::new(handle.clone()));
                wasm_host::register_world_plugins(handle);
            }
            Ok(None) => {}
            Err(err) => tracing::error!(%err, "could not start the world plugin host"),
        }
        wasm_host::register_dispatch(plugin_host);
        tracing::info!(
            dir = %game_config.plugins.dir.display(),
            "WASM plugin layer enabled",
        );
    }

    let world = world_core::world::spawn(
        stores.clone(),
        pool.clone(),
        config.data_dir.clone(),
        content::registry(),
        game_config.clone(),
        config.realm_id,
        bot_host_factory,
        bot_control,
    );
    // The world is up: clear the realm's offline bit and zero its population gauge, so the realm
    // list stops showing a crashed or stopped server's last state. Set offline again after the
    // drain below. upstream: Master.cpp `Master::Run` (:149, and :277 at stop).
    let realm_id = config.realm_id;
    let realm_pool = pool.clone();
    // Advertise this world's realm type and zone in its realm-list row first.
    // upstream: World.cpp `World::SetInitialWorldSettings` (:884-887).
    if let Err(err) = world_core::world::publish_realm_settings(
        &realm_pool,
        realm_id,
        game_config.server.game_type,
        game_config.server.realm_zone,
    )
    .await
    {
        tracing::warn!(?err, realm_id, "could not publish the realm type and zone");
    }
    if let Err(err) = world_core::world::mark_realm_online(&realm_pool, realm_id).await {
        tracing::warn!(?err, realm_id, "could not mark the realm online");
    }
    // Server-side playerbots (Phase G): run the population manager on a dedicated thread — it
    // installs the native manager/factory worlds, keeps the configured number of random bots logged
    // in, and re-rolls/refreshes them over time. Compiled in via the `playerbots` feature; gated at
    // runtime on `AiPlayerbot.Enabled` (off by default → the manager exits at once). Runs before
    // `pool` is moved into the world server task.
    #[cfg(feature = "playerbots")]
    let mut playerbot_manager = vanilla_world::playerbots::spawn_manager(
        world.clone(),
        pool.clone(),
        stores.clone(),
        game_config.clone(),
        config.playerbots.clone(),
        bot_shutdown,
        bot_control_rx,
    );

    // upstream Eluna: SERVER_EVENT_ON_STARTUP — the world registry is up. Fires into the world
    // plugin host if one is running (no-op otherwise).
    #[cfg(feature = "plugins")]
    if let Some(handle) = wasm_host::world_plugin_handle() {
        handle.world_startup();
    }

    // The world (TCP) server and the gRPC admin endpoint run side by side, but they stop in two
    // stages. `shutdown_tx` (stage 1) stops the data plane — the game listener and the samplers —
    // and is the signal every shutdown source raises: Ctrl-C, SIGTERM, either server exiting, or the
    // gRPC `Shutdown` op. `admin_shutdown_tx` (stage 2) stops the control plane, and is only raised
    // once the maps have drained, so a `ShutdownAndWait` client can be told the shutdown finished.
    let (shutdown_tx, _) = tokio::sync::watch::channel(false);
    let (admin_shutdown_tx, _) = tokio::sync::watch::channel(false);
    // The shutdown story, mirrored to whoever is watching over `ShutdownAndWait`: the countdown task
    // publishes the notices and the drain, and the teardown below publishes the completion.
    let (progress_tx, _) = tokio::sync::watch::channel(shutdown::ShutdownProgress::default());
    // The admin endpoint needs the pool (plugin install touches the DB directly); the world server
    // moves the original pool, so clone one for it.
    let admin_pool = pool.clone();
    // A handle kept past the moves below so shutdown can drain every map task (persist players, stop
    // ticking) before the runtime is dropped.
    let shutdown_world = world.clone();
    // Record this instance's uptime in `realm.uptime` on the configured interval — a no-op when
    // `RealmID` is unset (0) or the realm row is absent. upstream: World.cpp `WUPDATE_UPTIME` + the
    // startup `INSERT INTO uptime`. Detached metric task; winds down on the shutdown signal.
    tokio::spawn(track_uptime(
        pool.clone(),
        world.clone(),
        config.realm_id,
        Duration::from_secs(u64::from(game_config.interval.update_uptime.max(1))),
        shutdown_tx.subscribe(),
    ));
    // The always-on 30 s memory census (`census.rs`): the OOM-forensics growth curve, shipped to
    // Loki as an INFO line. Detached like `track_uptime`; independent of the `metrics` feature.
    tokio::spawn(vanilla_world::census::run(
        world.clone(),
        pool.clone(),
        shutdown_tx.subscribe(),
    ));
    let mut servers = tokio::task::JoinSet::new();
    // Prometheus metrics (the opt-in `metrics` feature): install the exporter first — metric
    // descriptions emitted before the recorder exists are silently dropped — then run the ~10 s
    // gauge sampler in the same shutdown-coordinated JoinSet as the servers. Gauges are published
    // only by the sampler; the chokepoints maintain counters and atomics (see world-core's
    // `metrics` module for the eviction rationale).
    #[cfg(feature = "metrics")]
    {
        observability::install(&config.metrics, WORLD_DURATION_BUCKETS)
            .context("installing the Prometheus metrics exporter")?;
        if config.metrics.enabled {
            let (world, pool) = (world.clone(), pool.clone());
            // Built after `install` (the constructor registers the `process_*` descriptions).
            // Arc'd so each sampler tick's owned future can hold it (see `sampler::run`).
            let runtime = std::sync::Arc::new(observability::process::RuntimeCollector::new());
            let rx = shutdown_tx.subscribe();
            servers.spawn(async move {
                observability::sampler::run(rx, move || {
                    let (world, pool, runtime) = (world.clone(), pool.clone(), runtime.clone());
                    async move { sample_world_metrics(&world, &pool, &runtime).await }
                })
                .await;
                Ok(())
            });
        }
    }
    {
        let (bind, world, game_config) = (config.bind.clone(), world.clone(), game_config.clone());
        let mut rx = shutdown_tx.subscribe();
        servers.spawn(async move {
            server::run(&bind, pool, stores, world, game_config, async move {
                let _ = rx.changed().await;
            })
            .await
            .context("world server")
        });
    }
    {
        let (bind, world, shutdown_tx, progress_tx, admin_config, inspect_enabled) = (
            config.grpc_bind.clone(),
            world,
            shutdown_tx.clone(),
            progress_tx.clone(),
            game_config.clone(),
            config.inspect.enabled,
        );
        // Stage 2: the control plane outlives the data plane, so it waits on its own signal.
        let mut rx = admin_shutdown_tx.subscribe();
        servers.spawn(async move {
            admin::serve(
                &bind,
                world,
                shutdown_tx,
                progress_tx,
                admin_pool,
                admin_config,
                inspect_enabled,
                async move {
                    let _ = rx.changed().await;
                },
            )
            .await
            .context("gRPC admin endpoint")
        });
    }

    let mut outcome = Ok(());
    // SIGTERM matters as much as SIGINT here: it is what `docker stop`, `systemctl stop` and a
    // Kubernetes eviction send, and without this arm the process died on the default disposition —
    // no kick-all, no map drain, no final save, losing everything since the last periodic write.
    // upstream: classic/src/mangosd/Master.cpp [Master::_OnSignal / _HookSignals], which hooks SIGINT
    // and SIGTERM alike and routes both to `World::StopNow`.
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("installing the SIGTERM handler")?;
    tokio::select! {
        signal = tokio::signal::ctrl_c() => {
            signal.context("listening for Ctrl-C")?;
            tracing::info!("shutdown signal received");
        }
        _ = sigterm.recv() => tracing::info!("SIGTERM received"),
        Some(joined) = servers.join_next() => outcome = flatten_join(joined),
    }
    // Stop the playerbot manager first: its dedicated thread (and the login worker it owns) drive
    // `block_on`s against this runtime, so they must finish before the runtime is torn down or they
    // panic with "a Tokio 1.x context ... is being shutdown". `stop` signals and joins the thread.
    #[cfg(feature = "playerbots")]
    playerbot_manager.stop();
    // upstream Eluna: SERVER_EVENT_ON_SHUTDOWN — the shutdown signal tripped, before the listeners
    // drain. Best-effort: the world plugin task drains during the join-wait below, but a slow plugin
    // could still be cut off at process exit.
    #[cfg(feature = "plugins")]
    if let Some(handle) = wasm_host::world_plugin_handle() {
        handle.world_shutdown();
    }
    // Publish the drain before raising it, so a watching admin client sees the phase it is about to
    // wait through rather than a silent gap. Harmless when the countdown already published it.
    progress_tx.send_modify(|progress| progress.phase = shutdown::ShutdownPhase::Draining);
    // Stage 1: stop the data plane — the game listener stops accepting and the samplers wind down.
    // The control plane stays up; it is stage 2, below.
    let _ = shutdown_tx.send(true);
    // Drain every map task — persist its players and stop it ticking — before this function returns
    // and the Tokio runtime is dropped. This stops the in-map bot AI ticks cleanly; an aborted tick
    // mid DB-lookup is what produced the "a Tokio 1.x context ... is being shutdown" errors. Also
    // gives a clean final save of all online players. A no-op if the registry has already stopped.
    let summary = shutdown_world.shutdown().await;
    // The world has stopped: the realm list shows it offline. upstream: Master.cpp (:277).
    if let Err(err) = world_core::world::mark_realm_offline(&realm_pool, realm_id).await {
        tracing::warn!(?err, realm_id, "could not mark the realm offline");
    }
    // The shutdown is now genuinely complete, so say so while the control plane can still be heard.
    // This is the event a `ShutdownAndWait` client is blocking on, and the whole reason the gRPC
    // endpoint is torn down after the maps rather than alongside them.
    progress_tx.send_replace(shutdown::ShutdownProgress {
        phase: shutdown::ShutdownPhase::Complete,
        maps_drained: summary.maps_drained,
        players_saved: summary.players_saved,
        ..shutdown::ShutdownProgress::default()
    });
    // Stage 2: stop the control plane. Tonic's graceful shutdown waits for the in-flight streams,
    // which end as soon as they relay the completion above — but a wedged watcher must not hold the
    // process open, so the join is bounded.
    let _ = admin_shutdown_tx.send(true);
    let joins = async {
        while let Some(joined) = servers.join_next().await {
            let result = flatten_join(joined);
            if outcome.is_ok() {
                outcome = result;
            }
        }
    };
    if tokio::time::timeout(GRPC_DRAIN_BUDGET, joins)
        .await
        .is_err()
    {
        tracing::warn!("the gRPC admin endpoint did not wind down within the shutdown budget");
    }
    outcome
}

/// Flattens a joined server task: a panic becomes an error, otherwise its own `Result` stands.
fn flatten_join(joined: Result<Result<()>, JoinError>) -> Result<()> {
    joined.unwrap_or_else(|err| Err(anyhow::anyhow!("server task panicked: {err}")))
}

/// Upper bucket bounds (seconds) for the `*_seconds` duration histograms — roughly exponential from
/// 100 µs to the 10 s tick-histogram ceiling, so `histogram_quantile` resolves both an idle map's
/// sub-millisecond ticks and a pathological stall.
#[cfg(feature = "metrics")]
const WORLD_DURATION_BUCKETS: &[f64] = &[
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
    5.0, 10.0,
];

/// One sampler tick: publishes every world gauge from its authoritative source — the inspection
/// census (`list_maps`/`get_map_detail`) for the population and per-map gauges, the world-core
/// session atomic, the tick-diff meter, and the process/jemalloc/DB-pool collectors.
///
/// Gauges live only here (the `gauge!` macro path, re-emitted every tick): the exporter evicts
/// gauge series idle past `observability::sampler::IDLE_TIMEOUT`, which is exactly how a torn-down
/// instance's `world_map_*{inst=...}` series leaves the scrape.
#[cfg(feature = "metrics")]
async fn sample_world_metrics(
    world: &world_core::world::WorldHandle,
    pool: &sqlx::PgPool,
    runtime: &observability::process::RuntimeCollector,
) {
    use metrics::gauge;

    let maps = world.list_maps().await;
    let (mut players, mut bots) = (0_u32, 0_u32);
    // Instanced (non-overworld) copies per map id, for `world_instances_active{map}`.
    let mut instances: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    for summary in &maps {
        // The census `player_count` includes bot player entities; the summary splits them out.
        players += summary.player_count.saturating_sub(summary.bot_count);
        bots += summary.bot_count;
        if !summary.is_overworld {
            *instances.entry(summary.map_id).or_default() += 1;
        }
        // The detail adds what the summary lacks: the gameobject count and the queue depth.
        if let Some(detail) = world
            .get_map_detail(summary.map_id, summary.instance_id)
            .await
        {
            let (map, inst) = (summary.map_id.to_string(), summary.instance_id.to_string());
            gauge!("world_map_players", "map" => map.clone(), "inst" => inst.clone()).set(
                f64::from(detail.player_count.saturating_sub(detail.bot_count)),
            );
            gauge!("world_map_bots", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.bot_count));
            gauge!("world_map_creatures", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.creature_count));
            gauge!("world_map_gameobjects", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.gameobject_count));
            // Per-map memory-heft gauges: what a resident instance holds beyond its live entities.
            // Bounded label cardinality (map/inst), and a torn-down instance's series ages out of
            // the scrape like the other `world_map_*{inst=...}` gauges above.
            gauge!("world_map_dormant_creatures", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.dormant_creatures));
            gauge!("world_map_dormant_objects", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.dormant_objects));
            gauge!("world_map_creature_variants", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.creature_variants));
            gauge!("world_map_gameobject_variants", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.gameobject_variants));
            gauge!("world_map_loot_entries", "map" => map.clone(), "inst" => inst.clone())
                .set(f64::from(detail.loot_entries));
            gauge!("world_map_queue_depth", "map" => map, "inst" => inst)
                .set(f64::from(detail.queue_depth));
        }
    }
    gauge!("world_players_online").set(f64::from(players));
    gauge!("world_bots_online").set(f64::from(bots));
    gauge!("world_maps_active").set(f64::from(u32::try_from(maps.len()).unwrap_or(u32::MAX)));
    for (map_id, count) in instances {
        gauge!("world_instances_active", "map" => map_id.to_string()).set(f64::from(count));
    }
    gauge!("world_sessions_connected").set(f64::from(world_core::metrics::sessions_connected()));
    gauge!("world_tick_diff_ms").set(f64::from(world.tick_diff_sample().average_ms));
    runtime.collect();
    observability::db::record_pool(pool);
}

/// Records this instance's uptime in `realm.uptime`: upserts a row at start (resetting the timers),
/// then every `interval` refreshes `uptime_secs` and the peak `max_players`. A no-op when `realm_id`
/// is unset (`0`) or the realm row is absent — a metric, never a reason to fail startup.
///
/// upstream: World.cpp `World::SetInitialWorldSettings` (`INSERT INTO uptime`) +
/// `World::UpdateSessions` `WUPDATE_UPTIME` (the periodic `UPDATE uptime SET uptime, maxplayers`).
/// OMaNGOS keeps one current row per realm (PK `realm_id`) instead of CMaNGOS's per-start history.
async fn track_uptime(
    pool: sqlx::PgPool,
    world: world_core::world::WorldHandle,
    realm_id: u32,
    interval: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let Ok(realm_id) = i32::try_from(realm_id) else {
        return;
    };
    if realm_id == 0 {
        return;
    }
    // Carries the git revision, not just the crate version: this row is how a bug report filed
    // days ago gets tied to the code that was running. `0.0.1` alone identified nothing — every
    // build the project has ever produced says `0.0.1`.
    let build = shared::build_info::describe(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    if let Err(err) = sqlx::query!(
        "INSERT INTO realm.uptime (realm_id, started_at, server_build, uptime_secs, max_players) \
         VALUES ($1, now(), $2, 0, 0) \
         ON CONFLICT (realm_id) DO UPDATE \
            SET started_at = now(), server_build = excluded.server_build, \
                uptime_secs = 0, max_players = 0",
        realm_id,
        build,
    )
    .execute(&pool)
    .await
    {
        // A missing realm row (FK) or a down DB just disables the metric, never the server.
        tracing::warn!(
            ?err,
            realm_id,
            "uptime: could not record server start; tracker disabled"
        );
        return;
    }

    let start = std::time::Instant::now();
    let mut peak: i32 = 0;
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await; // consume the immediate first tick

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let online = i32::try_from(world.online_list().await.len()).unwrap_or(i32::MAX);
                peak = peak.max(online);
                let secs = i64::try_from(start.elapsed().as_secs()).unwrap_or(i64::MAX);
                if let Err(err) = sqlx::query!(
                    "UPDATE realm.uptime SET uptime_secs = $2, max_players = $3 WHERE realm_id = $1",
                    realm_id,
                    secs,
                    peak,
                )
                .execute(&pool)
                .await
                {
                    tracing::warn!(?err, realm_id, "uptime: refresh failed");
                }
            }
            _ = shutdown.changed() => break,
        }
    }
}

/// Spawns a background task that, on each `SIGUSR1` (`kill -USR1 <pid>`), logs the current
/// allocated/resident byte counts and dumps a jemalloc heap profile (the `heap-prof` feature). This
/// lets a profiling session snapshot at a window's start and end and diff with `jeprof --base`.
///
/// Requires the allocator to have been started with profiling active
/// (`_RJEM_MALLOC_CONF=prof:true,prof_active:true,prof_prefix:jeprof.out`); otherwise `prof.dump`
/// returns an error, which we log. The stats read is independent of profiling and always works.
#[cfg(feature = "heap-prof")]
fn spawn_heap_dump_listener() {
    use tokio::signal::unix::{SignalKind, signal};

    tokio::spawn(async move {
        let mut sigusr1 = match signal(SignalKind::user_defined1()) {
            Ok(sigusr1) => sigusr1,
            Err(err) => {
                tracing::error!(%err, "could not install the SIGUSR1 heap-dump handler");
                return;
            }
        };
        while sigusr1.recv().await.is_some() {
            match read_jemalloc_bytes() {
                Ok((allocated, resident)) => {
                    tracing::info!(allocated, resident, "jemalloc bytes at heap dump");
                }
                Err(err) => tracing::warn!(%err, "could not read jemalloc stats"),
            }
            match dump_heap_profile() {
                Ok(()) => tracing::info!("jemalloc heap profile dumped"),
                Err(err) => tracing::error!(%err, "jemalloc prof.dump failed (is prof active?)"),
            }
        }
    });
}

/// Reads jemalloc's cached `stats.allocated` / `stats.resident` byte counts (the `heap-prof`
/// feature). Advances the stats epoch first, since those counters are only refreshed on advance.
#[cfg(feature = "heap-prof")]
fn read_jemalloc_bytes() -> Result<(usize, usize), tikv_jemalloc_ctl::Error> {
    use tikv_jemalloc_ctl::{epoch, stats};

    epoch::advance()?;
    Ok((stats::allocated::read()?, stats::resident::read()?))
}

/// Triggers a jemalloc heap-profile dump to the configured `prof_prefix` file (the `heap-prof`
/// feature). The `prof.dump` mallctl has no safe wrapper in `tikv-jemalloc-ctl`, so this is the one
/// place the otherwise-`unsafe`-free server reaches for `unsafe` — confined to a profiling-only,
/// feature-gated path.
#[cfg(feature = "heap-prof")]
#[expect(
    unsafe_code,
    reason = "profiling-only: the prof.dump mallctl has no safe wrapper; see SAFETY below"
)]
fn dump_heap_profile() -> Result<(), tikv_jemalloc_ctl::Error> {
    use std::ffi::c_char;

    // SAFETY: `prof.dump` is a documented jemalloc mallctl whose value is a `*const c_char` filename
    // (null = use the configured `prof_prefix`). We pass a null pointer of exactly that type, so the
    // value's type and `size_of` match what the mallctl reads.
    unsafe { tikv_jemalloc_ctl::raw::write::<*const c_char>(b"prof.dump\0", std::ptr::null()) }
}

/// Silvermoon sandbox diagnosis: every 10 s, ask `parking_lot` for lock cycles and log each thread's
/// backtrace in one. A plain OS thread, so it still runs when every runtime worker is stuck.
fn spawn_deadlock_watch() {
    let spawned = std::thread::Builder::new()
        .name("deadlock-watch".to_owned())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(10));
                let cycles = parking_lot::deadlock::check_deadlock();
                for (index, threads) in cycles.iter().enumerate() {
                    for thread in threads {
                        tracing::error!(
                            cycle = index,
                            thread_id = ?thread.thread_id(),
                            backtrace = ?thread.backtrace(),
                            "deadlock detected"
                        );
                    }
                }
            }
        });
    if let Err(err) = spawned {
        tracing::error!(?err, "starting the deadlock watch thread");
    }
}
