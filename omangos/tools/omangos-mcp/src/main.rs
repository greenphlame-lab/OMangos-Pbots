//! `omangos-mcp` — a Model Context Protocol server that surfaces the world server's read-only
//! [`WorldInspectService`](admin_proto::v1::world_inspect_service_server) as MCP tools over stdio.
//!
//! It is a thin, schema-stable bridge: each MCP tool maps one-for-one onto an inspection RPC, opens
//! a connection to the world server's loopback gRPC plane (`:50052` by default), and returns the
//! reply as structured JSON ([`dto`]). An LLM agent (or any MCP client) can then reason over live
//! maps, entities and player-bot "brains" during development. The server only observes — there is no
//! mutation surface here.
//!
//! Register it with `claude mcp add omangos-mcp -- <path-to-binary>` (optionally
//! `--env OMANGOS_INSPECT_ENDPOINT=http://host:port`).

mod dto;

use std::time::Duration;

use admin_proto::v1 as pb;
use admin_proto::v1::world_inspect_service_client::WorldInspectServiceClient;
use anyhow::Context as _;
use clap::Parser;
use rmcp::ServerHandler;
use rmcp::ServiceExt as _;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ErrorData};
use rmcp::transport::stdio;
use rmcp::{tool, tool_handler, tool_router};
use serde::Serialize;
use tonic::transport::{Channel, Endpoint};
use tonic::{Code, Status};

/// The longest window `capture_bot_brain` will stream frames for, regardless of the requested
/// `duration_ms`. Keeps a single tool call from holding a subscription open indefinitely.
const CAPTURE_MAX_MS: u64 = 60_000;

/// The `BT_TRACE` section bit. The server records a bot's decision trace only while someone is
/// subscribed with this bit, so a point-in-time `inspect_bot_brain` asking for it briefly
/// subscribes to get a freshly traced frame.
const BT_TRACE_BIT: u32 = 16;

/// How long `inspect_bot_brain` waits for a freshly traced frame before falling back to the plain
/// snapshot (a bot ticks ~5 Hz; a far-LOD bot can skip ticks).
const TRACE_WAIT_MS: u64 = 3_000;

/// Command-line / environment configuration.
#[derive(Debug, Parser)]
#[command(
    name = "omangos-mcp",
    about = "MCP bridge to the world server's WorldInspectService"
)]
struct Cli {
    /// gRPC endpoint of the world server's inspection plane.
    #[arg(
        long,
        env = "OMANGOS_INSPECT_ENDPOINT",
        default_value = "http://127.0.0.1:50052"
    )]
    endpoint: String,
}

/// The tool input-argument types.
///
/// They live in their own module so the module-level `allow` can absorb the `.unwrap()` that the
/// `schemars::JsonSchema` derive expands into — generated code the workspace's `disallowed_methods`
/// lint would otherwise reject — without relaxing the lint for any hand-written code.
mod args {
    #![expect(
        clippy::disallowed_methods,
        reason = "the schemars JsonSchema derive expands to an internal .unwrap()"
    )]

    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Selects one live map by id + instance.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct MapDetailArgs {
        /// The map id (e.g. 0 Eastern Kingdoms, 1 Kalimdor, or a dungeon/raid map id).
        pub map_id: u32,
        /// The instance id; 0 for the open-world/continent map.
        pub instance_id: u32,
    }

    /// Names a single entity by its raw guid.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct EntityArgs {
        /// The entity's raw guid as a DECIMAL STRING, exactly as every tool result reports it.
        /// Players, creatures, gameobjects, dynobjects, corpses.
        pub guid: String,
    }

    /// A spatial query around one unit.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct EntitiesNearArgs {
        /// The raw guid of the unit at the query origin, as a DECIMAL STRING.
        pub guid: String,
        /// Search radius in world units.
        pub radius: f32,
    }

    /// Requests a sectioned snapshot of one bot's brain.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct InspectBotArgs {
        /// The bot's raw player guid (its inspection handle), as a DECIMAL STRING.
        pub guid: String,
        /// `BotSection` bitmask selecting extra sections (FSM=1, BDI=2, GOAP=4, BLACKBOARD=8,
        /// `BT_TRACE`=16, THREAT=32, ENCOUNTER=64, GROUP=128, VITALS=256). 0 yields the core tier
        /// only; unknown bits are ignored.
        #[serde(default)]
        pub sections: u32,
    }

    /// Captures a bounded window of a bot's brain stream.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct CaptureBotArgs {
        /// The bot's raw player guid (its inspection handle), as a DECIMAL STRING.
        pub guid: String,
        /// How long to collect frames, in milliseconds (clamped to at most 60000).
        pub duration_ms: u64,
        /// `BotSection` bitmask for per-frame detail; 0 streams the cheap core tier.
        #[serde(default)]
        pub sections: u32,
    }
}

