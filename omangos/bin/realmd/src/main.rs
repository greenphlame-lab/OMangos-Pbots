//! realmd — the realm (authentication) server for the 1.12.1 client.
//!
//! A headless daemon: it speaks the logon protocol (SRP6 challenge/proof) and serves the realm list,
//! logging via `tracing`. It reads no console input; control is out-of-band (future REST/gRPC API).

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use realmd::config::RealmdConfig;
use realmd::{admin, server};
use tokio::task::JoinError;

/// jemalloc as the global allocator: lower fragmentation and better multi-threaded throughput for
/// this long-lived daemon, and it links cleanly into the static musl build.
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Command-line arguments.
#[derive(Parser)]
#[command(
    name = "realmd",
    about = "Realm (authentication) server for the 1.12.1 client"
)]
struct Cli {
    /// Optional TOML configuration file (defaults fill any absent fields).
    #[arg(long)]
    config: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init();

    let cli = Cli::parse();
    let config = RealmdConfig::load(cli.config.as_deref())?;
    let pool = config
        .database
        .connect()
        .await
        .context("connecting to Postgres")?;
    db::REALMD_MIGRATIONS
        .run(&pool)
        .await
        .context("applying realm migrations")?;

    // The auth (TCP) server and the gRPC admin endpoint run side by side, sharing the pool. A single
    // shutdown source (Ctrl-C, or either server exiting) winds both down cleanly.
    let (shutdown_tx, _) = tokio::sync::watch::channel(false);
    let mut servers = tokio::task::JoinSet::new();

    // Prometheus metrics (the opt-in `metrics` feature): install the exporter first — metric
    // descriptions emitted before the recorder exists are silently dropped — then run the ~10 s
    // gauge sampler in the same shutdown-coordinated JoinSet as the servers. realmd has no duration
    // histograms in v1, so no bucket rule is passed. Gauges are published only by the sampler; the
    // connection/outcome chokepoints maintain counters and an atomic (see the `metrics` module).
    #[cfg(feature = "metrics")]
    {
        observability::install(&config.metrics, &[])
            .context("installing the Prometheus metrics exporter")?;
        if config.metrics.enabled {
            let pool = pool.clone();
            // Built after `install` (the constructor registers the `process_*` descriptions);
            // Arc'd so each sampler tick's owned future can hold it (see `sampler::run`).
            let runtime = std::sync::Arc::new(observability::process::RuntimeCollector::new());
            let rx = shutdown_tx.subscribe();
            servers.spawn(async move {
                observability::sampler::run(rx, move || {
                    let (pool, runtime) = (pool.clone(), runtime.clone());
                    async move {
                        metrics::gauge!("realmd_sessions_active")
                            .set(f64::from(realmd::metrics::active_sessions()));
                        runtime.collect();
                        observability::db::record_pool(&pool);
                    }
                })
                .await;
                Ok(())
            });
        }
    }

    {
        let (pool, bind, config) = (pool.clone(), config.bind.clone(), config.clone());
        let mut rx = shutdown_tx.subscribe();
        servers.spawn(async move {
            server::run(&bind, pool, &config, async move {
                let _ = rx.changed().await;
            })
            .await
            .context("auth server")
        });
    }
    {
        let (pool, bind) = (pool, config.grpc_bind.clone());
        let mut rx = shutdown_tx.subscribe();
        servers.spawn(async move {
            admin::serve(&bind, pool, async move {
                let _ = rx.changed().await;
            })
            .await
            .context("gRPC admin endpoint")
        });
    }

    // Run until Ctrl-C or until a server exits (cleanly or with an error), then drain the rest.
    let mut outcome = Ok(());
    tokio::select! {
        signal = tokio::signal::ctrl_c() => {
            signal.context("listening for Ctrl-C")?;
            tracing::info!("shutdown signal received");
        }
        Some(joined) = servers.join_next() => outcome = flatten_join(joined),
    }
    let _ = shutdown_tx.send(true);
    while let Some(joined) = servers.join_next().await {
        let result = flatten_join(joined);
        if outcome.is_ok() {
            outcome = result;
        }
    }
    outcome
}

/// Flattens a joined server task: a panic becomes an error, otherwise its own `Result` stands.
fn flatten_join(joined: Result<Result<()>, JoinError>) -> Result<()> {
    joined.unwrap_or_else(|err| Err(anyhow::anyhow!("server task panicked: {err}")))
}
