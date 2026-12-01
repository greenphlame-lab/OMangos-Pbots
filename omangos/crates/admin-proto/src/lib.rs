//! The gRPC admin control-plane contract: the protobuf messages and the generated tonic
//! client/server stubs for [`v1::admin_service_server::AdminService`], shared by realmd, the
//! world server, and the standalone admin client. The wire contract lives in `proto/admin.proto`.
//!
//! Every RPC names its subject explicitly (account name, character name); the caller has no
//! session, "self", or selected target. See ADR 0010.

/// Generated protobuf types and tonic client/server stubs for the `mangos.admin.v1` package.
#[expect(
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    missing_docs,
    reason = "tonic-prost generated code is not hand-maintained"
)]
pub mod v1 {
    tonic::include_proto!("mangos.admin.v1");
}

pub use v1::*;

/// The marker every "built without bot-debug" status message starts with — what
/// [`is_bot_debug_unavailable`] keys on, so a client can tell a lean server from a failed call.
pub const BOT_DEBUG_UNAVAILABLE_MARKER: &str = "built without bot-debug";

/// The message of the `FAILED_PRECONDITION` status a world server built without the `bot-debug`
/// cargo feature answers the bot-brain RPCs of `WorldInspectService` (`ListBots`,
/// `InspectBotBrain`, `WatchBotBrain`) with. The bot debug capture those RPCs read is compiled out of
/// such a build (the production default), so there is nothing to return — and an empty list would
/// read as "no bots online".
pub const BOT_DEBUG_UNAVAILABLE: &str = "built without bot-debug: this world server compiles out \
     all bot debug capture, so bot brains (ListBots / InspectBotBrain / WatchBotBrain) cannot be \
     inspected. Rebuild it with `--features bot-debug` (`just world` does) — see docs/inspection.md";

/// The status a world server built without `bot-debug` answers every bot-brain RPC with:
/// `FAILED_PRECONDITION` carrying [`BOT_DEBUG_UNAVAILABLE`].
#[must_use]
pub fn bot_debug_unavailable() -> tonic::Status {
    tonic::Status::failed_precondition(BOT_DEBUG_UNAVAILABLE)
}

/// Whether `status` is a server's "built without bot-debug" answer ([`bot_debug_unavailable`]) rather
/// than a failed call — the inspection clients show it as a plain message instead of an error.
#[must_use]
pub fn is_bot_debug_unavailable(status: &tonic::Status) -> bool {
    status.code() == tonic::Code::FailedPrecondition
        && status.message().starts_with(BOT_DEBUG_UNAVAILABLE_MARKER)
}

#[cfg(test)]
mod tests {
    use prost::Message as _;

    use super::v1::{
        BotBrainSnapshot, BotSection, SpatialHostile, SpatialLeash, SpatialMoveGoal, SpatialPoint,
        SpatialPull, SpatialTravel, SpatialUnit, SpatialView,
    };

    #[expect(
        clippy::unnecessary_wraps,
        reason = "fills the optional proto point fields directly"
    )]
    fn p(x: f32, y: f32, z: f32) -> Option<SpatialPoint> {
        Some(SpatialPoint { x, y, z })
    }

    /// The spatial overlay section (design D32) survives the wire byte-for-byte, and a snapshot
    /// without it still decodes (the section is simply absent).
    #[test]
    fn a_spatial_snapshot_round_trips_and_stays_optional() {
        let spatial = SpatialView {
            captured: true,
            map_id: 1,
            position: p(1.0, 2.0, 3.0),
            orientation: 0.5,
            target: Some(SpatialUnit {
                guid: 0x10,
                pos: p(10.0, 0.0, 0.0),
            }),
            master: Some(SpatialUnit {
                guid: 0x20,
                pos: p(0.0, 20.0, 0.0),
            }),
            focus: None,
            pull: Some(SpatialPull {
                target: Some(SpatialUnit {
                    guid: 0x30,
                    pos: p(30.0, 30.0, 1.0),
                }),
                return_pos: p(5.0, 6.0, 7.0),
                return_after: true,
                phase: "Pulled".into(),
            }),
            move_goal: Some(SpatialMoveGoal {
                class: "Follow".into(),
                kind: "Follow".into(),
                point: p(0.0, 23.0, 0.0),
                target: 0x20,
                dist: 3.0,
                angle: 1.5,
                map: 0,
            }),
            path: vec![SpatialPoint {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            }],
            travel: Some(SpatialTravel {
                dest_map: 1,
                dest: p(100.0, 0.0, 0.0),
                waypoints: vec![SpatialPoint {
                    x: 50.0,
                    y: 0.0,
                    z: 0.0,
                }],
                leg: 0,
            }),
            leash: Some(SpatialLeash {
                center: p(0.0, 20.0, 0.0),
                radius: 30.0,
                return_radius: 15.0,
                returning: true,
            }),
            formation_slot: p(0.0, 23.0, 0.0),
            flee_dest: None,
            hold_spot: p(42.0, 0.0, 2.0),
            hostiles: vec![SpatialHostile {
                guid: 0x30,
                pos: p(30.0, 30.0, 1.0),
                threat: 120.0,
                targets_me: true,
                in_combat: true,
            }],
        };
        let snapshot = BotBrainSnapshot {
            handle: 1,
            spatial: Some(spatial),
            ..BotBrainSnapshot::default()
        };
        let decoded = BotBrainSnapshot::decode(snapshot.encode_to_vec().as_slice())
            .expect("a snapshot decodes");
        assert_eq!(decoded, snapshot);

        let without = BotBrainSnapshot {
            handle: 1,
            ..BotBrainSnapshot::default()
        };
        let decoded = BotBrainSnapshot::decode(without.encode_to_vec().as_slice())
            .expect("a snapshot decodes");
        assert_eq!(decoded.spatial, None);
        assert_eq!(BotSection::Spatial as i32, 1 << 11);
    }
}

