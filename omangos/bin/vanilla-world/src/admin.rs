//! The gRPC admin endpoint the world server serves for the server-maintainer control plane:
//! announce, online list, kick, and shutdown. The wire contract lives in the shared [`admin_proto`]
//! crate; the operations route through the [`WorldHandle`].
//!
//! Bound to loopback by default (see [`crate::config::WorldConfig::grpc_bind`]); there is no
//! transport authentication, so a non-loopback bind must add a bearer-token interceptor first.
//! Every op names its subject explicitly (character name) — no session or selection. See ADR 0010.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;

use admin_proto::v1::world_admin_service_server::{WorldAdminService, WorldAdminServiceServer};
use admin_proto::v1::{
    AnnounceRequest, AnnounceResponse, GetMotdRequest, InstallPluginRequest, InstallPluginResponse,
    KickRequest, KickResponse, ListPluginSettingsRequest, ListPluginSettingsResponse,
    ListPluginsRequest, ListPluginsResponse, MotdResponse, OnlineListRequest, OnlineListResponse,
    OnlinePlayer, PingRequest, PingResponse, ReloadPluginsRequest, ReloadPluginsResponse,
    RunGmCommandRequest, RunGmCommandResponse, SaveAllRequest, SaveAllResponse, SetMotdRequest,
    SetPluginSettingRequest, SetPluginSettingResponse, ShutdownEvent, ShutdownPhase,
    ShutdownRequest, ShutdownResponse, UninstallPluginRequest, UninstallPluginResponse,
};
// Only the plugin-settings RPCs build a `PluginSetting`; a plugins-off build never names it.
#[cfg(feature = "plugins")]
use admin_proto::v1::PluginSetting;
// Only constructed by the plugins-feature list handler.
#[cfg(feature = "plugins")]
use admin_proto::v1::PluginInfo;
#[cfg(feature = "inspect")]
use admin_proto::v1::world_inspect_service_server::WorldInspectServiceServer;
use anyhow::{Context, Result};
#[cfg(feature = "inspect")]
use inspect::WorldInspectServer;
use parking_lot::Mutex;
use sqlx::PgPool;
use tokio::sync::{mpsc, watch};
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use tonic::{Request, Response, Status};
use world_core::config::ServerConfig;
use world_core::shutdown::{self, ShutdownOptions};
use world_core::world::WorldHandle;

/// The world-server gRPC admin service: server-administration over the [`WorldHandle`].
pub struct WorldAdminServer {
    world: WorldHandle,
    /// Flipped to request a graceful shutdown of the whole world server (the gRPC `Shutdown` op).
    shutdown: watch::Sender<bool>,
    /// The character/registry database, for control-plane ops that touch it directly (plugin install).
    pool: PgPool,
    /// The server config — the plugins directory for resolving a plugin's component file.
    config: Arc<ServerConfig>,
    /// The cancel handle of the in-progress timed shutdown countdown, if any. Two `Shutdown` RPCs
    /// (schedule and cancel) coordinate through it — genuinely shared mutable state between concurrent
    /// handler invocations — so it lives behind a short-critical-section `parking_lot::Mutex` (never
    /// held across an `.await`). upstream: `World::m_ShutdownTimer` (the single live schedule).
    shutdown_countdown: Mutex<Option<CancellationToken>>,
    /// The shutdown story as it unfolds, for `ShutdownAndWait` watchers. Written by the countdown
    /// task and — for the terminal completion, after the maps have drained — by the process teardown
    /// in `main`, which is why the gRPC endpoint is the last thing that server stops.
    progress: watch::Sender<shutdown::ShutdownProgress>,
}

impl WorldAdminServer {
    /// Cancels an in-progress countdown, returning whether there was one to cancel. The countdown
    /// task announces the cancellation itself. upstream: `World::ShutdownCancel`.
    fn cancel_shutdown(&self) -> bool {
        let Some(token) = self.shutdown_countdown.lock().take() else {
            return false;
        };
        token.cancel();
        tracing::warn!("timed server shutdown cancelled via gRPC admin");
        true
    }

    /// Arms a shutdown: either stops the server at once, or replaces any prior countdown with a fresh
    /// one. Shared by `Shutdown` and `ShutdownAndWait` so the two routes cannot drift apart.
    /// upstream: `World::ShutdownServ`.
    fn arm_shutdown(&self, req: &ShutdownRequest) {
        let delay = req.delay_secs.max(0);
        let options = ShutdownOptions {
            restart: req.restart,
            idle: req.idle,
        };

        // An immediate (delay 0, non-idle) shutdown stops at once without a countdown task. The
        // teardown in `main` publishes the drain and completion, so a waiter still sees both.
        if delay == 0 && !options.idle {
            tracing::warn!("world server shutting down immediately via gRPC admin");
            let _ = self.shutdown.send(true);
            return;
        }

        // Replace any prior countdown (cancel it first so its task winds down and does not double the
        // stop signal), then drive a fresh one. The token is held so a later cancel can reach it.
        let token = CancellationToken::new();
        if let Some(prev) = self.shutdown_countdown.lock().replace(token.clone()) {
            prev.cancel();
        }
        tracing::warn!(
            delay_secs = delay,
            restart = options.restart,
            idle = options.idle,
            "timed server shutdown scheduled via gRPC admin"
        );
        let (world, stop, progress) = (
            self.world.clone(),
            self.shutdown.clone(),
            self.progress.clone(),
        );
        tokio::spawn(async move {
            shutdown::run_countdown(world, stop, progress, token, delay, options).await;
        });
    }
}

/// Projects one shutdown-progress value onto its wire event, or `None` for the resting
/// [`shutdown::ShutdownPhase::Idle`] state, which is not a step in any shutdown's story.
fn shutdown_event(progress: &shutdown::ShutdownProgress) -> Option<ShutdownEvent> {
    let phase = match progress.phase {
        shutdown::ShutdownPhase::Idle => return None,
        shutdown::ShutdownPhase::Scheduled => ShutdownPhase::Scheduled,
        shutdown::ShutdownPhase::Countdown => ShutdownPhase::Countdown,
        shutdown::ShutdownPhase::Draining => ShutdownPhase::Draining,
        shutdown::ShutdownPhase::Complete => ShutdownPhase::Complete,
        shutdown::ShutdownPhase::Cancelled => ShutdownPhase::Cancelled,
    };
    Some(ShutdownEvent {
        phase: phase.into(),
        remaining_secs: progress.remaining_secs,
        message: progress.message.clone(),
        restart: progress.restart,
        players_saved: i32::try_from(progress.players_saved).unwrap_or(i32::MAX),
        maps_drained: i32::try_from(progress.maps_drained).unwrap_or(i32::MAX),
    })
}

