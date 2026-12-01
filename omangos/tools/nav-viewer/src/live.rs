//! `--live`: poll a running world server's read-only `WorldInspectService` (loopback `:50052`) for
//! bots and their spatial section, for the 3D overlay (design D32). Own tooling, not a port.
//!
//! The gRPC work runs on a Tokio runtime ([`run`]); the UI thread owns [`LiveState`], pushes
//! [`Command`]s and drains [`Event`]s each frame — it never blocks or awaits. The poll is a plain
//! unary `InspectBotBrain` per watched bot at a modest rate; each spatial request renews the bot's
//! capture lease server-side, so polling is what keeps the data flowing.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use admin_proto::v1 as pb;
use admin_proto::v1::world_inspect_service_client::WorldInspectServiceClient;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tonic::transport::Channel;

/// The sections each poll asks for: the core tier plus the spatial overlay view.
pub const POLL_SECTIONS: u32 =
    pb::BotSection::Fsm as u32 | pb::BotSection::Vitals as u32 | pb::BotSection::Spatial as u32;
/// At most this many bots are polled per round (the "all bots on this map" toggle is capped).
pub const MAX_WATCHED: usize = 64;
/// The bot directory and map list are refreshed every this many poll rounds.
const DIRECTORY_EVERY: u32 = 6;

/// A request from the UI thread to the poller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Poll exactly these bots from now on.
    Watch(Vec<u64>),
}

/// A result pushed from the poller to the UI thread.
#[derive(Debug)]
pub enum Event {
    /// The bot directory.
    Bots(Vec<pb::BotSummary>),
    /// The live maps (for map id → nav folder resolution).
    Maps(Vec<pb::MapSummary>),
    /// One poll round's snapshots for the watched bots.
    Snapshots(Vec<pb::BotBrainSnapshot>),
    /// A status / error line.
    Status(String),
}

/// The status line a failed bot RPC (`what`: `"ListBots"`, `"inspect"`) reports. A server built
/// without the `bot-debug` feature has no bot brains to overlay at all, and says so plainly rather
/// than as an error.
fn failure_line(what: &str, status: &tonic::Status) -> String {
    if admin_proto::is_bot_debug_unavailable(status) {
        "server built without bot-debug — no live bot overlay (rebuild the world server with \
         `--features bot-debug`)"
            .to_owned()
    } else {
        format!("{what} failed: {}", status.message())
    }
}

/// Normalises a `--live` address into a tonic endpoint URI (`127.0.0.1:50052` → `http://…`).
#[must_use]
pub fn endpoint_uri(addr: &str) -> String {
    if addr.contains("://") {
        addr.to_string()
    } else {
        format!("http://{addr}")
    }
}

/// Runs the poller until the command channel closes (the UI is gone).
pub async fn run(
    endpoint: String,
    poll: Duration,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    ctx: egui::Context,
) {
    let send = |event: Event| {
        if events.send(event).is_ok() {
            ctx.request_repaint();
        }
    };
    let channel = match Channel::from_shared(endpoint.clone()) {
        Ok(endpoint) => endpoint.connect_lazy(),
        Err(err) => {
            send(Event::Status(format!("invalid endpoint {endpoint}: {err}")));
            return;
        }
    };
    let mut client = WorldInspectServiceClient::new(channel);
    let mut watched: Vec<u64> = Vec::new();
    let mut ticker = tokio::time::interval(poll);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut round: u32 = 0;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Watch(guids)) => watched = guids,
                None => return,
            },
            _ = ticker.tick() => {
                if round.is_multiple_of(DIRECTORY_EVERY) {
                    match client.list_bots(pb::ListBotsRequest {}).await {
                        Ok(resp) => send(Event::Bots(resp.into_inner().bots)),
                        Err(status) => {
                            tracing::warn!(%status, "ListBots failed");
                            send(Event::Status(failure_line("ListBots", &status)));
                        }
                    }
                    if let Ok(resp) = client.list_maps(pb::ListMapsRequest {}).await {
                        send(Event::Maps(resp.into_inner().maps));
                    }
                }
                round = round.wrapping_add(1);
                if watched.is_empty() {
                    continue;
                }
                let mut snapshots = Vec::with_capacity(watched.len());
                for &guid in &watched {
                    let request = pb::InspectBotBrainRequest { guid, sections: POLL_SECTIONS };
                    match client.inspect_bot_brain(request).await {
                        Ok(resp) => snapshots.push(resp.into_inner()),
                        // A bot that just logged out / changed map task: skip it this round.
                        Err(status) if status.code() == tonic::Code::NotFound => {}
                        Err(status) => {
                            tracing::warn!(%guid, %status, "InspectBotBrain failed");
                            send(Event::Status(failure_line("inspect", &status)));
                            break;
                        }
                    }
                }
                send(Event::Snapshots(snapshots));
            }
        }
    }
}