#[cfg(test)]
mod trace_tests {
    #![expect(
        clippy::indexing_slicing,
        reason = "assertions index lists of a known length"
    )]
    use prost::Message as _;

    use super::v1::{
        ArbiterEntry, BotBrainSnapshot, BotSummary, BtTraceView, DecisionNode, DecisionResult,
    };

    /// The decision trace, the arbiter log and the "why" line survive an encode/decode round trip.
    #[test]
    fn the_decision_trace_and_why_line_round_trip() {
        let snapshot = BotBrainSnapshot {
            handle: 7,
            why: "Following Mira (12y) — DPS gate shut on Defias Thug".into(),
            bt_trace: Some(BtTraceView {
                active_leaf: "walk #3".into(),
                decisions: vec![
                    DecisionNode {
                        depth: 0,
                        label: "World tree".into(),
                        result: DecisionResult::Running as i32,
                        reason: String::new(),
                        on_path: true,
                    },
                    DecisionNode {
                        depth: 1,
                        label: "Loot".into(),
                        result: DecisionResult::Failure as i32,
                        reason: "no corpse in 15y".into(),
                        on_path: false,
                    },
                ],
                decisions_truncated: true,
                traced_at_ms: 123_456,
                arbiter: vec![ArbiterEntry {
                    class: "Follow".into(),
                    goal: "follow 0x3E7 at 2y".into(),
                    source: "Follow".into(),
                    outcome: "applied".into(),
                    detail: String::new(),
                    won: true,
                }],
                ..BtTraceView::default()
            }),
            ..BotBrainSnapshot::default()
        };
        let decoded = BotBrainSnapshot::decode(snapshot.encode_to_vec().as_slice())
            .expect("decodes what it encoded");
        assert_eq!(decoded, snapshot);
        let trace = decoded.bt_trace.expect("trace");
        assert_eq!(trace.decisions[1].result(), DecisionResult::Failure);

        let row = BotSummary {
            handle: 7,
            why: "Dead — waiting to release or be resurrected".into(),
            ..BotSummary::default()
        };
        assert_eq!(
            BotSummary::decode(row.encode_to_vec().as_slice()).expect("decodes"),
            row
        );
    }

    /// Wire compatibility: a trace from before the decision trace (fields 1–3) still decodes, with
    /// the new fields empty — and an old reader skips the new fields.
    #[test]
    fn an_old_trace_decodes_with_the_new_fields_empty() {
        /// `BtTraceView` as an older peer knows it, before the decision trace.
        #[derive(Clone, PartialEq, prost::Message)]
        struct OldBtTraceView {
            #[prost(string, tag = "1")]
            active_leaf: String,
            #[prost(string, tag = "2")]
            path: String,
            #[prost(string, repeated, tag = "3")]
            lines: Vec<String>,
        }
        let old = OldBtTraceView {
            active_leaf: "Follow #12".into(),
            path: "Sel[0] > Follow #12".into(),
            lines: vec!["FOLLOW: in formation".into()],
        };
        let new = BtTraceView::decode(old.encode_to_vec().as_slice()).expect("old bytes decode");
        assert_eq!(new.active_leaf, old.active_leaf);
        assert!(new.decisions.is_empty() && new.arbiter.is_empty());
        assert_eq!(new.traced_at_ms, 0);

        let full = BtTraceView {
            active_leaf: "x".into(),
            decisions: vec![DecisionNode::default()],
            ..BtTraceView::default()
        };
        let read_by_old =
            OldBtTraceView::decode(full.encode_to_vec().as_slice()).expect("old reader skips");
        assert_eq!(read_by_old.active_leaf, "x");
    }
}

#[cfg(test)]
mod bot_debug_tests {
    /// A lean server's bot-brain answer is recognised as "built without bot-debug", and neither a
    /// plain precondition failure nor a not-found is mistaken for it.
    #[test]
    fn the_bot_debug_status_is_recognised_and_nothing_else_is() {
        let status = super::bot_debug_unavailable();
        assert_eq!(status.code(), tonic::Code::FailedPrecondition);
        assert!(super::is_bot_debug_unavailable(&status));
        assert!(status.message().contains("--features bot-debug"));
        assert!(!super::is_bot_debug_unavailable(
            &tonic::Status::failed_precondition("map not loaded")
        ));
        assert!(!super::is_bot_debug_unavailable(&tonic::Status::not_found(
            super::BOT_DEBUG_UNAVAILABLE
        )));
    }
}
