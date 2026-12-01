//! `bot-inspector` — a minimal egui window that renders one server-side player-bot's "brain" live.
//!
//! It is a [`WorldInspectService`] gRPC client: it lists the bots on a running world server, then
//! subscribes to one bot's `WatchBotBrain` stream and draws each frame (macro-FSM/World sub-state,
//! BDI intention, GOAP step, current target, active behavior-tree leaf, vitals) as it arrives, with
//! toggles to request the heavier blackboard / BT-trace / threat sections.
//!
//! The gRPC work runs on a Tokio runtime; the UI thread only sends commands and drains frames over
//! channels (immediate-mode, never blocking). The `inspection` eframe feature lets `egui_mcp`
//! drive/screenshot the window during development.
//!
//! [`WorldInspectService`]: admin_proto::v1::world_inspect_service_client

mod app;
mod breakpoints;
mod decisions;
mod events;
mod timeline;
mod worker;

use anyhow::{Context, Result};
use clap::Parser;
use tokio::sync::mpsc;

use crate::app::BotInspectorApp;

/// Watch a OMaNGOS world server's player-bot brains over the inspection gRPC plane.
#[derive(Parser)]
#[command(
    name = "bot-inspector",
    about = "Live egui inspector for server-side player-bot brains"
)]
struct Cli {
    /// The world server's inspection gRPC endpoint (the same loopback port as `WorldAdminService`).
    #[arg(
        long,
        env = "BOT_INSPECTOR_ENDPOINT",
        default_value = "http://127.0.0.1:50052"
    )]
    endpoint: String,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    // The runtime outlives `run_native` (which blocks until the window closes), so the controller
    // task keeps running for the app's whole lifetime. We hand the app a clone of the runtime handle
    // rather than the runtime itself, per eframe's lifecycle ownership.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("bot-inspector-rt")
        .build()
        .context("build Tokio runtime")?;
    let handle = runtime.handle().clone();

    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OMaNGOS bot inspector")
            .with_inner_size([900.0, 640.0]),
        ..Default::default()
    };

    let endpoint = cli.endpoint;
    eframe::run_native(
        "bot-inspector",
        options,
        Box::new(move |cc| {
            // Spawn the controller now that we have the egui Context to wake on new frames.
            handle.spawn(worker::run(
                endpoint.clone(),
                command_rx,
                event_tx,
                cc.egui_ctx.clone(),
            ));
            Ok(Box::new(BotInspectorApp::new(
                endpoint, command_tx, event_rx,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("eframe: {err}"))?;

    Ok(())
}