/// The UI-side live model: what the server told us and what the user picked. Pure data — the
/// app reads it to draw and asks it which bots to poll.
#[derive(Default)]
pub struct LiveState {
    /// The bot directory.
    pub bots: Vec<pb::BotSummary>,
    /// Live map id → internal name (lowercased).
    pub map_names: HashMap<u32, String>,
    /// The latest snapshot per bot.
    pub snapshots: HashMap<u64, pb::BotBrainSnapshot>,
    /// Bots picked for the overlay.
    pub picked: BTreeSet<u64>,
    /// Overlay every bot on the current map (capped at [`MAX_WATCHED`]).
    pub all_on_map: bool,
    /// The bot the camera follows.
    pub follow: Option<u64>,
    /// The map the viewer has loaded (`None` before the first follow).
    pub map_id: Option<u32>,
    /// The last status line.
    pub status: String,
    /// The bot-list name filter.
    pub filter: String,
    /// The watch set last sent to the poller.
    sent: Vec<u64>,
}

impl LiveState {
    /// Applies one poller event.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Bots(bots) => {
                // Forget picks of bots that are gone.
                let live: BTreeSet<u64> = bots.iter().map(|b| b.handle).collect();
                self.picked.retain(|g| live.contains(g));
                self.snapshots.retain(|g, _| live.contains(g));
                if self.follow.is_some_and(|g| !live.contains(&g)) {
                    self.follow = None;
                }
                self.status = format!("{} bot(s) online", bots.len());
                self.bots = bots;
            }
            Event::Maps(maps) => {
                self.map_names = maps.into_iter().map(|m| (m.map_id, m.name)).collect();
            }
            Event::Snapshots(snaps) => {
                for snap in snaps {
                    self.snapshots.insert(snap.handle, snap);
                }
            }
            Event::Status(line) => self.status = line,
        }
    }

    /// The bots to poll: the followed bot, the picked ones, and (with [`Self::all_on_map`]) every
    /// bot on the loaded map — deduplicated, followed first, capped at [`MAX_WATCHED`].
    #[must_use]
    pub fn watch_set(&self) -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        let mut push = |g: u64| {
            if !out.contains(&g) && out.len() < MAX_WATCHED {
                out.push(g);
            }
        };
        if let Some(g) = self.follow {
            push(g);
        }
        for &g in &self.picked {
            push(g);
        }
        if self.all_on_map
            && let Some(map) = self.map_id
        {
            for bot in self.bots.iter().filter(|b| b.map_id == map) {
                push(bot.handle);
            }
        }
        out
    }

    /// The watch set when it changed since the last call (so the app only sends real changes).
    pub fn take_watch_change(&mut self) -> Option<Vec<u64>> {
        let now = self.watch_set();
        (now != self.sent).then(|| {
            self.sent.clone_from(&now);
            now
        })
    }

    /// The snapshots to draw: those of watched bots on the loaded map.
    #[must_use]
    pub fn drawn(&self) -> Vec<&pb::BotBrainSnapshot> {
        let mut out: Vec<&pb::BotBrainSnapshot> = self
            .watch_set()
            .into_iter()
            .filter_map(|g| self.snapshots.get(&g))
            .filter(|s| {
                s.spatial
                    .as_ref()
                    .is_some_and(|sp| self.map_id.is_none_or(|m| sp.map_id == m || !sp.captured))
            })
            .collect();
        out.sort_by_key(|s| s.handle);
        out
    }

    /// The followed bot's map id and position, once its spatial section has been captured.
    #[must_use]
    pub fn follow_target(&self) -> Option<(u32, glam::Vec3)> {
        let snap = self.snapshots.get(&self.follow?)?;
        let spatial = snap.spatial.as_ref().filter(|s| s.captured)?;
        let p = spatial.position.as_ref()?;
        Some((spatial.map_id, glam::Vec3::new(p.x, p.y, p.z)))
    }
}

/// Resolves a live map's internal name (`"azeroth"`, lowercased by the server) to the nav folder
/// under `<nav_dir>/rnav` (`"Azeroth"`), case-insensitively. `None` when no folder matches.
#[must_use]
pub fn nav_folder(nav_dir: &Path, map_name: &str) -> Option<String> {
    let entries = std::fs::read_dir(nav_dir.join("rnav")).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .find(|name| name.eq_ignore_ascii_case(map_name))
}

