#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_names,
    clippy::map_unwrap_or,
    reason = "throwaway developer inspection CLI: printing to stdout is its whole job"
)]
//! One-shot inspection CLI over the world server's read-only `WorldInspectService`.
//!
//! A throwaway developer tool (not shipped): mirrors the omangos-mcp bridge but prints raw
//! debug JSON to stdout for a single query, so an agent can observe live bot brains without an
//! MCP round-trip. Usage:
//!   cargo run -p omangos-mcp --example inspect -- bots
//!   cargo run -p omangos-mcp --example inspect -- brain <guid> <sections>
//!   cargo run -p omangos-mcp --example inspect -- near <guid> <radius>
//!   cargo run -p omangos-mcp --example inspect -- entity <guid>
//!   cargo run -p omangos-mcp --example inspect -- capture <guid> <ms>

use admin_proto::v1 as pb;
use admin_proto::v1::world_inspect_service_client::WorldInspectServiceClient;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let endpoint = std::env::var("OMANGOS_INSPECT_ENDPOINT")
        .unwrap_or_else(|_| "http://127.0.0.1:50052".to_string());
    let mut client = WorldInspectServiceClient::connect(endpoint).await?;

    let cmd = args.first().map(String::as_str).unwrap_or("bots");
    match cmd {
        "bots" => {
            let resp = client.list_bots(pb::ListBotsRequest {}).await?.into_inner();
            for b in resp.bots {
                println!(
                    "handle={} name={:<12} map={} inst={} class={} role={} fsm={}",
                    b.handle, b.name, b.map_id, b.instance_id, b.class, b.role, b.active_fsm
                );
            }
        }
        "brain" => {
            let guid: u64 = args.get(1).expect("guid").parse()?;
            let sections: u32 = args.get(2).map_or(Ok(0), |s| s.parse())?;
            let resp = client
                .inspect_bot_brain(pb::InspectBotBrainRequest { guid, sections })
                .await?
                .into_inner();
            println!("{resp:#?}");
        }
        "near" => {
            let guid: u64 = args.get(1).expect("guid").parse()?;
            let radius: f32 = args.get(2).map_or(Ok(40.0), |s| s.parse())?;
            let resp = client
                .entities_near(pb::EntitiesNearRequest { guid, radius })
                .await?
                .into_inner();
            for e in resp.entities {
                println!(
                    "guid={} name={:<16} kind={} dist={:.1} hp%={} alive={} hostile={}",
                    e.guid, e.name, e.kind, e.distance, e.health_pct, e.alive, e.hostile
                );
            }
        }
        "entity" => {
            let guid: u64 = args.get(1).expect("guid").parse()?;
            let resp = client
                .inspect_entity(pb::InspectEntityRequest { guid })
                .await?
                .into_inner();
            println!("{resp:#?}");
        }
        "capture" => {
            let guid: u64 = args.get(1).expect("guid").parse()?;
            let ms: u64 = args.get(2).map_or(Ok(3000), |s| s.parse())?;
            capture(&mut client, guid, ms).await?;
        }
        other => {
            eprintln!("unknown command: {other}");
        }
    }
    Ok(())
}

/// Watch one bot's brain for `ms` and print the DISTINCT `BT_TRACE` monitor lines it emitted,
/// each with an occurrence count and the first/last offset at which it appeared.
///
/// `inspect_bot_brain` cannot show these: per-bot trace capture is armed only for the lifetime of
/// a `WatchBotBrain` subscription that asks for `BT_TRACE`. Collapsing the stream to counted
/// distinct lines is what makes a whole-population sweep greppable from a shell — the raw frame
/// JSON repeats the same handful of lines 20x/second and drowns the signal. The count is also the
/// measurement that matters for a rotation: `n=8 t=57..14060ms` on a five-minute cooldown is a
/// cooldown that is not being honoured.
async fn capture(
    client: &mut WorldInspectServiceClient<tonic::transport::Channel>,
    guid: u64,
    ms: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    /// `FSM | BT_TRACE | VITALS` — the sections this readout renders.
    const SECTIONS: u32 = 1 | 16 | 256;

    let mut stream = client
        .watch_bot_brain(pb::WatchBotBrainRequest {
            guid,
            sections: SECTIONS,
        })
        .await?
        .into_inner();
    let deadline = tokio::time::sleep(Duration::from_millis(ms));
    tokio::pin!(deadline);

    // line -> (occurrences, first offset ms, last offset ms)
    let mut seen: BTreeMap<String, (u32, u128, u128)> = BTreeMap::new();
    let mut name = String::new();
    let mut class = 0u32;
    let mut frames = 0u32;
    let started = Instant::now();
    loop {
        tokio::select! {
            biased;
            () = &mut deadline => break,
            msg = stream.message() => match msg {
                Ok(Some(frame)) => {
                    frames += 1;
                    name.clone_from(&frame.name);
                    class = frame.class;
                    let at = started.elapsed().as_millis();
                    let Some(trace) = frame.bt_trace else { continue };
                    let leaf = (!trace.active_leaf.is_empty())
                        .then(|| format!("<leaf> {}", trace.active_leaf));
                    for line in trace.lines.into_iter().chain(leaf) {
                        let entry = seen.entry(line).or_insert((0, at, at));
                        entry.0 += 1;
                        entry.2 = at;
                    }
                }
                // Clean end-of-stream or a mid-window error just truncates the window.
                Ok(None) | Err(_) => break,
            },
        }
    }

    if seen.is_empty() {
        println!("{guid}|{name}|c{class}|<no trace lines in {ms}ms, frames={frames}>");
    }
    for (line, (n, first, last)) in &seen {
        println!("{guid}|{name}|c{class}|n={n} t={first}..{last}ms frames={frames}|{line}");
    }
    Ok(())
}
