//! `fakehuman`: run a registered live scenario against a local world.
//!
//! ```text
//! fakehuman list
//! fakehuman run group-follow --account GM --password gm
//! ```

use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use fakehuman::scenario::{self, ScenarioCtx, Spot, TownLifeOptions};
use fakehuman::{CharSpec, Class, Race, ServerConfig, inspect};

#[derive(Parser)]
#[command(
    name = "fakehuman",
    version,
    about = "Headless 1.12.1 players that drive OMaNGOS bot scenarios"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List the registered scenarios.
    List,
    /// Run one scenario live; exits non-zero when it fails.
    Run(Box<RunArgs>),
}

#[derive(clap::Args)]
struct RunArgs {
    /// The scenario's registered name (see `fakehuman list`).
    scenario: String,
    /// realmd `host[:port]`.
    #[arg(long, env = "FAKEHUMAN_REALMD", default_value = "127.0.0.1:3724")]
    realmd: String,
    /// Realm to enter, by name; the first listed when absent.
    #[arg(long, env = "FAKEHUMAN_REALM")]
    realm: Option<String>,
    /// Override the realm list's world address (`host:port`).
    #[arg(long, env = "FAKEHUMAN_WORLD")]
    world: Option<String>,
    /// The world's inspect gRPC endpoint.
    #[arg(long, env = "FAKEHUMAN_INSPECT", default_value = inspect::DEFAULT_ENDPOINT)]
    inspect: String,
    /// A GM account (security >= 2; `dbtool bootstrap` creates one at 3).
    #[arg(long, env = "FAKEHUMAN_ACCOUNT")]
    account: String,
    /// The account's password.
    #[arg(long, env = "FAKEHUMAN_PASSWORD")]
    password: String,
    /// The human's character, created on first use (letters only).
    #[arg(long, env = "FAKEHUMAN_CHARACTER", default_value = "Fakehuman")]
    character: String,
    /// Race for a newly created character.
    #[arg(long, default_value = "human")]
    race: Race,
    /// Class for a newly created character.
    #[arg(long, default_value = "warrior")]
    class: Class,
    /// A bot to use by name (repeatable); offline bots are `.bot add`-ed. Without any, online
    /// same-faction bots are picked.
    #[arg(long = "bot")]
    bots: Vec<String>,
    /// Where to stage, `x,y,z,map`; defaults to the faction's starting area.
    #[arg(long, allow_hyphen_values = true)]
    spot: Option<Spot>,
    /// How far the human walks, in yards.
    #[arg(long, default_value_t = 40.0)]
    walk_yards: f32,
    /// How long the bots get to catch up, in seconds.
    #[arg(long, default_value_t = 30)]
    follow_timeout_secs: u64,
    /// How close (ground distance, yards) a bot must come to count as following.
    #[arg(long, default_value_t = 12.0)]
    follow_radius: f32,
    /// Population scenarios: how many bots must gather around the human.
    #[arg(long, default_value_t = 8)]
    expect_bots: usize,
    /// Population scenarios: how long the bots get to gather, in seconds.
    #[arg(long, default_value_t = 180)]
    population_timeout_secs: u64,
    /// `empty-realm-drains`: how long after the human leaves every bot must be gone, in seconds
    /// (past the world's `[playerbots.population].empty_grace_secs`).
    #[arg(long, default_value_t = 660)]
    drain_timeout_secs: u64,
    /// `human-moves-zones`: where the human jumps to, `x,y,z,map`; defaults per faction.
    #[arg(long, allow_hyphen_values = true)]
    far_spot: Option<Spot>,
    /// `wild-questing`: how long the human stands in the quest area, in seconds.
    #[arg(long, default_value_t = 600)]
    watch_secs: u64,
    /// `wild-questing`: how many objective kills at quest spots the run must see. `dungeon-lead`:
    /// the route pack the run must lead past (at least the third).
    #[arg(long, default_value_t = 1)]
    expect_objective_kills: usize,
    /// `wild-questing`: the fewest objective kills per bot seen around the human.
    #[arg(long, default_value_t = 0.9)]
    min_kills_per_bot: f64,
    /// `town-life`: how long the human idles in town, in minutes.
    #[arg(long, default_value_t = 10)]
    idle_mins: u64,
    /// `town-life`: the bot text catalog (the playerbots checkout's
    /// `sql/world/ai_playerbot_texts.sql`, the file `dbtool import` loads).
    #[arg(
        long,
        env = "FAKEHUMAN_TEXTS_SQL",
        default_value = "../playerbots/sql/world/ai_playerbot_texts.sql"
    )]
    texts_sql: std::path::PathBuf,
    /// `town-life`: the zone name of `--spot`'s channels (`General - <zone>`); defaults to the
    /// default town's (Stormwind City / Orgrimmar).
    #[arg(long)]
    zone_name: Option<String>,
    /// `town-life`: the world's `[playerbots.town_life].general_interval_secs`.
    #[arg(long, default_value_t = 90)]
    general_interval_secs: u64,
    /// `town-life`: the world's `[playerbots.town_life].trade_interval_secs`.
    #[arg(long, default_value_t = 150)]
    trade_interval_secs: u64,
    /// `town-life`: the world's `[playerbots.town_life].lfg_interval_secs`.
    #[arg(long, default_value_t = 150)]
    lfg_interval_secs: u64,
    /// `town-life`: how many counter visits (auction house, bank, vendor, …) bots must make.
    #[arg(long, default_value_t = 3)]
    expect_visits: usize,
    /// `town-life`: at how many different kinds of counter.
    #[arg(long, default_value_t = 3)]
    expect_visit_kinds: usize,
    /// `town-life`: how many bot channel lines must arrive.
    #[arg(long, default_value_t = 1)]
    expect_channel_lines: usize,
    /// `town-life`: how many bots must leave, and how many arrive.
    #[arg(long, default_value_t = 1)]
    expect_turnover: usize,
}