use args::{CaptureBotArgs, EntitiesNearArgs, EntityArgs, InspectBotArgs, MapDetailArgs};

/// The MCP server state: a (lazily-connected, cheaply-cloned) inspection client.
#[derive(Clone)]
struct InspectMcp {
    client: WorldInspectServiceClient<Channel>,
}

#[tool_router]
impl InspectMcp {
    fn new(client: WorldInspectServiceClient<Channel>) -> Self {
        Self { client }
    }

    /// List every live map on the world server with its entity census.
    #[tool(description = "List every live map on the world server with its entity census.")]
    async fn list_maps(&self) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        match client.list_maps(pb::ListMapsRequest {}).await {
            Ok(resp) => {
                let maps: Vec<dto::MapSummary> =
                    resp.into_inner().maps.into_iter().map(Into::into).collect();
                ok_list("maps", &maps)
            }
            Err(status) => rpc_error(&status),
        }
    }

    /// The detailed census of one live map (counts by kind, tick latency, queue depth).
    #[tool(
        description = "Detailed census of one live map: entity counts by kind, tick latency \
                          percentiles, and command-queue depth."
    )]
    async fn get_map_detail(
        &self,
        Parameters(args): Parameters<MapDetailArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        let req = pb::GetMapDetailRequest {
            map_id: args.map_id,
            instance_id: args.instance_id,
        };
        match client.get_map_detail(req).await {
            Ok(resp) => ok_json(&dto::MapDetail::from(resp.into_inner())),
            Err(status) => rpc_error(&status),
        }
    }

    /// A full read-only view of one live entity (vitals, position, auras, threat, in-flight cast).
    #[tool(
        description = "Full read-only view of one live entity by guid: vitals, position, auras, \
                          threat table, and any in-flight cast."
    )]
    async fn inspect_entity(
        &self,
        Parameters(args): Parameters<EntityArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        let req = pb::InspectEntityRequest {
            guid: parse_guid(&args.guid)?,
        };
        match client.inspect_entity(req).await {
            Ok(resp) => ok_json(&dto::EntityView::from(resp.into_inner())),
            Err(status) => rpc_error(&status),
        }
    }

    /// The entities within `radius` world-units of a unit.
    #[tool(
        description = "List the entities within a radius (world units) of a unit guid, nearest \
                          first."
    )]
    async fn entities_near(
        &self,
        Parameters(args): Parameters<EntitiesNearArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        let req = pb::EntitiesNearRequest {
            guid: parse_guid(&args.guid)?,
            radius: args.radius,
        };
        match client.entities_near(req).await {
            Ok(resp) => {
                let entities: Vec<dto::NearbyEntity> = resp
                    .into_inner()
                    .entities
                    .into_iter()
                    .map(Into::into)
                    .collect();
                ok_list("entities", &entities)
            }
            Err(status) => rpc_error(&status),
        }
    }

    /// A cheap directory row for every server-side bot across every live map.
    #[tool(
        description = "List every server-side player-bot across all live maps (handle, name, \
                          map, class, role, active FSM state) with its plain-language `why` line: \
                          one sentence saying what the bot is doing and what holds it back. \
                          Bot brains need a world server built with the `bot-debug` feature; \
                          without it every bot tool answers \"built without bot-debug\"."
    )]
    async fn list_bots(&self) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        match client.list_bots(pb::ListBotsRequest {}).await {
            Ok(resp) => {
                let bots: Vec<dto::BotSummary> =
                    resp.into_inner().bots.into_iter().map(Into::into).collect();
                ok_list("bots", &bots)
            }
            Err(status) => rpc_error(&status),
        }
    }

    /// A sectioned point-in-time snapshot of one bot's brain.
    #[tool(
        description = "Point-in-time snapshot of one bot's brain, always with its plain-language \
                          `why` line. `sections` is a BotSection bitmask (FSM=1, BDI=2, GOAP=4, \
                          BLACKBOARD=8, BT_TRACE=16, THREAT=32, ENCOUNTER=64, GROUP=128, \
                          VITALS=256); 0 returns the core tier only. BT_TRACE adds the DECISION \
                          TRACE of a freshly traced tick (`bt_trace.decisions`: every behaviour-tree \
                          node visited, pre-order with `depth`, its result, the `reason` it gave and \
                          `on_path` for the winning path) and the movement ARBITER log \
                          (`bt_trace.arbiter`: each movement request, its source node, and whether \
                          it was applied / outranked / held / superseded) — the tool briefly \
                          subscribes to get one. Needs a `bot-debug` world server."
    )]
    async fn inspect_bot_brain(
        &self,
        Parameters(args): Parameters<InspectBotArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        let guid = parse_guid(&args.guid)?;
        if args.sections & BT_TRACE_BIT != 0
            && let Some(frame) = self.first_traced_frame(guid, args.sections).await
        {
            return ok_json(&dto::BotBrainSnapshot::from(frame));
        }
        let req = pb::InspectBotBrainRequest {
            guid,
            sections: args.sections,
        };
        match client.inspect_bot_brain(req).await {
            Ok(resp) => ok_json(&dto::BotBrainSnapshot::from(resp.into_inner())),
            Err(status) => rpc_error(&status),
        }
    }

    /// Subscribe to a bot's brain stream and collect a bounded window of frames.
    #[tool(
        description = "Subscribe to a bot's brain stream and collect every frame emitted within \
                          `duration_ms` (clamped to 60000), returning the ordered sequence — \
                          \"watch it think\". `sections` selects per-frame detail (0 = core tier); \
                          every frame carries the `why` line. With BT_TRACE=16 each frame also \
                          carries that tick's decision trace (`bt_trace.decisions`, nodes with \
                          result / reason / on_path) and movement arbiter log (`bt_trace.arbiter`). \
                          Needs a `bot-debug` world server."
    )]
    async fn capture_bot_brain(
        &self,
        Parameters(args): Parameters<CaptureBotArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut client = self.client.clone();
        let req = pb::WatchBotBrainRequest {
            guid: parse_guid(&args.guid)?,
            sections: args.sections,
        };
        let mut stream = match client.watch_bot_brain(req).await {
            Ok(resp) => resp.into_inner(),
            Err(status) => return rpc_error(&status),
        };

        let window = Duration::from_millis(args.duration_ms.min(CAPTURE_MAX_MS));
        let deadline = tokio::time::sleep(window);
        tokio::pin!(deadline);

        let mut frames: Vec<dto::BotBrainSnapshot> = Vec::new();
        loop {
            tokio::select! {
                biased;
                () = &mut deadline => break,
                message = stream.message() => match message {
                    Ok(Some(frame)) => frames.push(frame.into()),
                    // Clean end-of-stream: the bot's map dropped it.
                    Ok(None) => break,
                    Err(status) => {
                        // A NOT_FOUND before any frame means the bot was never owned by a live map;
                        // surface that as a tool error. A later error just truncates the window.
                        if frames.is_empty() {
                            return rpc_error(&status);
                        }
                        break;
                    }
                },
            }
        }

        ok_list("frames", &frames)
    }
}

