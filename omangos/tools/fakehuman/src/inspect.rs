//! Assertions through the world server's read-only `WorldInspectService` (loopback `:50052`,
//! `docs/inspection.md`): the bot directory with its why lines, one bot's brain sections, the
//! decision trace and the spatial overlay.
//!
//! The bot-brain debug sections can be compiled out of the world server (the `bot-debug` cargo
//! feature). A server built without them answers with an error status, an error message naming the
//! feature, or the asked-for section missing; every such answer becomes
//! [`InspectError::BotDebugMissing`], whose message says how to rebuild.

use std::time::Duration;

use admin_proto::world_inspect_service_client::WorldInspectServiceClient;
use admin_proto::{
    BotBrainSnapshot, BotSection, BotSummary, BtTraceView, EntitiesNearRequest,
    InspectBotBrainRequest, InspectEntityRequest, ListBotsRequest, NearbyEntity, SpatialView,
    WatchBotBrainRequest,
};
use tonic::transport::Channel;
use tonic::{Code, Status};

/// The default inspect endpoint (the world's admin plane, loopback only).
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:50052";

/// How long a capture lease (spatial, decision trace) may take to fill: the bot's next ticks.
const CAPTURE_WAIT: Duration = Duration::from_secs(5);
const CAPTURE_POLL: Duration = Duration::from_millis(250);

/// How to get the debug sections back.
const BOT_DEBUG_HINT: &str = "the world server was built without the `bot-debug` cargo feature, \
     so the bot-brain debug sections are compiled out; rebuild and restart it with \
     `cargo run --release -p vanilla-world --features bot-debug` (see tools/fakehuman/README.md)";

/// A failed inspect request.
#[derive(Debug, thiserror::Error)]
pub enum InspectError {
    #[error(
        "cannot reach the inspect service at {endpoint} \
         (is the world running, with `[inspect] enabled = true`?)"
    )]
    Connect {
        endpoint: String,
        #[source]
        source: tonic::transport::Error,
    },
    #[error("{what}: {detail}; {BOT_DEBUG_HINT}")]
    BotDebugMissing { what: String, detail: String },
    #[error(
        "{what}: the world does not serve WorldInspectService (built without the `inspect` \
         feature, or `[inspect] enabled = false`)"
    )]
    ServiceMissing { what: String },
    #[error("{0}")]
    NotFound(String),
    #[error("{what}: the capture never filled within {after:?}")]
    CaptureTimeout { what: String, after: Duration },
    #[error("{what}: {status}")]
    Rpc { what: String, status: Status },
}

impl InspectError {
    /// Sort an error status: the ways a build without `bot-debug` can answer a bot-brain request
    /// (`brain_request`), a service that is not served at all, a missing bot, and everything else.
    pub fn from_status(what: &str, status: Status, brain_request: bool) -> Self {
        let message = status.message().to_ascii_lowercase();
        let names_feature = message.contains("bot-debug")
            || message.contains("bot_debug")
            || message.contains("built without");
        let refused = matches!(
            status.code(),
            Code::Unimplemented | Code::FailedPrecondition
        );
        if names_feature || (brain_request && refused) {
            Self::BotDebugMissing {
                what: what.to_owned(),
                detail: format!("{} ({:?})", status.message(), status.code()),
            }
        } else if status.code() == Code::Unimplemented {
            Self::ServiceMissing {
                what: what.to_owned(),
            }
        } else if status.code() == Code::NotFound {
            Self::NotFound(format!("{what}: {}", status.message()))
        } else {
            Self::Rpc {
                what: what.to_owned(),
                status,
            }
        }
    }
}

/// A client of the inspect service.
#[derive(Clone)]
pub struct Inspect {
    client: WorldInspectServiceClient<Channel>,
}

impl Inspect {
    pub async fn connect(endpoint: &str) -> Result<Self, InspectError> {
        let client = WorldInspectServiceClient::connect(endpoint.to_owned())
            .await
            .map_err(|source| InspectError::Connect {
                endpoint: endpoint.to_owned(),
                source,
            })?;
        Ok(Self { client })
    }

    /// Every bot online, with its why line.
    pub async fn list_bots(&mut self) -> Result<Vec<BotSummary>, InspectError> {
        self.client
            .list_bots(ListBotsRequest {})
            .await
            .map(|reply| reply.into_inner().bots)
            .map_err(|status| InspectError::from_status("ListBots", status, false))
    }

    /// Everything within `radius` yards of `guid` (players, creatures, game objects …).
    pub async fn entities_near(
        &mut self,
        guid: u64,
        radius: f32,
    ) -> Result<Vec<NearbyEntity>, InspectError> {
        self.client
            .entities_near(EntitiesNearRequest { guid, radius })
            .await
            .map(|reply| reply.into_inner().entities)
            .map_err(|status| InspectError::from_status("EntitiesNear", status, false))
    }

