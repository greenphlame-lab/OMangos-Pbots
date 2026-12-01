//! The timeline event track: a derived list of the moments a watched bot's brain changed state,
//! one entry per (frame, changed-field) pair. The UI paints these as coloured ticks under the
//! scrubber and lets a developer jump between them, so a notable transition (a death, a combat
//! edge, an FSM flip) is findable without scrubbing frame by frame.
//!
//! [`derive`] is pure over a [`Timeline`]: it walks consecutive frames and emits a
//! [`TimelineEvent`] at each index whose field differs from the prior frame.

use admin_proto::v1::BotBrainSnapshot;
use egui::Color32;

use crate::timeline::Timeline;

/// The kind of change a [`TimelineEvent`] marks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EventKind {
    /// The macro-FSM label changed.
    FsmChange,
    /// The bot entered combat.
    EnterCombat,
    /// The bot left combat.
    LeaveCombat,
    /// The bot transitioned from alive to dead.
    Death,
    /// The active behaviour-tree leaf changed.
    LeafChange,
    /// The BDI intention changed.
    IntentionChange,
    /// The current target changed.
    TargetChange,
}

impl EventKind {
    /// The marker colour for this kind on the event strip and in the legend.
    pub fn color(self) -> Color32 {
        match self {
            EventKind::FsmChange => Color32::from_rgb(0x4F, 0x9C, 0xE0), // blue
            EventKind::EnterCombat => Color32::from_rgb(0xE0, 0x5C, 0x4F), // red
            EventKind::LeaveCombat => Color32::from_rgb(0x5C, 0xC0, 0x70), // green
            EventKind::Death => Color32::from_rgb(0xC0, 0x40, 0xC0),     // magenta
            EventKind::LeafChange => Color32::from_rgb(0xE0, 0xA0, 0x30), // amber
            EventKind::IntentionChange => Color32::from_rgb(0x9C, 0x7C, 0xE0), // violet
            EventKind::TargetChange => Color32::from_rgb(0x70, 0xB0, 0xB0), // teal
        }
    }

    /// A short human label for the kind (legend + click tooltips).
    pub fn label(self) -> &'static str {
        match self {
            EventKind::FsmChange => "FSM",
            EventKind::EnterCombat => "enter combat",
            EventKind::LeaveCombat => "leave combat",
            EventKind::Death => "death",
            EventKind::LeafChange => "leaf",
            EventKind::IntentionChange => "intention",
            EventKind::TargetChange => "target",
        }
    }

    /// Every kind, in a stable order — used to render the legend.
    pub const ALL: [EventKind; 7] = [
        EventKind::FsmChange,
        EventKind::EnterCombat,
        EventKind::LeaveCombat,
        EventKind::Death,
        EventKind::LeafChange,
        EventKind::IntentionChange,
        EventKind::TargetChange,
    ];
}

/// One change marker at a timeline index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TimelineEvent {
    /// The frame index the change landed on (the *newer* frame of the diffed pair).
    pub index: usize,
    /// What changed.
    pub kind: EventKind,
}

/// Walks consecutive frames and emits a [`TimelineEvent`] at each index whose field differs from
/// the prior frame. An index can carry several events (e.g. an FSM flip that also enters combat).
/// The result is sorted by index (ties keep the field check order below).
pub fn derive(timeline: &Timeline) -> Vec<TimelineEvent> {
    let mut events = Vec::new();
    for index in 1..timeline.len() {
        let (Some(prev), Some(cur)) =
            (timeline.snapshot_at(index - 1), timeline.snapshot_at(index))
        else {
            continue;
        };
        if prev.active_fsm != cur.active_fsm {
            events.push(TimelineEvent {
                index,
                kind: EventKind::FsmChange,
            });
        }
        match combat_edge(prev, cur) {
            Some(true) => events.push(TimelineEvent {
                index,
                kind: EventKind::EnterCombat,
            }),
            Some(false) => events.push(TimelineEvent {
                index,
                kind: EventKind::LeaveCombat,
            }),
            None => {}
        }
        if !is_dead(prev) && is_dead(cur) {
            events.push(TimelineEvent {
                index,
                kind: EventKind::Death,
            });
        }
        if prev.active_leaf != cur.active_leaf {
            events.push(TimelineEvent {
                index,
                kind: EventKind::LeafChange,
            });
        }
        if intention(prev) != intention(cur) {
            events.push(TimelineEvent {
                index,
                kind: EventKind::IntentionChange,
            });
        }
        if prev.current_target != cur.current_target {
            events.push(TimelineEvent {
                index,
                kind: EventKind::TargetChange,
            });
        }
    }
    events
}

/// The index of the latest event strictly before `from`, for the "⏮ prev event" jump. `None` when
/// no earlier event exists. Duplicate-index events collapse naturally (the index is what we seek).
pub fn prev_event(events: &[TimelineEvent], from: usize) -> Option<usize> {
    events.iter().map(|ev| ev.index).filter(|&i| i < from).max()
}

/// The index of the earliest event strictly after `from`, for the "next event ⏭" jump. `None` when
/// no later event exists.
pub fn next_event(events: &[TimelineEvent], from: usize) -> Option<usize> {
    events.iter().map(|ev| ev.index).filter(|&i| i > from).min()
}