impl InspectMcp {
    /// Subscribe to `guid` with `sections` (which include `BT_TRACE`) and return the first frame
    /// carrying a decision trace, or `None` when none arrives within [`TRACE_WAIT_MS`] (or the
    /// stream cannot be opened) — the caller then falls back to the unary snapshot.
    async fn first_traced_frame(&self, guid: u64, sections: u32) -> Option<pb::BotBrainSnapshot> {
        let mut client = self.client.clone();
        let req = pb::WatchBotBrainRequest { guid, sections };
        let mut stream = client.watch_bot_brain(req).await.ok()?.into_inner();
        let wait = tokio::time::sleep(Duration::from_millis(TRACE_WAIT_MS));
        tokio::pin!(wait);
        loop {
            tokio::select! {
                biased;
                () = &mut wait => return None,
                message = stream.message() => match message {
                    Ok(Some(frame)) => {
                        if frame.bt_trace.as_ref().is_some_and(|t| t.traced_at_ms > 0) {
                            return Some(frame);
                        }
                    }
                    Ok(None) | Err(_) => return None,
                },
            }
        }
    }
}

#[tool_handler]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "rmcp's #[tool_handler] expands to async trait methods with nothing to await"
)]
impl ServerHandler for InspectMcp {}

/// Serialize a value to JSON, mapping any failure onto an MCP internal error.
fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<serde_json::Value, ErrorData> {
    serde_json::to_value(value).map_err(|err| {
        ErrorData::internal_error(format!("serializing inspect result: {err}"), None)
    })
}