    /// The spell ids of the auras on `guid` (any unit the world holds).
    pub async fn auras(&mut self, guid: u64) -> Result<Vec<u32>, InspectError> {
        self.client
            .inspect_entity(InspectEntityRequest { guid })
            .await
            .map(|reply| {
                reply
                    .into_inner()
                    .auras
                    .into_iter()
                    .map(|aura| aura.spell_id)
                    .collect()
            })
            .map_err(|status| {
                InspectError::from_status(&format!("InspectEntity {guid:#x}"), status, false)
            })
    }

    /// The online bot of that name (case-insensitive), if any.
    pub async fn bot_named(&mut self, name: &str) -> Result<Option<BotSummary>, InspectError> {
        Ok(self
            .list_bots()
            .await?
            .into_iter()
            .find(|bot| bot.name.eq_ignore_ascii_case(name)))
    }

    /// One bot's brain with the given [`BotSection`] bits.
    pub async fn brain(
        &mut self,
        guid: u64,
        sections: u32,
    ) -> Result<BotBrainSnapshot, InspectError> {
        self.client
            .inspect_bot_brain(InspectBotBrainRequest { guid, sections })
            .await
            .map(tonic::Response::into_inner)
            .map_err(|status| {
                InspectError::from_status(&format!("InspectBotBrain {guid:#x}"), status, true)
            })
    }

    /// The bot's plain-language why line (design D32).
    pub async fn why(&mut self, guid: u64) -> Result<String, InspectError> {
        let snapshot = self.brain(guid, BotSection::Fsm as u32).await?;
        why_line(guid, snapshot)
    }

    /// The bot's spatial overlay, waiting out the capture lease the first request opens.
    pub async fn spatial(&mut self, guid: u64) -> Result<SpatialView, InspectError> {
        let what = format!("the spatial section of bot {guid:#x}");
        let deadline = tokio::time::Instant::now() + CAPTURE_WAIT;
        loop {
            let snapshot = self.brain(guid, BotSection::Spatial as u32).await?;
            let view = spatial_section(&what, snapshot)?;
            if view.captured {
                return Ok(view);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(InspectError::CaptureTimeout {
                    what,
                    after: CAPTURE_WAIT,
                });
            }
            tokio::time::sleep(CAPTURE_POLL).await;
        }
    }

    /// Watch bot `guid`'s decision trace for the rest of the run and send every spell it cast
    /// (a `CAST <name>(<id>) on 0x…: OK` trace line, once per traced tick) down the returned
    /// channel as `<name>`. The subscription is what turns the bot's tracing on; it ends when the
    /// receiver is dropped or the stream does.
    pub async fn watch_casts(
        &mut self,
        guid: u64,
    ) -> Result<tokio::sync::mpsc::UnboundedReceiver<String>, InspectError> {
        let mut stream = self
            .client
            .watch_bot_brain(WatchBotBrainRequest {
                guid,
                sections: BotSection::BtTrace as u32,
            })
            .await
            .map_err(|status| {
                InspectError::from_status(&format!("WatchBotBrain {guid:#x}"), status, true)
            })?
            .into_inner();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut last_tick = 0;
            while let Ok(Some(frame)) = stream.message().await {
                let Some(trace) = frame.bt_trace else {
                    continue;
                };
                if trace.traced_at_ms == 0 || trace.traced_at_ms == last_tick {
                    continue;
                }
                last_tick = trace.traced_at_ms;
                for spell in trace.lines.iter().filter_map(|l| cast_ok(l)) {
                    if tx.send(spell.to_owned()).is_err() {
                        return;
                    }
                }
            }
        });
        Ok(rx)
    }

    /// The bot's last traced tick: decision trace and movement-arbiter log.
    pub async fn decision_trace(&mut self, guid: u64) -> Result<BtTraceView, InspectError> {
        let what = format!("the decision trace of bot {guid:#x}");
        // A bot records its trace only while someone holds a `WatchBotBrain` subscription with the
        // trace bit (a one-shot `InspectBotBrain` never turns it on), so subscribe and take the
        // first frame the bot traced.
        let mut stream = self
            .client
            .watch_bot_brain(WatchBotBrainRequest {
                guid,
                sections: BotSection::BtTrace as u32,
            })
            .await
            .map_err(|status| {
                InspectError::from_status(&format!("WatchBotBrain {guid:#x}"), status, true)
            })?
            .into_inner();
        let wait = tokio::time::sleep(CAPTURE_WAIT);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                biased;
                () = &mut wait => {
                    return Err(InspectError::CaptureTimeout { what, after: CAPTURE_WAIT });
                }
                message = stream.message() => {
                    let frame = message
                        .map_err(|status| {
                            InspectError::from_status(&format!("WatchBotBrain {guid:#x}"), status, true)
                        })?
                        .ok_or_else(|| InspectError::CaptureTimeout {
                            what: what.clone(),
                            after: CAPTURE_WAIT,
                        })?;
                    let trace = trace_section(&what, frame)?;
                    if trace.traced_at_ms != 0 {
                        return Ok(trace);
                    }
                }
            }
        }
    }
}