#[cfg(test)]
mod tests {
    use admin_proto::v1 as pb;

    use super::{Event, LiveState, MAX_WATCHED, endpoint_uri, nav_folder};

    fn bot(handle: u64, map_id: u32) -> pb::BotSummary {
        pb::BotSummary {
            handle,
            map_id,
            ..Default::default()
        }
    }

    #[test]
    fn the_watch_set_is_follow_then_picks_then_the_map_capped() {
        let mut live = LiveState::default();
        live.apply(Event::Bots(
            (1..=100).map(|g| bot(g, u32::from(g > 80))).collect(),
        ));
        live.follow = Some(90);
        live.picked.insert(5);
        live.picked.insert(90);
        assert_eq!(live.watch_set(), vec![90, 5]);
        assert_eq!(live.take_watch_change(), Some(vec![90, 5]));
        assert_eq!(
            live.take_watch_change(),
            None,
            "unchanged → nothing to send"
        );

        live.map_id = Some(0);
        live.all_on_map = true;
        let set = live.watch_set();
        assert_eq!(set.len(), MAX_WATCHED);
        assert_eq!(set.get(..3), Some(&[90, 5, 1][..]));
        assert!(set.iter().all(|&g| g == 90 || g <= 80));
    }

    #[test]
    fn a_vanished_bot_drops_out_of_picks_and_follow() {
        let mut live = LiveState::default();
        live.apply(Event::Bots(vec![bot(1, 0), bot(2, 0)]));
        live.picked.insert(2);
        live.follow = Some(2);
        live.apply(Event::Snapshots(vec![pb::BotBrainSnapshot {
            handle: 2,
            ..Default::default()
        }]));
        live.apply(Event::Bots(vec![bot(1, 0)]));
        assert!(live.picked.is_empty());
        assert_eq!(live.follow, None);
        assert!(live.snapshots.is_empty());
    }

    #[test]
    fn only_the_loaded_maps_bots_are_drawn_and_follow_needs_a_capture() {
        let mut live = LiveState::default();
        live.apply(Event::Bots(vec![bot(1, 0), bot(2, 1)]));
        live.picked.extend([1, 2]);
        live.follow = Some(1);
        let spatial = |map_id: u32, captured: bool| pb::SpatialView {
            captured,
            map_id,
            position: Some(pb::SpatialPoint {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            }),
            ..Default::default()
        };
        live.apply(Event::Snapshots(vec![
            pb::BotBrainSnapshot {
                handle: 1,
                spatial: Some(spatial(0, false)),
                ..Default::default()
            },
            pb::BotBrainSnapshot {
                handle: 2,
                spatial: Some(spatial(1, true)),
                ..Default::default()
            },
        ]));
        assert_eq!(live.follow_target(), None, "not captured yet");
        live.map_id = Some(0);
        let drawn: Vec<u64> = live.drawn().iter().map(|s| s.handle).collect();
        assert_eq!(drawn, vec![1], "bot 2 is on another map");
        live.apply(Event::Snapshots(vec![pb::BotBrainSnapshot {
            handle: 1,
            spatial: Some(spatial(0, true)),
            ..Default::default()
        }]));
        let (map, pos) = live.follow_target().expect("captured");
        assert_eq!((map, pos.x), (0, 1.0));
    }

    /// A stub inspection service: two bots, one map, and a brain snapshot that echoes the
    /// requested sections (so the test can see the poller asked for SPATIAL).
    struct Stub;