/// Whether a snapshot reports the bot as dead (vitals not-alive, or `Dead` macro-FSM).
fn is_dead(snapshot: &BotBrainSnapshot) -> bool {
    if let Some(vitals) = &snapshot.vitals
        && !vitals.alive
    {
        return true;
    }
    snapshot.active_fsm == "Dead"
}

/// The combat transition between two frames: `Some(true)` entering, `Some(false)` leaving, `None`
/// for no edge or absent vitals.
fn combat_edge(prev: &BotBrainSnapshot, cur: &BotBrainSnapshot) -> Option<bool> {
    let before = prev.vitals.as_ref()?.in_combat;
    let after = cur.vitals.as_ref()?.in_combat;
    (before != after).then_some(after)
}

/// The BDI intention label, empty when the section is absent.
fn intention(snapshot: &BotBrainSnapshot) -> &str {
    snapshot
        .bdi
        .as_ref()
        .map_or("", |bdi| bdi.intention.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_proto::v1::{BdiView, Vitals};
    use std::time::Duration;

    fn push(tl: &mut Timeline, snapshot: BotBrainSnapshot, ms: u64) {
        tl.push(snapshot, Duration::from_millis(ms));
    }

    fn kinds_at(events: &[TimelineEvent], index: usize) -> Vec<EventKind> {
        events
            .iter()
            .filter(|ev| ev.index == index)
            .map(|ev| ev.kind)
            .collect()
    }

    #[test]
    fn empty_or_single_frame_has_no_events() {
        let mut tl = Timeline::default();
        assert!(derive(&tl).is_empty());
        push(&mut tl, BotBrainSnapshot::default(), 0);
        assert!(derive(&tl).is_empty());
    }

    #[test]
    fn fsm_and_leaf_and_target_changes_emit_at_the_new_index() {
        let mut tl = Timeline::default();
        push(
            &mut tl,
            BotBrainSnapshot {
                active_fsm: "World".to_owned(),
                active_leaf: "patrol".to_owned(),
                current_target: 0,
                ..Default::default()
            },
            0,
        );
        push(
            &mut tl,
            BotBrainSnapshot {
                active_fsm: "Combat".to_owned(),
                active_leaf: "engage".to_owned(),
                current_target: 42,
                ..Default::default()
            },
            100,
        );
        let events = derive(&tl);
        let at1 = kinds_at(&events, 1);
        assert!(at1.contains(&EventKind::FsmChange));
        assert!(at1.contains(&EventKind::LeafChange));
        assert!(at1.contains(&EventKind::TargetChange));
    }

    #[test]
    fn combat_edges_and_death() {
        let mut tl = Timeline::default();
        let frame = |alive: bool, in_combat: bool| BotBrainSnapshot {
            vitals: Some(Vitals {
                alive,
                in_combat,
                ..Default::default()
            }),
            ..Default::default()
        };
        push(&mut tl, frame(true, false), 0);
        push(&mut tl, frame(true, true), 100); // enter combat
        push(&mut tl, frame(false, true), 200); // death (still flagged in combat)
        push(&mut tl, frame(false, false), 300); // leave combat
        let events = derive(&tl);
        assert!(kinds_at(&events, 1).contains(&EventKind::EnterCombat));
        assert!(kinds_at(&events, 2).contains(&EventKind::Death));
        assert!(kinds_at(&events, 3).contains(&EventKind::LeaveCombat));
    }

    #[test]
    fn intention_change_emits() {
        let mut tl = Timeline::default();
        let with = |intention: &str| BotBrainSnapshot {
            bdi: Some(BdiView {
                intention: intention.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        };
        push(&mut tl, with("Patrol"), 0);
        push(&mut tl, with("Patrol"), 100); // no change
        push(&mut tl, with("Flee"), 200);
        let events = derive(&tl);
        assert!(kinds_at(&events, 1).is_empty());
        assert_eq!(kinds_at(&events, 2), vec![EventKind::IntentionChange]);
    }

    #[test]
    fn prev_and_next_event_navigate_distinct_indices() {
        let events = vec![
            TimelineEvent {
                index: 2,
                kind: EventKind::FsmChange,
            },
            TimelineEvent {
                index: 2,
                kind: EventKind::TargetChange,
            },
            TimelineEvent {
                index: 5,
                kind: EventKind::Death,
            },
        ];
        assert_eq!(next_event(&events, 0), Some(2));
        assert_eq!(next_event(&events, 2), Some(5));
        assert_eq!(next_event(&events, 5), None);
        assert_eq!(prev_event(&events, 5), Some(2));
        assert_eq!(prev_event(&events, 2), None);
        assert_eq!(prev_event(&events, 6), Some(5));
    }

    #[test]
    fn unchanged_frames_emit_nothing() {
        let mut tl = Timeline::default();
        let snap = BotBrainSnapshot {
            active_fsm: "World".to_owned(),
            ..Default::default()
        };
        push(&mut tl, snap.clone(), 0);
        push(&mut tl, snap.clone(), 100);
        push(&mut tl, snap, 200);
        assert!(derive(&tl).is_empty());
    }
}