#[tonic::async_trait]
impl WorldAdminService for WorldAdminServer {
    async fn ping(&self, _request: Request<PingRequest>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            server: "world".to_owned(),
        }))
    }

    async fn announce(
        &self,
        request: Request<AnnounceRequest>,
    ) -> Result<Response<AnnounceResponse>, Status> {
        self.world.announce(request.into_inner().text);
        Ok(Response::new(AnnounceResponse {}))
    }

    async fn online_list(
        &self,
        _request: Request<OnlineListRequest>,
    ) -> Result<Response<OnlineListResponse>, Status> {
        let players = self
            .world
            .online_list()
            .await
            .into_iter()
            .map(|player| OnlinePlayer {
                name: player.name,
                level: i32::from(player.level),
                zone: i32::from(player.zone),
                race: i32::from(player.race),
                class: i32::from(player.class),
                gm_level: i32::from(player.gm_level),
                account_id: i32::try_from(player.account_id).unwrap_or(0),
                map_id: i32::try_from(player.map_id).unwrap_or(0),
                is_bot: player.is_bot,
            })
            .collect();
        Ok(Response::new(OnlineListResponse { players }))
    }

    async fn kick(&self, request: Request<KickRequest>) -> Result<Response<KickResponse>, Status> {
        let found = self
            .world
            .kick_by_name(request.into_inner().character_name)
            .await;
        Ok(Response::new(KickResponse { found }))
    }

    async fn shutdown(
        &self,
        request: Request<ShutdownRequest>,
    ) -> Result<Response<ShutdownResponse>, Status> {
        let req = request.into_inner();

        // Cancel an in-progress countdown. upstream: World::ShutdownCancel.
        if req.cancel {
            return Ok(Response::new(ShutdownResponse {
                scheduled: self.cancel_shutdown(),
            }));
        }
        self.arm_shutdown(&req);
        Ok(Response::new(ShutdownResponse { scheduled: true }))
    }

    type ShutdownAndWaitStream =
        Pin<Box<dyn Stream<Item = Result<ShutdownEvent, Status>> + Send + 'static>>;

    async fn shutdown_and_wait(
        &self,
        request: Request<ShutdownRequest>,
    ) -> Result<Response<Self::ShutdownAndWaitStream>, Status> {
        let req = request.into_inner();
        // Cancelling is not a thing you *wait* for — there would be nothing to report. Rejected
        // rather than silently treated as a schedule, which would shut the server down on a request
        // that asked for the opposite.
        if req.cancel {
            return Err(Status::invalid_argument(
                "cancel is not supported on ShutdownAndWait — use Shutdown to cancel a countdown",
            ));
        }

        // Subscribe *before* arming, so an immediate (delay 0) shutdown cannot complete in the gap
        // and leave this stream watching for an event that already went by.
        let mut progress = self.progress.subscribe();
        progress.mark_unchanged();
        self.arm_shutdown(&req);

        // Relay the progress channel onto the stream, ending at the first terminal phase. Modelled on
        // the inspection service's `watch_bot_brain`. A `watch` always yields the *latest* value, so
        // a slow client may miss an intermediate countdown notice but can never miss the terminal
        // one — which is the event it is actually blocking on.
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(async move {
            loop {
                if progress.changed().await.is_err() {
                    // The world dropped the sender without completing — the process is going away
                    // ungracefully. End the stream; the client reports a shutdown it cannot confirm.
                    return;
                }
                let (event, terminal) = {
                    let progress = progress.borrow_and_update();
                    (shutdown_event(&progress), progress.phase.is_terminal())
                };
                if let Some(event) = event
                    && tx.send(Ok(event)).await.is_err()
                {
                    return; // the client hung up; the shutdown carries on regardless
                }
                if terminal {
                    return;
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn run_gm_command(
        &self,
        request: Request<RunGmCommandRequest>,
    ) -> Result<Response<RunGmCommandResponse>, Status> {
        let req = request.into_inner();
        let response = match self
            .world
            .run_gm_command(req.command, req.character_name)
            .await
        {
            Ok(()) => RunGmCommandResponse {
                ok: true,
                message: String::new(),
            },
            Err(message) => RunGmCommandResponse { ok: false, message },
        };
        Ok(Response::new(response))
    }

    async fn save_all(
        &self,
        _request: Request<SaveAllRequest>,
    ) -> Result<Response<SaveAllResponse>, Status> {
        let saved = i32::try_from(self.world.save_all().await).unwrap_or(i32::MAX);
        Ok(Response::new(SaveAllResponse { saved }))
    }

    async fn get_motd(
        &self,
        _request: Request<GetMotdRequest>,
    ) -> Result<Response<MotdResponse>, Status> {
        Ok(Response::new(MotdResponse {
            motd: self.world.motd().await,
        }))
    }

    async fn set_motd(
        &self,
        request: Request<SetMotdRequest>,
    ) -> Result<Response<MotdResponse>, Status> {
        let motd = self.world.set_motd(request.into_inner().text).await;
        Ok(Response::new(MotdResponse { motd }))
    }

    async fn install_plugin(
        &self,
        request: Request<InstallPluginRequest>,
    ) -> Result<Response<InstallPluginResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let req = request.into_inner();
            let path = self
                .config
                .plugins
                .component_path(&req.name)
                .ok_or_else(|| {
                    Status::invalid_argument(format!(
                        "plugin name `{}` is not a safe component filename",
                        req.name
                    ))
                })?;
            let host = wasm_host::PluginHost::new()
                .map_err(|err| Status::internal(format!("initializing the plugin host: {err}")))?;
            // `install` is synchronous and bridges to async sqlx via `block_in_place` internally; we
            // are on the multi-thread runtime, so calling it directly is sound (and install is rare).
            // `req.version` is deliberately unused: the version comes from the component's own
            // metadata, so a client cannot register a plugin under a version it does not have.
            host.install(&self.pool, &req.name, &path).map_err(|err| {
                Status::internal(format!("installing plugin `{}`: {err}", req.name))
            })?;
            // Hot-reload every loaded map so the freshly-installed plugin dispatches immediately,
            // rather than only on the next map (re)start.
            let maps_reloaded =
                i32::try_from(self.world.reload_plugins().await).unwrap_or(i32::MAX);
            tracing::info!(
                name = req.name,
                path = %path.display(),
                maps_reloaded,
                "plugin installed and hot-reloaded via admin",
            );
            Ok(Response::new(InstallPluginResponse {
                component_path: path.display().to_string(),
                maps_reloaded,
            }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            // Keep the always-present fields live and acknowledge the request.
            let _ = (&self.pool, &self.config, request);
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }

    async fn list_plugins(
        &self,
        _request: Request<ListPluginsRequest>,
    ) -> Result<Response<ListPluginsResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let plugins = gather_plugins(&self.pool, &self.config)
                .await
                .map_err(|err| Status::internal(format!("listing plugins: {err}")))?;
            Ok(Response::new(ListPluginsResponse { plugins }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            let _ = &self.config;
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }

    async fn uninstall_plugin(
        &self,
        request: Request<UninstallPluginRequest>,
    ) -> Result<Response<UninstallPluginResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let name = request.into_inner().name;
            // Resolve the component path so the guest's `on-uninstall` can run; a missing file is
            // not fatal — the DB-side teardown still removes the registry row and owned content.
            let path = self.config.plugins.component_path(&name);
            let component = path.as_deref().filter(|path| path.exists());
            let host = wasm_host::PluginHost::new()
                .map_err(|err| Status::internal(format!("initializing the plugin host: {err}")))?;
            // `uninstall` is synchronous and bridges to async sqlx via `block_in_place` internally;
            // we are on the multi-thread runtime, so calling it directly is sound.
            let found = host
                .uninstall(&self.pool, &name, component)
                .map_err(|err| Status::internal(format!("uninstalling plugin `{name}`: {err}")))?;
            // Hot-reload only when something was actually removed, so a live map drops the plugin
            // immediately instead of dispatching into a now-deregistered component until restart.
            let maps_reloaded = if found {
                i32::try_from(self.world.reload_plugins().await).unwrap_or(i32::MAX)
            } else {
                0
            };
            if found {
                tracing::info!(
                    name,
                    maps_reloaded,
                    "plugin uninstalled and hot-reloaded via admin"
                );
            }
            Ok(Response::new(UninstallPluginResponse {
                found,
                maps_reloaded,
            }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            let _ = (&self.pool, &self.config, request);
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }

    async fn reload_plugins(
        &self,
        _request: Request<ReloadPluginsRequest>,
    ) -> Result<Response<ReloadPluginsResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let maps = i32::try_from(self.world.reload_plugins().await).unwrap_or(i32::MAX);
            tracing::info!(maps, "plugins hot-reloaded via admin");
            Ok(Response::new(ReloadPluginsResponse { maps }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }

    async fn list_plugin_settings(
        &self,
        request: Request<ListPluginSettingsRequest>,
    ) -> Result<Response<ListPluginSettingsResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let name = request.into_inner().name;
            let Some(plugin_id) = plugin_id_by_name(&self.pool, &name).await? else {
                return Ok(Response::new(ListPluginSettingsResponse {
                    found: false,
                    settings: Vec::new(),
                }));
            };
            let settings = read_plugin_settings(&self.pool, plugin_id)
                .await
                .map_err(|err| Status::internal(format!("reading `{name}` settings: {err}")))?;
            Ok(Response::new(ListPluginSettingsResponse {
                found: true,
                settings,
            }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            let _ = (&self.pool, request);
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }

    async fn set_plugin_setting(
        &self,
        request: Request<SetPluginSettingRequest>,
    ) -> Result<Response<SetPluginSettingResponse>, Status> {
        #[cfg(feature = "plugins")]
        {
            let SetPluginSettingRequest {
                name,
                key,
                value,
                reset,
            } = request.into_inner();
            let refused = |type_error: String| {
                Ok(Response::new(SetPluginSettingResponse {
                    found: true,
                    type_error,
                    effective_value: String::new(),
                    maps_reloaded: 0,
                }))
            };
            let missing = || {
                Ok(Response::new(SetPluginSettingResponse {
                    found: false,
                    type_error: String::new(),
                    effective_value: String::new(),
                    maps_reloaded: 0,
                }))
            };
            let Some(plugin_id) = plugin_id_by_name(&self.pool, &name).await? else {
                return missing();
            };
            // Only a key the plugin declared may be set: an operator cannot invent configuration
            // nothing reads, and a typo is refused instead of silently doing nothing.
            let Some((value_kind, declared_value)) =
                read_declared_setting(&self.pool, plugin_id, &key)
                    .await
                    .map_err(|err| Status::internal(format!("reading setting `{key}`: {err}")))?
            else {
                return missing();
            };

            let effective_value = if reset {
                declared_value.clone()
            } else {
                // Validated with the same parser the host reads values through, so anything accepted
                // here is guaranteed readable later — no value can be stored that the plugin then
                // sees as unset.
                match wasm_host::SettingValue::parse(&value_kind, &value) {
                    Some(parsed) => parsed.to_storage(),
                    None => {
                        return refused(format!("`{value}` is not a valid {value_kind} value"));
                    }
                }
            };
            let stored = if reset {
                None
            } else {
                Some(effective_value.clone())
            };
            sqlx::query(
                "UPDATE plugins.plugin_setting SET value = $3, updated_at = now()
                 WHERE plugin_id = $1 AND key = $2",
            )
            .bind(plugin_id)
            .bind(&key)
            .bind(stored.as_deref())
            .execute(&self.pool)
            .await
            .map_err(|err| Status::internal(format!("writing setting `{key}`: {err}")))?;

            // Reload so the value is in force now. Each map's plugin set is rebuilt, which re-reads the
            // settings store — without this the edit would sit in the database until a restart.
            let maps_reloaded =
                i32::try_from(self.world.reload_plugins().await).unwrap_or(i32::MAX);
            tracing::info!(
                name,
                key,
                value = %effective_value,
                reset,
                maps_reloaded,
                "plugin setting changed via admin"
            );
            Ok(Response::new(SetPluginSettingResponse {
                found: true,
                type_error: String::new(),
                effective_value,
                maps_reloaded,
            }))
        }
        #[cfg(not(feature = "plugins"))]
        {
            let _ = (&self.pool, request);
            Err(Status::unimplemented(
                "this world server was built without the `plugins` feature",
            ))
        }
    }
}

/// An installed plugin's registry id by name, or `None` when it is not installed.
#[cfg(feature = "plugins")]
async fn plugin_id_by_name(pool: &PgPool, name: &str) -> Result<Option<i32>, Status> {
    sqlx::query_scalar("SELECT id FROM plugins.plugin WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(|err| Status::internal(format!("looking up plugin `{name}`: {err}")))
}

/// One plugin's settings for the admin listing, in key order.
///
/// Runtime `sqlx::query` with by-name `try_get`, not the checked macro: `plugins.plugin_setting` is new
/// in migration 0006 and the committed offline `.sqlx` cache cannot be regenerated here (see the
/// `sqlx-prepare` recipe's warning). Covered by `decodes_against_the_live_schema` instead, which is
/// what `just check-db` runs.
#[cfg(feature = "plugins")]
async fn read_plugin_settings(
    pool: &PgPool,
    plugin_id: i32,
) -> Result<Vec<PluginSetting>, sqlx::Error> {
    use sqlx::Row as _;
    let rows = sqlx::query(
        "SELECT key, value_kind, declared_value, declared_doc, value
         FROM plugins.plugin_setting WHERE plugin_id = $1 ORDER BY key",
    )
    .bind(plugin_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let value: Option<String> = row.try_get("value")?;
            Ok(PluginSetting {
                key: row.try_get("key")?,
                value_kind: row.try_get("value_kind")?,
                declared_value: row.try_get("declared_value")?,
                doc: row.try_get("declared_doc")?,
                // `overridden` carries the distinction the value alone cannot: an override that happens
                // to equal the default is still an override, and only it survives a re-install that
                // changes the default.
                overridden: value.is_some(),
                value: value.unwrap_or_default(),
            })
        })
        .collect()
}

/// A setting's declared `(value_kind, declared_value)`, or `None` if the plugin never declared `key`.
#[cfg(feature = "plugins")]
async fn read_declared_setting(
    pool: &PgPool,
    plugin_id: i32,
    key: &str,
) -> Result<Option<(String, String)>, sqlx::Error> {
    use sqlx::Row as _;
    let row = sqlx::query(
        "SELECT value_kind, declared_value FROM plugins.plugin_setting
         WHERE plugin_id = $1 AND key = $2",
    )
    .bind(plugin_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some((
            row.try_get("value_kind")?,
            row.try_get("declared_value")?,
        ))),
        None => Ok(None),
    }
}

/// Merges the plugins available on disk (the `<name>.wasm` files in the configured dir, read for
/// their `metadata()`) with the installed registry rows, into one list keyed by install name.
#[cfg(feature = "plugins")]
async fn gather_plugins(pool: &PgPool, config: &ServerConfig) -> anyhow::Result<Vec<PluginInfo>> {
    use std::collections::BTreeMap;

    // Installed: the registry rows.
    let mut by_name: BTreeMap<String, PluginInfo> = BTreeMap::new();
    let installed = sqlx::query!(
        "SELECT name, version, enabled, capabilities FROM plugins.plugin ORDER BY name"
    )
    .fetch_all(pool)
    .await?;
    for row in installed {
        by_name.insert(
            row.name.clone(),
            PluginInfo {
                name: row.name,
                available: false,
                installed: true,
                enabled: row.enabled,
                version: row.version,
                description: String::new(),
                capabilities: row.capabilities,
            },
        );
    }

    // Available: the components on disk, each read for its metadata (instantiated, not installed).
    let host = wasm_host::PluginHost::new()
        .map_err(|err| anyhow::anyhow!("initializing the plugin host: {err}"))?;
    if let Ok(entries) = std::fs::read_dir(&config.plugins.dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("wasm") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let (version, description) = match host.read_metadata(&path) {
                Ok(meta) => (meta.version, meta.description),
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "could not read plugin metadata");
                    (String::new(), String::new())
                }
            };
            let info = by_name
                .entry(stem.to_owned())
                .or_insert_with(|| PluginInfo {
                    name: stem.to_owned(),
                    available: false,
                    installed: false,
                    enabled: false,
                    version: String::new(),
                    description: String::new(),
                    capabilities: Vec::new(),
                });
            info.available = true;
            info.description = description;
            // On-disk metadata wins over the registered version, because the component on disk is
            // what a map actually loads — `discover_enabled` reads only id and name from the registry
            // and takes the code from the file. The registered version is a label from the last
            // install, so it goes stale the moment a rebuilt `.wasm` is dropped in, and it is empty
            // outright for anything registered before install started reading metadata.
            if !version.is_empty() {
                info.version = version;
            }
        }
    }

    Ok(by_name.into_values().collect())
}

/// Serves the world-server gRPC admin endpoint on `bind` until `until` resolves. `shutdown` is the
/// signal the `Shutdown` op flips to bring the whole server down.
///
/// # Errors
/// Returns an error if `bind` is not a valid `host:port` or the server fails to start.
///
/// When the server is built with the `inspect` feature and `inspect_enabled` is set, the read-only
/// [`WorldInspectService`](admin_proto::v1::world_inspect_service_server::WorldInspectService) is
/// registered as a second service on the same endpoint; otherwise no inspection surface is exposed.
#[expect(clippy::too_many_arguments)]
pub async fn serve(
    bind: &str,
    world: WorldHandle,
    shutdown: watch::Sender<bool>,
    progress: watch::Sender<shutdown::ShutdownProgress>,
    pool: PgPool,
    config: Arc<ServerConfig>,
    inspect_enabled: bool,
    until: impl Future<Output = ()> + Send,
) -> Result<()> {
    let addr: SocketAddr = bind
        .parse()
        .with_context(|| format!("parsing gRPC admin bind address {bind}"))?;
    if !addr.ip().is_loopback() {
        tracing::warn!(
            %addr,
            "world gRPC admin endpoint bound to a non-loopback address with no authentication \
             — anyone who can reach it can administer the server"
        );
    }
    tracing::info!(%addr, "world gRPC admin endpoint listening");
    // The admin control-plane service is always present; the inspection service is registered as a
    // second service only when compiled in and enabled at runtime.
    let router = Server::builder().add_service(WorldAdminServiceServer::new(WorldAdminServer {
        world: world.clone(),
        shutdown,
        pool,
        config,
        shutdown_countdown: Mutex::new(None),
        progress,
    }));
    #[cfg(feature = "inspect")]
    let router = if inspect_enabled {
        tracing::info!("read-only world inspection service registered on the gRPC admin endpoint");
        router.add_service(WorldInspectServiceServer::new(WorldInspectServer::new(
            world,
        )))
    } else {
        tracing::info!("world inspection service disabled by [inspect].enabled = false");
        router
    };
    #[cfg(not(feature = "inspect"))]
    let _ = (inspect_enabled, world);
    router
        .serve_with_shutdown(addr, until)
        .await
        .context("serving world gRPC admin endpoint")
}

/// The read-only world-inspection gRPC service: live maps, the entities on them, and the
/// server-side player-bot "brains", projected over the [`WorldHandle`]. Registered alongside
/// [`WorldAdminServer`] only when the server is built with the `inspect` feature and
/// `[inspect].enabled` is set. Like the admin service it is loopback-only and unauthenticated; it
/// only *observes* (no mutation). Each handler maps a `world-core` inspection DTO onto its generated
/// proto twin one-for-one. The bot-brain RPCs (`ListBots` / `InspectBotBrain` / `WatchBotBrain`) and
/// their projections exist only with the `bot-debug` feature; without it they answer
/// [`admin_proto::bot_debug_unavailable`].
#[cfg(feature = "inspect")]
mod inspect {
    use std::pin::Pin;

    use admin_proto::v1 as pb;
    use admin_proto::v1::world_inspect_service_server::WorldInspectService;
    use tokio_stream::Stream;
    #[cfg(feature = "bot-debug")]
    use tokio_stream::StreamExt;
    #[cfg(feature = "bot-debug")]
    use tokio_stream::wrappers::ReceiverStream;
    use tonic::{Request, Response, Status};
    use world_core::inspect as dto;
    use world_core::world::WorldHandle;

    /// The inspection service handle: the routes fan out to the [`WorldHandle`] (and through it to
    /// the per-map tasks). Holds nothing but the handle — every read is a fresh map-task round-trip.
    pub(crate) struct WorldInspectServer {
        world: WorldHandle,
    }

    impl WorldInspectServer {
        /// Builds the service over `world`.
        pub(crate) fn new(world: WorldHandle) -> Self {
            Self { world }
        }
    }

    #[cfg(feature = "bot-debug")]
    /// Lowers a proto `sections` bitmask (`u32` on the wire) onto the [`dto::BotSections`] bitset,
    /// discarding bits outside the 9-flag space. Used by the unary inspect route.
    fn sections_from_bits(bits: u32) -> dto::BotSections {
        // The flag space is nine bits, so anything above `u16` is unknown and dropped anyway; the
        // mask keeps the `try_from` infallible without an `as` cast.
        let low = u16::try_from(bits & u32::from(u16::MAX)).unwrap_or(0);
        dto::BotSections::from_bits_truncate(low)
    }

    fn map_summary(s: dto::MapSummary) -> pb::MapSummary {
        pb::MapSummary {
            map_id: s.map_id,
            instance_id: s.instance_id,
            is_overworld: s.is_overworld,
            name: s.name,
            player_count: s.player_count,
            creature_count: s.creature_count,
            bot_count: s.bot_count,
        }
    }

    fn map_detail(d: &dto::MapDetail) -> pb::MapDetail {
        pb::MapDetail {
            map_id: d.map_id,
            instance_id: d.instance_id,
            player_count: d.player_count,
            creature_count: d.creature_count,
            gameobject_count: d.gameobject_count,
            dynobject_count: d.dynobject_count,
            corpse_count: d.corpse_count,
            bot_count: d.bot_count,
            tick_p50_ms: d.tick_p50_ms,
            tick_p99_ms: d.tick_p99_ms,
            tick_max_ms: d.tick_max_ms,
            queue_depth: d.queue_depth,
            dormant_creatures: d.dormant_creatures,
            dormant_objects: d.dormant_objects,
            creature_variants: d.creature_variants,
            gameobject_variants: d.gameobject_variants,
            loot_entries: d.loot_entries,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn bot_summary(s: dto::BotSummary) -> pb::BotSummary {
        pb::BotSummary {
            handle: s.handle,
            name: s.name,
            map_id: s.map_id,
            instance_id: s.instance_id,
            class: u32::from(s.class),
            role: u32::from(s.role),
            active_fsm: s.active_fsm,
            why: s.why,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn vitals(v: dto::Vitals) -> pb::Vitals {
        pb::Vitals {
            health: v.health,
            max_health: v.max_health,
            power: v.power,
            max_power: v.max_power,
            power_type: u32::from(v.power_type),
            level: u32::from(v.level),
            alive: v.alive,
            in_combat: v.in_combat,
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn desire_score(d: dto::DesireScore) -> pb::DesireScore {
        pb::DesireScore {
            desire: d.desire,
            score: d.score,
            chosen: d.chosen,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn bdi(b: dto::BdiView) -> pb::BdiView {
        pb::BdiView {
            active_desire: b.active_desire,
            intention: b.intention,
            intention_changed: b.intention_changed,
            forced: b.forced,
            urgency: b.urgency,
            last_eval_ms: b.last_eval_ms,
            candidates: b.candidates.into_iter().map(desire_score).collect(),
        }
    }

    #[cfg(feature = "bot-debug")]
    fn goap(g: dto::GoapView) -> pb::GoapView {
        pb::GoapView {
            current_action: g.current_action,
            plan_step: u32::from(g.plan_step),
            plan_len: u32::from(g.plan_len),
            goal: g.goal,
            strategy_flags: g.strategy_flags,
            steps: g.steps,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn node_score(n: dto::NodeScore) -> pb::NodeScore {
        pb::NodeScore {
            node: n.node,
            score: n.score,
            chosen: n.chosen,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn bt_trace(t: dto::BtTraceView) -> pb::BtTraceView {
        pb::BtTraceView {
            active_leaf: t.active_leaf,
            path: t.path,
            lines: t.lines,
            utility_scores: t.utility_scores.into_iter().map(node_score).collect(),
            decisions: t.decisions.into_iter().map(decision_node).collect(),
            decisions_truncated: t.decisions_truncated,
            traced_at_ms: t.traced_at_ms,
            arbiter: t.arbiter.into_iter().map(arbiter_entry).collect(),
        }
    }

    #[cfg(feature = "bot-debug")]
    fn decision_node(n: dto::DecisionNodeView) -> pb::DecisionNode {
        let result = match n.result {
            dto::DecisionResult::Success => pb::DecisionResult::Success,
            dto::DecisionResult::Failure => pb::DecisionResult::Failure,
            dto::DecisionResult::Running => pb::DecisionResult::Running,
        };
        pb::DecisionNode {
            depth: u32::from(n.depth),
            label: n.label,
            result: result as i32,
            reason: n.reason,
            on_path: n.on_path,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn arbiter_entry(entry: dto::ArbiterEntryView) -> pb::ArbiterEntry {
        pb::ArbiterEntry {
            class: entry.class,
            goal: entry.goal,
            source: entry.source,
            outcome: entry.outcome,
            detail: entry.detail,
            won: entry.won,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn encounter(view: &dto::EncounterView) -> pb::EncounterView {
        pb::EncounterView {
            boss_entry: view.boss_entry,
            phase_id: view.phase_id,
            active: view.active,
            done: view.done,
            safe_zone_hint: u32::from(view.safe_zone_hint),
        }
    }

    #[cfg(feature = "bot-debug")]
    fn group(g: &dto::GroupView) -> pb::GroupView {
        pb::GroupView {
            group_key: g.group_key,
            member_count: u32::from(g.member_count),
            main_tank: g.main_tank,
            off_tank: g.off_tank,
            active_tank: g.active_tank,
            main_assist_target: g.main_assist_target,
            encounter_active: g.encounter_active,
            master: g.master,
            assigned_role: u32::from(g.assigned_role),
        }
    }

    fn threat_entry(t: dto::ThreatEntry) -> pb::ThreatEntry {
        pb::ThreatEntry {
            attacker: t.attacker,
            threat: t.threat,
        }
    }

    fn aura(a: dto::AuraView) -> pb::AuraView {
        pb::AuraView {
            spell_id: a.spell_id,
            duration_ms: a.duration_ms,
            stacks: u32::from(a.stacks),
            caster: a.caster,
            is_harmful: a.is_harmful,
            is_passive: a.is_passive,
        }
    }

    fn entity(view: dto::EntityView) -> pb::EntityView {
        pb::EntityView {
            guid: view.guid,
            name: view.name,
            kind: u32::from(view.kind),
            class: u32::from(view.class),
            level: u32::from(view.level),
            health: view.health,
            max_health: view.max_health,
            power: view.power,
            max_power: view.max_power,
            power_type: u32::from(view.power_type),
            alive: view.alive,
            in_combat: view.in_combat,
            x: view.x,
            y: view.y,
            z: view.z,
            orientation: view.orientation,
            map_id: view.map_id,
            target: view.target,
            cast_spell_id: view.cast_spell_id,
            cast_progress: view.cast_progress,
            channeling: view.channeling,
            auras: view.auras.into_iter().map(aura).collect(),
            threat: view.threat.into_iter().map(threat_entry).collect(),
        }
    }

    fn nearby_entity(n: dto::NearbyEntity) -> pb::NearbyEntity {
        pb::NearbyEntity {
            guid: n.guid,
            name: n.name,
            kind: u32::from(n.kind),
            distance: n.distance,
            health_pct: u32::from(n.health_pct),
            alive: n.alive,
            hostile: n.hostile,
        }
    }

    #[cfg(feature = "bot-debug")]
    fn brain_snapshot(s: dto::BotBrainSnapshot) -> pb::BotBrainSnapshot {
        pb::BotBrainSnapshot {
            handle: s.handle,
            name: s.name,
            class: u32::from(s.class),
            role: u32::from(s.role),
            active_fsm: s.active_fsm,
            world_sub: s.world_sub,
            purpose: s.purpose,
            current_target: s.current_target,
            active_leaf: s.active_leaf,
            why: s.why,
            vitals: Some(vitals(s.vitals)),
            bdi: s.bdi.map(bdi),
            goap: s.goap.map(goap),
            blackboard: s.blackboard.map(|entries| pb::Blackboard {
                entries: entries
                    .into_iter()
                    .map(|(key, value)| pb::BlackboardEntry { key, value })
                    .collect(),
            }),
            bt_trace: s.bt_trace.map(bt_trace),
            threat: s.threat.map(|entries| pb::ThreatTable {
                entries: entries.into_iter().map(threat_entry).collect(),
            }),
            encounter: s.encounter.as_ref().map(encounter),
            group: s.group.as_ref().map(group),
            spatial: s.spatial.map(spatial::view),
        }
    }

    #[tonic::async_trait]
    impl WorldInspectService for WorldInspectServer {
        async fn list_maps(
            &self,
            _request: Request<pb::ListMapsRequest>,
        ) -> Result<Response<pb::ListMapsResponse>, Status> {
            let maps = self
                .world
                .list_maps()
                .await
                .into_iter()
                .map(map_summary)
                .collect();
            Ok(Response::new(pb::ListMapsResponse { maps }))
        }

        async fn get_map_detail(
            &self,
            request: Request<pb::GetMapDetailRequest>,
        ) -> Result<Response<pb::MapDetail>, Status> {
            let req = request.into_inner();
            match self.world.get_map_detail(req.map_id, req.instance_id).await {
                Some(detail) => Ok(Response::new(map_detail(&detail))),
                None => Err(Status::not_found(format!(
                    "no live map {}/{}",
                    req.map_id, req.instance_id
                ))),
            }
        }

        async fn inspect_entity(
            &self,
            request: Request<pb::InspectEntityRequest>,
        ) -> Result<Response<pb::EntityView>, Status> {
            let guid = request.into_inner().guid;
            match self.world.inspect_entity(guid).await {
                Some(view) => Ok(Response::new(entity(view))),
                None => Err(Status::not_found(format!(
                    "no live map holds entity {guid:#018x}"
                ))),
            }
        }

        async fn entities_near(
            &self,
            request: Request<pb::EntitiesNearRequest>,
        ) -> Result<Response<pb::EntitiesNearResponse>, Status> {
            let req = request.into_inner();
            match self.world.entities_near(req.guid, req.radius).await {
                Some(list) => {
                    let entities = list.into_iter().map(nearby_entity).collect();
                    Ok(Response::new(pb::EntitiesNearResponse { entities }))
                }
                None => Err(Status::not_found(format!(
                    "no live map holds unit {:#018x}",
                    req.guid
                ))),
            }
        }

        #[cfg(not(feature = "bot-debug"))]
        async fn list_bots(
            &self,
            _request: Request<pb::ListBotsRequest>,
        ) -> Result<Response<pb::ListBotsResponse>, Status> {
            Err(admin_proto::bot_debug_unavailable())
        }

        #[cfg(not(feature = "bot-debug"))]
        async fn inspect_bot_brain(
            &self,
            _request: Request<pb::InspectBotBrainRequest>,
        ) -> Result<Response<pb::BotBrainSnapshot>, Status> {
            Err(admin_proto::bot_debug_unavailable())
        }

        #[cfg(not(feature = "bot-debug"))]
        async fn watch_bot_brain(
            &self,
            _request: Request<pb::WatchBotBrainRequest>,
        ) -> Result<Response<Self::WatchBotBrainStream>, Status> {
            Err(admin_proto::bot_debug_unavailable())
        }

        #[cfg(feature = "bot-debug")]
        async fn list_bots(
            &self,
            _request: Request<pb::ListBotsRequest>,
        ) -> Result<Response<pb::ListBotsResponse>, Status> {
            let bots = self
                .world
                .list_bots()
                .await
                .into_iter()
                .map(bot_summary)
                .collect();
            Ok(Response::new(pb::ListBotsResponse { bots }))
        }

        #[cfg(feature = "bot-debug")]
        async fn inspect_bot_brain(
            &self,
            request: Request<pb::InspectBotBrainRequest>,
        ) -> Result<Response<pb::BotBrainSnapshot>, Status> {
            let req = request.into_inner();
            let sections = sections_from_bits(req.sections);
            match self.world.inspect_bot(req.guid, sections).await {
                Some(snapshot) => Ok(Response::new(brain_snapshot(snapshot))),
                None => Err(Status::not_found(format!(
                    "no live map owns bot {:#018x}",
                    req.guid
                ))),
            }
        }

        type WatchBotBrainStream =
            Pin<Box<dyn Stream<Item = Result<pb::BotBrainSnapshot, Status>> + Send>>;

        #[cfg(feature = "bot-debug")]
        async fn watch_bot_brain(
            &self,
            request: Request<pb::WatchBotBrainRequest>,
        ) -> Result<Response<Self::WatchBotBrainStream>, Status> {
            let req = request.into_inner();
            // A zero mask means "the cheap streaming default" rather than "nothing": a watcher that
            // does not pick sections still gets the core tier each tick.
            let sections = if req.sections == 0 {
                dto::BotSections::CORE
            } else {
                sections_from_bits(req.sections)
            };
            // `watch_bot` is fire-and-forget: the receiver closes immediately if no live map owns the
            // bot, which the client observes as an empty (end-of-stream) response.
            let rx = self.world.watch_bot(req.guid, sections);
            let stream = ReceiverStream::new(rx).map(|snapshot| Ok(brain_snapshot(snapshot)));
            Ok(Response::new(Box::pin(stream)))
        }
    }

    /// The spatial overlay section's DTO → proto lowering (design D32). Kept in its own module so
    /// the core snapshot mapping above stays a one-liner per section.
    #[cfg(feature = "bot-debug")]
    mod spatial {
        use admin_proto::v1 as pb;
        use world_core::inspect as dto;

        const fn point(p: dto::Point3) -> pb::SpatialPoint {
            pb::SpatialPoint {
                x: p.x,
                y: p.y,
                z: p.z,
            }
        }

        const fn unit(u: dto::SpatialUnit) -> pb::SpatialUnit {
            pb::SpatialUnit {
                guid: u.guid,
                pos: Some(point(u.pos)),
            }
        }

        pub(super) fn view(v: dto::SpatialView) -> pb::SpatialView {
            pb::SpatialView {
                captured: v.captured,
                map_id: v.map_id,
                position: Some(point(v.position)),
                orientation: v.orientation,
                target: v.target.map(unit),
                master: v.master.map(unit),
                focus: v.focus.map(unit),
                pull: v.pull.map(|pull| pb::SpatialPull {
                    target: Some(unit(pull.target)),
                    return_pos: pull.return_pos.map(point),
                    return_after: pull.return_after,
                    phase: pull.phase,
                }),
                move_goal: v.move_goal.map(|goal| pb::SpatialMoveGoal {
                    class: goal.class,
                    kind: goal.kind,
                    point: goal.point.map(point),
                    target: goal.target,
                    dist: goal.dist,
                    angle: goal.angle,
                    map: goal.map,
                }),
                path: v.path.into_iter().map(point).collect(),
                travel: v.travel.map(|travel| pb::SpatialTravel {
                    dest_map: travel.dest_map,
                    dest: Some(point(travel.dest)),
                    waypoints: travel.waypoints.into_iter().map(point).collect(),
                    leg: travel.leg,
                }),
                leash: v.leash.map(|leash| pb::SpatialLeash {
                    center: Some(point(leash.center)),
                    radius: leash.radius,
                    return_radius: leash.return_radius,
                    returning: leash.returning,
                }),
                formation_slot: v.formation_slot.map(point),
                flee_dest: v.flee_dest.map(point),
                hold_spot: v.hold_spot.map(point),
                hostiles: v
                    .hostiles
                    .into_iter()
                    .map(|h| pb::SpatialHostile {
                        guid: h.guid,
                        pos: Some(point(h.pos)),
                        threat: h.threat,
                        targets_me: h.targets_me,
                        in_combat: h.in_combat,
                    })
                    .collect(),
            }
        }

        #[cfg(test)]
        mod tests {
            use admin_proto::v1 as pb;
            use world_core::inspect as dto;

            #[test]
            fn every_spatial_field_reaches_the_wire() {
                let p = |x: f32| dto::Point3 { x, y: 0.0, z: 0.0 };
                let unit = |guid: u64| dto::SpatialUnit { guid, pos: p(-1.0) };
                let view = dto::SpatialView {
                    captured: true,
                    map_id: 1,
                    position: p(1.0),
                    orientation: 0.25,
                    target: Some(unit(2)),
                    master: Some(unit(3)),
                    focus: Some(unit(4)),
                    pull: Some(dto::SpatialPull {
                        target: unit(5),
                        return_pos: Some(p(6.0)),
                        return_after: true,
                        phase: "Pulled".into(),
                    }),
                    move_goal: Some(dto::SpatialMoveGoal {
                        class: "Follow".into(),
                        kind: "Follow".into(),
                        point: Some(p(7.0)),
                        target: 3,
                        dist: 2.0,
                        angle: 0.5,
                        map: 0,
                    }),
                    path: vec![p(8.0), p(9.0)],
                    travel: Some(dto::SpatialTravel {
                        dest_map: 1,
                        dest: p(10.0),
                        waypoints: vec![p(11.0)],
                        leg: 0,
                    }),
                    leash: Some(dto::SpatialLeash {
                        center: p(3.0),
                        radius: 40.0,
                        return_radius: 20.0,
                        returning: true,
                    }),
                    formation_slot: Some(p(12.0)),
                    flee_dest: Some(p(13.0)),
                    hold_spot: Some(p(14.0)),
                    hostiles: vec![dto::SpatialHostile {
                        guid: 15,
                        pos: p(15.0),
                        threat: 9.0,
                        targets_me: true,
                        in_combat: true,
                    }],
                };
                let wire = super::view(view);
                let x = |p: Option<pb::SpatialPoint>| p.map(|p| p.x);
                assert!(wire.captured);
                assert_eq!(wire.map_id, 1);
                assert_eq!(x(wire.position), Some(1.0));
                assert_eq!(wire.target.map(|u| u.guid), Some(2));
                assert_eq!(wire.master.map(|u| u.guid), Some(3));
                assert_eq!(wire.focus.map(|u| u.guid), Some(4));
                let pull = wire.pull.expect("pull");
                assert_eq!(pull.target.map(|u| u.guid), Some(5));
                assert_eq!(x(pull.return_pos), Some(6.0));
                let goal = wire.move_goal.expect("goal");
                assert_eq!((goal.class.as_str(), goal.target), ("Follow", 3));
                assert_eq!(x(goal.point), Some(7.0));
                assert_eq!(wire.path.len(), 2);
                assert_eq!(x(wire.travel.expect("travel").dest), Some(10.0));
                assert!(wire.leash.expect("leash").returning);
                assert_eq!(x(wire.formation_slot), Some(12.0));
                assert_eq!(x(wire.flee_dest), Some(13.0));
                assert_eq!(x(wire.hold_spot), Some(14.0));
                assert!(wire.hostiles.first().is_some_and(|h| h.targets_me));
            }
        }
    }

    #[cfg(all(test, feature = "bot-debug"))]
    mod tests {
        #![expect(
            clippy::indexing_slicing,
            reason = "assertions index lists of a known length"
        )]
        use super::{bot_summary, brain_snapshot, dto, pb};

        /// The decision trace, the arbiter log and the "why" line reach the wire intact.
        #[test]
        fn the_decision_trace_arbiter_log_and_why_line_are_carried() {
            let snapshot = dto::BotBrainSnapshot {
                handle: 7,
                name: "Bot".into(),
                class: 1,
                role: 4,
                active_fsm: "World".into(),
                world_sub: "Follow".into(),
                purpose: String::new(),
                current_target: 0,
                active_leaf: "walk".into(),
                why: "Following Mira (12y)".into(),
                vitals: dto::Vitals {
                    health: 1,
                    max_health: 1,
                    power: 0,
                    max_power: 0,
                    power_type: 1,
                    level: 1,
                    alive: true,
                    in_combat: false,
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                bdi: None,
                goap: None,
                blackboard: None,
                bt_trace: Some(dto::BtTraceView {
                    active_leaf: "walk".into(),
                    path: String::new(),
                    lines: Vec::new(),
                    utility_scores: Vec::new(),
                    decisions: vec![dto::DecisionNodeView {
                        depth: 1,
                        label: "Loot".into(),
                        result: dto::DecisionResult::Failure,
                        reason: "no corpse in 15y".into(),
                        on_path: false,
                    }],
                    decisions_truncated: false,
                    traced_at_ms: 99,
                    arbiter: vec![dto::ArbiterEntryView {
                        class: "Idle".into(),
                        goal: "to (10, 0)".into(),
                        source: "walk".into(),
                        outcome: "outranked".into(),
                        detail: "by Follow".into(),
                        won: false,
                    }],
                }),
                threat: None,
                encounter: None,
                group: None,
                spatial: None,
            };
            let wire = brain_snapshot(snapshot);
            assert_eq!(wire.why, "Following Mira (12y)");
            let trace = wire.bt_trace.expect("trace");
            assert_eq!(trace.traced_at_ms, 99);
            assert_eq!(trace.decisions[0].result(), pb::DecisionResult::Failure);
            assert_eq!(trace.decisions[0].reason, "no corpse in 15y");
            assert_eq!(trace.arbiter[0].detail, "by Follow");

            let row = bot_summary(dto::BotSummary {
                handle: 7,
                name: "Bot".into(),
                map_id: 0,
                instance_id: 0,
                class: 1,
                role: 4,
                active_fsm: "World".into(),
                why: "Dead — waiting to release or be resurrected".into(),
            });
            assert_eq!(row.why, "Dead — waiting to release or be resurrected");
        }
    }
}

#[cfg(test)]
mod shutdown_event_tests {
    use super::*;

    /// The resting state is not a step in any shutdown, so it must not reach a client — a client that
    /// received it would print a phantom event before anything had been scheduled.
    #[test]
    fn the_idle_resting_state_is_not_an_event() {
        // Arrange / Act / Assert
        assert!(shutdown_event(&shutdown::ShutdownProgress::default()).is_none());
    }

    /// A countdown notice carries what the players were told, so the operator's log and the game
    /// client agree on the remaining time.
    #[test]
    fn a_countdown_notice_carries_the_players_wording() {
        // Arrange
        let progress = shutdown::ShutdownProgress {
            phase: shutdown::ShutdownPhase::Countdown,
            remaining_secs: 90,
            restart: true,
            message: shutdown::secs_to_time_string(90),
            ..shutdown::ShutdownProgress::default()
        };

        // Act
        let event = shutdown_event(&progress).expect("a countdown is an event");

        // Assert
        assert_eq!(event.phase(), ShutdownPhase::Countdown);
        assert_eq!(event.remaining_secs, 90);
        assert_eq!(event.message, "1 Minute(s) 30 Second(s).");
        assert!(event.restart);
    }

    /// The completion is the event a waiting client blocks on, and its counts are the operator's
    /// only evidence that players were actually persisted.
    #[test]
    fn the_completion_carries_the_drain_counts() {
        // Arrange
        let progress = shutdown::ShutdownProgress {
            phase: shutdown::ShutdownPhase::Complete,
            maps_drained: 3,
            players_saved: 412,
            ..shutdown::ShutdownProgress::default()
        };

        // Act
        let event = shutdown_event(&progress).expect("a completion is an event");

        // Assert
        assert_eq!(event.phase(), ShutdownPhase::Complete);
        assert_eq!(event.maps_drained, 3);
        assert_eq!(event.players_saved, 412);
    }

    /// Every non-resting phase maps onto its own wire phase. A collision would tell a waiting client
    /// the wrong story — a cancellation read as a completion would let a deploy proceed against a
    /// server that is still running.
    #[test]
    fn every_phase_maps_onto_a_distinct_wire_phase() {
        // Arrange
        let phases = [
            (shutdown::ShutdownPhase::Scheduled, ShutdownPhase::Scheduled),
            (shutdown::ShutdownPhase::Countdown, ShutdownPhase::Countdown),
            (shutdown::ShutdownPhase::Draining, ShutdownPhase::Draining),
            (shutdown::ShutdownPhase::Complete, ShutdownPhase::Complete),
            (shutdown::ShutdownPhase::Cancelled, ShutdownPhase::Cancelled),
        ];

        // Act / Assert
        for (phase, expected) in phases {
            let progress = shutdown::ShutdownProgress {
                phase,
                ..shutdown::ShutdownProgress::default()
            };
            let event = shutdown_event(&progress).expect("a live phase is an event");
            assert_eq!(event.phase(), expected, "{phase:?}");
        }
    }
}

#[cfg(all(test, feature = "plugins"))]
mod tests {
    use super::*;

    /// The two settings queries decode against the real `plugins.plugin_setting` schema.
    ///
    /// Both are runtime `sqlx::query` with by-name `try_get` rather than the checked macros — the table
    /// is new in migration 0006 and the committed offline `.sqlx` cache cannot be regenerated in this
    /// workspace (see the `sqlx-prepare` recipe's warning). That means no offline gate type-checks
    /// them: a column renamed, retyped, or made nullable would compile fine and only fail when an
    /// operator ran `plugins config list`. This is the gate that catches it.
    ///
    /// Named to be collected by `just check-db`. Writes only to its own throwaway plugin row.
    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn the_plugin_setting_queries_decode_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "plugins".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Arrange: a throwaway plugin with one setting of each declared kind, so every `value_kind` the
        // listing can meet is exercised — including the nullable `value` in both states.
        let plugin_id: i32 = sqlx::query_scalar(
            "INSERT INTO plugins.plugin (name, version) VALUES ($1, '0.0.0') RETURNING id",
        )
        .bind(format!("admin-decode-itest-{}", std::process::id()))
        .fetch_one(&pool)
        .await?;
        for (key, kind, declared, override_) in [
            ("a.flag", "bool", "true", None),
            ("b.number", "int", "3", Some("6")),
            ("c.text", "string", "hello", None),
            ("d.list", "string-list", "one,two", Some("three")),
        ] {
            sqlx::query(
                "INSERT INTO plugins.plugin_setting
                     (plugin_id, key, value_kind, declared_value, declared_doc, value)
                 VALUES ($1, $2, $3, $4, 'what it does', $5)",
            )
            .bind(plugin_id)
            .bind(key)
            .bind(kind)
            .bind(declared)
            .bind(override_)
            .execute(&pool)
            .await?;
        }

        // Act
        let listed = read_plugin_settings(&pool, plugin_id).await?;
        let declared = read_declared_setting(&pool, plugin_id, "b.number").await?;
        let absent = read_declared_setting(&pool, plugin_id, "never.declared").await?;

        // Assert: every row decoded, in key order, with `overridden` reflecting the nullable column.
        assert_eq!(listed.len(), 4, "every kind decoded");
        let keys: Vec<&str> = listed.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            keys,
            ["a.flag", "b.number", "c.text", "d.list"],
            "key order"
        );
        // `.get` rather than indexing: the repo bans indexing that can panic, and a length assertion
        // above does not teach clippy that.
        let flag = listed.first().expect("a.flag decoded");
        let number = listed.get(1).expect("b.number decoded");
        let text = listed.get(2).expect("c.text decoded");
        assert!(!flag.overridden, "a NULL value is not an override");
        assert!(number.overridden, "a set value is an override");
        assert_eq!(number.value, "6");
        assert_eq!(number.declared_value, "3", "the default is kept alongside");
        assert_eq!(text.doc, "what it does");
        assert_eq!(
            declared,
            Some(("int".to_owned(), "3".to_owned())),
            "the declared type and default are what a `set` validates against",
        );
        assert_eq!(absent, None, "an undeclared key cannot be set");

        // Cleanup: the plugin row cascades its settings away.
        sqlx::query("DELETE FROM plugins.plugin WHERE id = $1")
            .bind(plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }
}