    #[tonic::async_trait]
    impl pb::world_inspect_service_server::WorldInspectService for Stub {
        async fn list_maps(
            &self,
            _: tonic::Request<pb::ListMapsRequest>,
        ) -> Result<tonic::Response<pb::ListMapsResponse>, tonic::Status> {
            Ok(tonic::Response::new(pb::ListMapsResponse {
                maps: vec![pb::MapSummary {
                    map_id: 1,
                    name: "kalimdor".into(),
                    ..Default::default()
                }],
            }))
        }
        async fn get_map_detail(
            &self,
            _: tonic::Request<pb::GetMapDetailRequest>,
        ) -> Result<tonic::Response<pb::MapDetail>, tonic::Status> {
            Err(tonic::Status::unimplemented("stub"))
        }
        async fn inspect_entity(
            &self,
            _: tonic::Request<pb::InspectEntityRequest>,
        ) -> Result<tonic::Response<pb::EntityView>, tonic::Status> {
            Err(tonic::Status::unimplemented("stub"))
        }
        async fn entities_near(
            &self,
            _: tonic::Request<pb::EntitiesNearRequest>,
        ) -> Result<tonic::Response<pb::EntitiesNearResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("stub"))
        }
        async fn list_bots(
            &self,
            _: tonic::Request<pb::ListBotsRequest>,
        ) -> Result<tonic::Response<pb::ListBotsResponse>, tonic::Status> {
            Ok(tonic::Response::new(pb::ListBotsResponse {
                bots: vec![bot(7, 1), bot(8, 1)],
            }))
        }
        async fn inspect_bot_brain(
            &self,
            request: tonic::Request<pb::InspectBotBrainRequest>,
        ) -> Result<tonic::Response<pb::BotBrainSnapshot>, tonic::Status> {
            let req = request.into_inner();
            if req.guid == 8 {
                return Err(tonic::Status::not_found("logged out"));
            }
            Ok(tonic::Response::new(pb::BotBrainSnapshot {
                handle: req.guid,
                role: req.sections,
                spatial: (req.sections & pb::BotSection::Spatial as u32 != 0).then(|| {
                    pb::SpatialView {
                        captured: true,
                        map_id: 1,
                        ..Default::default()
                    }
                }),
                ..Default::default()
            }))
        }
        type WatchBotBrainStream = std::pin::Pin<
            Box<
                dyn tokio_stream::Stream<Item = Result<pb::BotBrainSnapshot, tonic::Status>> + Send,
            >,
        >;
        async fn watch_bot_brain(
            &self,
            _: tonic::Request<pb::WatchBotBrainRequest>,
        ) -> Result<tonic::Response<Self::WatchBotBrainStream>, tonic::Status> {
            Err(tonic::Status::unimplemented("stub"))
        }
    }

    #[tokio::test]
    async fn the_poller_lists_bots_and_polls_the_watched_ones_for_their_spatial_section() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral port");
        let addr = listener.local_addr().expect("bound");
        let server = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(pb::world_inspect_service_server::WorldInspectServiceServer::new(Stub))
                .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
        );
        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
        command_tx
            .send(super::Command::Watch(vec![7, 8]))
            .expect("poller alive");
        let poller = tokio::spawn(super::run(
            endpoint_uri(&addr.to_string()),
            std::time::Duration::from_millis(20),
            command_rx,
            event_tx,
            egui::Context::default(),
        ));

        let mut live = LiveState::default();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while live.snapshots.is_empty() || live.bots.is_empty() || live.map_names.is_empty() {
            let event = tokio::time::timeout_at(deadline, event_rx.recv())
                .await
                .expect("the poller reports within the deadline")
                .expect("the poller is running");
            live.apply(event);
        }
        assert_eq!(live.bots.len(), 2);
        assert_eq!(live.map_names.get(&1).map(String::as_str), Some("kalimdor"));
        let snap = live.snapshots.get(&7).expect("bot 7 polled");
        assert_eq!(
            snap.role,
            super::POLL_SECTIONS,
            "the poll asks for core + spatial"
        );
        assert!(snap.spatial.as_ref().is_some_and(|s| s.captured));
        assert!(
            !live.snapshots.contains_key(&8),
            "a NotFound bot is skipped, not fatal"
        );

        drop(command_tx);
        tokio::time::timeout(std::time::Duration::from_secs(5), poller)
            .await
            .expect("the poller stops once the UI is gone")
            .expect("no panic");
        server.abort();
    }

    /// A server built without `bot-debug` reads as that, not as a failed call.
    #[test]
    fn a_server_without_bot_debug_is_named_in_the_status_line() {
        let line = super::failure_line("ListBots", &admin_proto::bot_debug_unavailable());
        assert!(line.contains("built without bot-debug"), "{line}");
        assert_eq!(
            super::failure_line("ListBots", &tonic::Status::unavailable("down")),
            "ListBots failed: down"
        );
    }

    #[test]
    fn addresses_and_nav_folders_resolve() {
        assert_eq!(endpoint_uri("127.0.0.1:50052"), "http://127.0.0.1:50052");
        assert_eq!(endpoint_uri("http://h:1"), "http://h:1");
        let dir = std::env::temp_dir().join(format!("nav-viewer-live-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("rnav").join("Azeroth")).expect("temp dir");
        assert_eq!(nav_folder(&dir, "azeroth").as_deref(), Some("Azeroth"));
        assert_eq!(nav_folder(&dir, "kalimdor"), None);
        std::fs::remove_dir_all(&dir).expect("temp dir removed");
    }
}