impl RunArgs {
    fn into_ctx(self: Box<Self>) -> ScenarioCtx {
        ScenarioCtx {
            server: ServerConfig {
                realmd: self.realmd,
                realm: self.realm,
                world: self.world,
            },
            inspect_endpoint: self.inspect,
            account: self.account,
            password: self.password,
            character: CharSpec {
                name: self.character,
                race: self.race,
                class: self.class,
                gender: 0,
            },
            bots: self.bots,
            spot: self.spot,
            walk_yards: self.walk_yards,
            follow_timeout: Duration::from_secs(self.follow_timeout_secs),
            follow_radius: self.follow_radius,
            expect_bots: self.expect_bots,
            population_timeout: Duration::from_secs(self.population_timeout_secs),
            drain_timeout: Duration::from_secs(self.drain_timeout_secs),
            far_spot: self.far_spot,
            watch: Duration::from_secs(self.watch_secs),
            expect_objective_kills: self.expect_objective_kills,
            min_kills_per_bot: self.min_kills_per_bot,
            town: TownLifeOptions {
                idle: Duration::from_secs(self.idle_mins * 60),
                texts_sql: self.texts_sql,
                zone_name: self.zone_name,
                general_interval: Duration::from_secs(self.general_interval_secs),
                trade_interval: Duration::from_secs(self.trade_interval_secs),
                lfg_interval: Duration::from_secs(self.lfg_interval_secs),
                expect_visits: self.expect_visits,
                expect_visit_kinds: self.expect_visit_kinds,
                expect_channel_lines: self.expect_channel_lines,
                expect_turnover: self.expect_turnover,
            },
        }
    }
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stdout)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_unset| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    match cli.command {
        Cmd::List => {
            for entry in scenario::SCENARIOS {
                tracing::info!(scenario = entry.name, summary = entry.summary, "registered");
            }
            ExitCode::SUCCESS
        }
        Cmd::Run(args) => {
            let entry = match scenario::find(&args.scenario) {
                Ok(entry) => entry,
                Err(err) => {
                    tracing::error!(%err, "unknown scenario");
                    return ExitCode::FAILURE;
                }
            };
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    tracing::error!(?err, "starting the tokio runtime");
                    return ExitCode::FAILURE;
                }
            };
            let ctx = args.into_ctx();
            tracing::info!(scenario = entry.name, "running");
            match runtime.block_on((entry.run)(ctx)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    // The whole context chain, outermost first.
                    let chain = format!("{err:#}");
                    tracing::error!(scenario = entry.name, err = %chain, "FAILED");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
