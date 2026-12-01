//! The gRPC controller task: the only place that touches the wire. It owns a lazily-connected
//! [`WorldInspectServiceClient`], serves the UI's [`Command`]s, and streams brain frames back as
//! [`Event`]s over an unbounded channel. The UI thread never blocks or awaits — it sends commands
//! and drains events. Every event send is followed by `ctx.request_repaint()` so the immediate-mode
//! UI wakes exactly when there is something new to draw.

use admin_proto::v1::world_inspect_service_client::WorldInspectServiceClient;
use admin_proto::v1::{BotBrainSnapshot, BotSummary, ListBotsRequest, WatchBotBrainRequest};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tonic::transport::Channel;

/// A request from the UI thread to the controller task.
pub enum Command {
    /// Re-fetch the bot directory (`ListBots`).
    RefreshBots,
    /// (Re)subscribe to a bot's brain stream at the given `sections` detail mask. Replaces any
    /// in-flight subscription.
    Watch { guid: u64, sections: u32 },
    /// Tear down the active subscription, if any.
    StopWatch,
}

/// A result pushed from the controller task to the UI thread.
pub enum Event {
    /// The current bot directory.
    Bots(Vec<BotSummary>),
    /// One brain frame for the watched bot. Boxed because the snapshot dwarfs the other variants.
    Frame(Box<BotBrainSnapshot>),
    /// The active subscription ended (the bot's map dropped it, or the stream errored).
    WatchEnded { guid: u64 },
    /// A human-readable status/error line for the UI's status bar.
    Status(String),
    /// The server was built without the `bot-debug` feature: bot brains are compiled out, so there
    /// is no bot list and no brain stream to show. Carries the server's explanation.
    BotDebugUnavailable(String),
}

/// The event a failed bot RPC (`what`: `"ListBots"`, `"watch"` …) reports: a server built without
/// `bot-debug` gets its own event — the UI says so in place of the bot list rather than showing an
/// empty one — anything else is a status line.
fn failure_event(what: &str, status: &tonic::Status) -> Event {
    if admin_proto::is_bot_debug_unavailable(status) {
        Event::BotDebugUnavailable(status.message().to_owned())
    } else {
        Event::Status(format!("{what} failed: {}", status.message()))
    }
}

/// Runs the controller until the command channel closes (i.e. the UI dropped its sender on exit).
///
/// The client connects lazily, so a wrong/down endpoint surfaces as a per-request error rather than
/// failing startup — the UI stays usable and a later `RefreshBots`/`Watch` can succeed once the
/// server comes up.
pub async fn run(
    endpoint: String,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    ctx: egui::Context,
) {
    let channel = match Channel::from_shared(endpoint.clone()) {
        Ok(endpoint) => endpoint.connect_lazy(),
        Err(err) => {
            send(
                &events,
                &ctx,
                Event::Status(format!("invalid endpoint {endpoint}: {err}")),
            );
            return;
        }
    };
    let client = WorldInspectServiceClient::new(channel);

    // An eager directory fetch so the bot list is populated the moment the window opens.
    spawn_list_bots(client.clone(), events.clone(), ctx.clone());

    let mut watch: Option<JoinHandle<()>> = None;
    while let Some(command) = commands.recv().await {
        match command {
            Command::RefreshBots => {
                spawn_list_bots(client.clone(), events.clone(), ctx.clone());
            }
            Command::StopWatch => {
                if let Some(handle) = watch.take() {
                    handle.abort();
                }
            }
            Command::Watch { guid, sections } => {
                if let Some(handle) = watch.take() {
                    handle.abort();
                }
                watch = Some(spawn_watch(
                    client.clone(),
                    guid,
                    sections,
                    events.clone(),
                    ctx.clone(),
                ));
            }
        }
    }

    if let Some(handle) = watch.take() {
        handle.abort();
    }
}

/// Fetches the bot directory on a detached task and reports `Bots` or `Status`.
fn spawn_list_bots(
    mut client: WorldInspectServiceClient<Channel>,
    events: UnboundedSender<Event>,
    ctx: egui::Context,
) {
    tokio::spawn(async move {
        match client.list_bots(ListBotsRequest {}).await {
            Ok(response) => {
                let bots = response.into_inner().bots;
                let count = bots.len();
                send(&events, &ctx, Event::Bots(bots));
                send(&events, &ctx, Event::Status(format!("{count} bot(s)")));
            }
            Err(status) => {
                tracing::warn!(%status, "ListBots failed");
                send(&events, &ctx, failure_event("ListBots", &status));
            }
        }
    });
}

/// Opens `WatchBotBrain` and forwards every frame until the stream ends, errors, or is aborted.
fn spawn_watch(
    mut client: WorldInspectServiceClient<Channel>,
    guid: u64,
    sections: u32,
    events: UnboundedSender<Event>,
    ctx: egui::Context,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let request = WatchBotBrainRequest { guid, sections };
        let mut stream = match client.watch_bot_brain(request).await {
            Ok(response) => response.into_inner(),
            Err(status) => {
                tracing::warn!(%guid, %status, "WatchBotBrain failed");
                send(&events, &ctx, failure_event("watch", &status));
                send(&events, &ctx, Event::WatchEnded { guid });
                return;
            }
        };
        loop {
            match stream.message().await {
                Ok(Some(frame)) => send(&events, &ctx, Event::Frame(Box::new(frame))),
                Ok(None) => {
                    send(&events, &ctx, Event::WatchEnded { guid });
                    return;
                }
                Err(status) => {
                    tracing::warn!(%guid, %status, "WatchBotBrain stream error");
                    send(
                        &events,
                        &ctx,
                        Event::Status(format!("stream error: {}", status.message())),
                    );
                    send(&events, &ctx, Event::WatchEnded { guid });
                    return;
                }
            }
        }
    })
}

/// Pushes one event to the UI and wakes it. A closed receiver (UI gone) is ignored — the task is
/// about to be torn down anyway.
fn send(events: &UnboundedSender<Event>, ctx: &egui::Context, event: Event) {
    if events.send(event).is_ok() {
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, failure_event};

    /// A server built without `bot-debug` is reported as such (the UI shows it in place of the bot
    /// list), and any other failure stays a status line.
    #[test]
    fn a_server_without_bot_debug_gets_its_own_event() {
        assert!(matches!(
            failure_event("ListBots", &admin_proto::bot_debug_unavailable()),
            Event::BotDebugUnavailable(message) if message.contains("built without bot-debug")
        ));
        assert!(matches!(
            failure_event("ListBots", &tonic::Status::unavailable("connection refused")),
            Event::Status(line) if line == "ListBots failed: connection refused"
        ));
    }
}