/// The spell a `CAST <name>(<id>) on <target>: OK` decision-trace line cast, or `None` for any
/// other line (a skipped, refused or cooling-down cast).
pub fn cast_ok(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("CAST ")?;
    if !rest.ends_with(": OK") {
        return None;
    }
    let (name, _) = rest.split_once('(')?;
    Some(name)
}

/// The why line of a snapshot; an empty one is a server that does not gather it.
pub fn why_line(guid: u64, snapshot: BotBrainSnapshot) -> Result<String, InspectError> {
    if snapshot.why.trim().is_empty() {
        Err(InspectError::BotDebugMissing {
            what: format!("the why line of bot {guid:#x}"),
            detail: "the server answered an empty why line".to_owned(),
        })
    } else {
        Ok(snapshot.why)
    }
}

/// The spatial section of a snapshot that asked for it.
pub fn spatial_section(
    what: &str,
    snapshot: BotBrainSnapshot,
) -> Result<SpatialView, InspectError> {
    snapshot
        .spatial
        .ok_or_else(|| InspectError::BotDebugMissing {
            what: what.to_owned(),
            detail: "the server answered without the requested SPATIAL section".to_owned(),
        })
}

/// The behaviour-tree trace section of a snapshot that asked for it.
pub fn trace_section(what: &str, snapshot: BotBrainSnapshot) -> Result<BtTraceView, InspectError> {
    snapshot
        .bt_trace
        .ok_or_else(|| InspectError::BotDebugMissing {
            what: what.to_owned(),
            detail: "the server answered without the requested BT_TRACE section".to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cast_is_read_off_its_ok_trace_line_only() {
        assert_eq!(
            cast_ok("CAST Flash Heal(2061) on 0x951: OK"),
            Some("Flash Heal")
        );
        assert_eq!(
            cast_ok("CAST Divine Favor(20216) on 0x951: SKIP (not castable: target)"),
            None
        );
        assert_eq!(
            cast_ok("CAST Judgement(20271) on 0xF1: CD (5800ms left)"),
            None
        );
        assert_eq!(cast_ok("ENGAGE: ShouldEngage=false"), None);
    }

    #[test]
    fn a_build_without_bot_debug_is_named_whichever_way_it_answers() {
        for status in [
            Status::unimplemented("bot brain inspection"),
            Status::failed_precondition("bot sections unavailable"),
            Status::internal("this world was built without bot-debug"),
        ] {
            let err = InspectError::from_status("InspectBotBrain 0x1", status, true);
            assert!(
                matches!(err, InspectError::BotDebugMissing { .. }),
                "{err:?}"
            );
            assert!(err.to_string().contains("--features bot-debug"), "{err}");
        }
    }

    #[test]
    fn other_statuses_keep_their_meaning() {
        assert!(matches!(
            InspectError::from_status("x", Status::not_found("no bot with guid 0x5"), true),
            InspectError::NotFound(_)
        ));
        assert!(matches!(
            InspectError::from_status("x", Status::unavailable("connection refused"), true),
            InspectError::Rpc { .. }
        ));
        // An unserved service answers Unimplemented to the directory too: that is not bot-debug.
        assert!(matches!(
            InspectError::from_status("ListBots", Status::unimplemented(""), false),
            InspectError::ServiceMissing { .. }
        ));
    }

    #[test]
    fn missing_sections_and_empty_why_lines_point_at_the_feature() {
        let empty = BotBrainSnapshot::default();
        assert!(matches!(
            spatial_section("spatial", empty.clone()),
            Err(InspectError::BotDebugMissing { .. })
        ));
        assert!(matches!(
            trace_section("trace", empty.clone()),
            Err(InspectError::BotDebugMissing { .. })
        ));
        assert!(matches!(
            why_line(1, empty),
            Err(InspectError::BotDebugMissing { .. })
        ));

        let full = BotBrainSnapshot {
            why: "Following Mira (4y)".to_owned(),
            spatial: Some(SpatialView {
                captured: true,
                ..SpatialView::default()
            }),
            ..BotBrainSnapshot::default()
        };
        assert_eq!(
            why_line(1, full.clone()).expect("why present"),
            "Following Mira (4y)"
        );
        assert!(spatial_section("spatial", full).expect("present").captured);
    }
}