/// Serialize a tool's DTO payload into a structured-JSON [`CallToolResult`].
/// Parse a guid argument that arrives as a decimal string.
///
/// Every guid this server EMITS is a decimal string, because a 1.12 creature or gameobject guid
/// sets the high bits and exceeds 2^53 — the point past which a JSON number cannot round-trip
/// (see `dto`'s module docs). The arguments were `u64` while the results were strings, so a client
/// that fed a creature guid straight back in had it silently rounded by its JSON encoder: guid
/// 17379390995308787541 arrived as 17379390995308788000 and the lookup failed with "no live map
/// holds entity". Taking the string on both sides closes that round trip.
fn parse_guid(raw: &str) -> Result<u64, ErrorData> {
    raw.trim().parse::<u64>().map_err(|err| {
        ErrorData::invalid_params(
            format!("guid must be a decimal string naming a u64, got {raw:?}: {err}"),
            None,
        )
    })
}

fn ok_json<T: Serialize>(value: &T) -> Result<CallToolResult, ErrorData> {
    Ok(CallToolResult::structured(to_json(value)?))
}

/// Serialize a list payload under a named key.
///
/// MCP `structuredContent` must be a JSON object, not a bare array, so every list-returning tool
/// wraps its rows under a single field (`maps`, `bots`, `entities`, `frames`) rather than returning
/// the array at the top level.
fn ok_list<T: Serialize>(key: &'static str, items: &[T]) -> Result<CallToolResult, ErrorData> {
    let mut object = serde_json::Map::with_capacity(1);
    object.insert(key.to_owned(), to_json(items)?);
    Ok(CallToolResult::structured(serde_json::Value::Object(
        object,
    )))
}

/// Map a failed inspection RPC onto a tool result.
///
/// `NOT_FOUND` is the expected "no such map/entity/bot" outcome, so it becomes a caller-visible
/// tool-level error (the agent sees the message). So is a world server built without the
/// `bot-debug` feature answering a bot-brain tool (`FAILED_PRECONDITION` "built without bot-debug"):
/// the agent is told plainly that bot brains are compiled out of that server, not handed an empty
/// list or a protocol fault. Anything else is a transport/server fault that the MCP client should
/// treat as a protocol error.
fn rpc_error(status: &Status) -> Result<CallToolResult, ErrorData> {
    if status.code() == Code::NotFound || admin_proto::is_bot_debug_unavailable(status) {
        Ok(CallToolResult::error(vec![ContentBlock::text(
            status.message().to_owned(),
        )]))
    } else {
        Err(ErrorData::internal_error(
            format!("inspect rpc failed: {status}"),
            None,
        ))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // The MCP protocol owns stdout — every diagnostic must go to stderr.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let channel = Endpoint::from_shared(cli.endpoint.clone())
        .with_context(|| format!("invalid inspect endpoint `{}`", cli.endpoint))?
        .connect_lazy();
    let client = WorldInspectServiceClient::new(channel);

    tracing::info!(endpoint = %cli.endpoint, "omangos-mcp serving WorldInspectService over stdio");

    let running = InspectMcp::new(client)
        .serve(stdio())
        .await
        .context("starting the MCP stdio server")?;
    running.waiting().await.context("MCP server stopped")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_guid, rpc_error};

    /// A server built without `bot-debug` answers the bot-brain tools with a caller-visible message
    /// naming the missing feature — not an empty bot list, and not a protocol error.
    #[test]
    fn a_server_without_bot_debug_is_reported_as_a_plain_message() {
        let result = rpc_error(&admin_proto::bot_debug_unavailable())
            .expect("a tool-level result, not a protocol error");
        assert_eq!(result.is_error, Some(true));
        let text = serde_json::to_string(&result.content).expect("content serialises");
        assert!(
            text.contains("built without bot-debug"),
            "the agent must be told why: {text}"
        );
        // Any other precondition failure is still a server fault.
        assert!(rpc_error(&tonic::Status::failed_precondition("other")).is_err());
    }

    /// The guid of a real live creature, taken from an `entities_near` result on a running world.
    /// It is above 2^53, which is the whole point: a 1.12 creature guid packs its high-guid type
    /// and template entry into the upper bits, so it cannot survive a JSON number.
    const LIVE_CREATURE_GUID: &str = "17379390995308787541";

    /// A guid must round-trip through the argument exactly. Before this, the tool RESULTS were
    /// decimal strings but the tool ARGUMENTS were `u64`, so a client that pasted a creature guid
    /// straight back in had its JSON encoder round it — 17379390995308787541 arrived as
    /// 17379390995308788000 and the lookup failed with "no live map holds entity". Only guids
    /// under 2^53 (players and bots, which are small counters) worked, which is why the gap went
    /// unnoticed.
    #[test]
    fn a_creature_guid_above_two_to_the_fifty_three_survives_the_argument() {
        let parsed = parse_guid(LIVE_CREATURE_GUID).expect("a decimal u64 string parses");
        assert_eq!(
            parsed.to_string(),
            LIVE_CREATURE_GUID,
            "the guid must come back out byte-identical"
        );
        assert!(
            parsed > (1_u64 << 53),
            "arrange: this fixture is only meaningful above the JSON-number limit"
        );
        // What the old `u64` argument did to it, spelled out so the regression is unmistakable.
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "demonstrating the precision loss this fix exists to prevent"
        )]
        let through_a_json_number = parsed as f64 as u64;
        assert_ne!(
            through_a_json_number, parsed,
            "a JSON number cannot carry this guid — that is the bug being pinned"
        );
    }

    /// Whitespace is tolerated (clients pad), but a non-numeric guid is a caller error rather than
    /// a silent zero — a `0` guid names nothing and would surface as a confusing not-found.
    #[test]
    fn a_padded_guid_parses_and_a_junk_guid_is_refused() {
        assert_eq!(parse_guid("  25071  ").expect("padding is trimmed"), 25071);
        assert!(parse_guid("not-a-guid").is_err());
        assert!(parse_guid("").is_err());
        assert!(parse_guid("-1").is_err());
    }
}
