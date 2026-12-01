//! Conditional auto-pause ("break when…"): a set of toggleable conditions that, when a freshly
//! arrived brain frame satisfies one of them, freezes the timeline so a developer can read the
//! exact frame the event happened on instead of chasing it past the live cursor.
//!
//! The matching logic lives here, pure and testable: [`Breakpoints::evaluate`] takes the previous
//! and current frame and returns the human-readable reason the first enabled, matching condition
//! fired (or `None`). The UI owns the toggles and calls `evaluate` after each pushed live frame.

use admin_proto::v1::BotBrainSnapshot;

/// The toggleable break conditions. Each is checked in field order; the first match wins.
// This is a flat UI control panel: every field is an independent user toggle, so the bool count is
// intrinsic rather than a state-machine smell.
#[expect(clippy::struct_excessive_bools)]
#[derive(Default)]
pub struct Breakpoints {
    /// Break when the bot transitions from alive to dead.
    pub on_death: bool,
    /// Break on the rising edge of combat (out of combat → in combat).
    pub on_enter_combat: bool,
    /// Break on the falling edge of combat (in combat → out of combat).
    pub on_leave_combat: bool,
    /// Break when the macro-FSM becomes exactly this label (rising edge); empty/`None` = off.
    pub fsm_equals: Option<String>,
    /// Break when health crosses below this percentage of max health (rising edge); `None` = off.
    pub hp_below_pct: Option<u8>,
    /// Break when the active BT leaf newly contains this substring; empty = off.
    pub leaf_contains: String,
    /// Break whenever the BDI intention label changes.
    pub intention_changes: bool,
    /// Break whenever the current target changes.
    pub target_changes: bool,
}

impl Breakpoints {
    /// Whether any condition is enabled (lets the UI skip the per-frame check entirely).
    pub fn any_enabled(&self) -> bool {
        self.on_death
            || self.on_enter_combat
            || self.on_leave_combat
            || self.fsm_equals.as_ref().is_some_and(|f| !f.is_empty())
            || self.hp_below_pct.is_some()
            || !self.leaf_contains.is_empty()
            || self.intention_changes
            || self.target_changes
    }

    /// Returns the reason the first enabled, matching condition fired between `prev` and `cur`, or
    /// `None` when nothing fired.
    pub fn evaluate(&self, prev: &BotBrainSnapshot, cur: &BotBrainSnapshot) -> Option<String> {
        if self.on_death && !is_dead(prev) && is_dead(cur) {
            return Some("died".to_owned());
        }
        if self.on_enter_combat && combat_edge(prev, cur) == Some(true) {
            return Some("entered combat".to_owned());
        }
        if self.on_leave_combat && combat_edge(prev, cur) == Some(false) {
            return Some("left combat".to_owned());
        }
        if let Some(target) = self.fsm_equals.as_ref().filter(|f| !f.is_empty())
            && cur.active_fsm == *target
            && prev.active_fsm != *target
        {
            return Some(format!("FSM = {target}"));
        }
        if let Some(pct) = self.hp_below_pct
            && !hp_below(prev, pct)
            && hp_below(cur, pct)
        {
            return Some(format!("HP < {pct}%"));
        }
        if !self.leaf_contains.is_empty()
            && cur.active_leaf.contains(&self.leaf_contains)
            && !prev.active_leaf.contains(&self.leaf_contains)
        {
            return Some(format!("leaf matches \"{}\"", self.leaf_contains));
        }
        if self.intention_changes {
            let before = intention(prev);
            let after = intention(cur);
            if before != after {
                return Some(format!("intention → {after}"));
            }
        }
        if self.target_changes && prev.current_target != cur.current_target {
            return Some("target changed".to_owned());
        }
        None
    }
}

/// Whether a snapshot reports the bot as dead: vitals say not-alive, or the macro-FSM is `Dead`.
fn is_dead(snapshot: &BotBrainSnapshot) -> bool {
    if let Some(vitals) = &snapshot.vitals
        && !vitals.alive
    {
        return true;
    }
    snapshot.active_fsm == "Dead"
}

/// The combat-state transition between two frames: `Some(true)` on entering combat, `Some(false)`
/// on leaving, `None` when there was no edge (or vitals were absent on either side).
fn combat_edge(prev: &BotBrainSnapshot, cur: &BotBrainSnapshot) -> Option<bool> {
    let before = prev.vitals.as_ref()?.in_combat;
    let after = cur.vitals.as_ref()?.in_combat;
    if before == after { None } else { Some(after) }
}

/// Whether the snapshot's health is strictly below `pct`% of its max. Absent vitals or a zero max
/// (unknown) count as not-below so a missing section never trips the breakpoint.
fn hp_below(snapshot: &BotBrainSnapshot, pct: u8) -> bool {
    let Some(vitals) = &snapshot.vitals else {
        return false;
    };
    if vitals.max_health == 0 {
        return false;
    }
    // Integer cross-multiply avoids float casts: health/max < pct/100  ⇔  health*100 < pct*max.
    u64::from(vitals.health) * 100 < u64::from(pct) * u64::from(vitals.max_health)
}

/// The BDI intention label, or the empty string when the BDI section was not reported.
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

    fn vitals(alive: bool, in_combat: bool, health: u32, max_health: u32) -> Vitals {
        Vitals {
            alive,
            in_combat,
            health,
            max_health,
            ..Default::default()
        }
    }

    #[test]
    fn on_death_fires_on_alive_to_dead_edge() {
        let bp = Breakpoints {
            on_death: true,
            ..Default::default()
        };
        let prev = BotBrainSnapshot {
            vitals: Some(vitals(true, false, 100, 100)),
            ..Default::default()
        };
        let cur = BotBrainSnapshot {
            vitals: Some(vitals(false, false, 0, 100)),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&prev, &cur).as_deref(), Some("died"));
        // No edge when already dead.
        assert_eq!(bp.evaluate(&cur, &cur), None);
    }

    #[test]
    fn on_death_via_fsm_label() {
        let bp = Breakpoints {
            on_death: true,
            ..Default::default()
        };
        let prev = BotBrainSnapshot {
            active_fsm: "World".to_owned(),
            ..Default::default()
        };
        let cur = BotBrainSnapshot {
            active_fsm: "Dead".to_owned(),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&prev, &cur).as_deref(), Some("died"));
    }

    #[test]
    fn enter_and_leave_combat_edges() {
        let enter = Breakpoints {
            on_enter_combat: true,
            ..Default::default()
        };
        let leave = Breakpoints {
            on_leave_combat: true,
            ..Default::default()
        };
        let calm = BotBrainSnapshot {
            vitals: Some(vitals(true, false, 100, 100)),
            ..Default::default()
        };
        let fight = BotBrainSnapshot {
            vitals: Some(vitals(true, true, 100, 100)),
            ..Default::default()
        };
        assert_eq!(
            enter.evaluate(&calm, &fight).as_deref(),
            Some("entered combat")
        );
        assert_eq!(enter.evaluate(&fight, &calm), None);
        assert_eq!(
            leave.evaluate(&fight, &calm).as_deref(),
            Some("left combat")
        );
        assert_eq!(leave.evaluate(&calm, &fight), None);
    }

    #[test]
    fn fsm_equals_fires_on_entering_the_named_state() {
        let bp = Breakpoints {
            fsm_equals: Some("Combat".to_owned()),
            ..Default::default()
        };
        let prev = BotBrainSnapshot {
            active_fsm: "World".to_owned(),
            ..Default::default()
        };
        let cur = BotBrainSnapshot {
            active_fsm: "Combat".to_owned(),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&prev, &cur).as_deref(), Some("FSM = Combat"));
        // Already in the state: no re-fire.
        assert_eq!(bp.evaluate(&cur, &cur), None);
    }

    #[test]
    fn hp_below_fires_on_crossing_the_threshold() {
        let bp = Breakpoints {
            hp_below_pct: Some(20),
            ..Default::default()
        };
        let healthy = BotBrainSnapshot {
            vitals: Some(vitals(true, true, 50, 100)),
            ..Default::default()
        };
        let hurt = BotBrainSnapshot {
            vitals: Some(vitals(true, true, 15, 100)),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&healthy, &hurt).as_deref(), Some("HP < 20%"));
        // Still below but no fresh crossing.
        assert_eq!(bp.evaluate(&hurt, &hurt), None);
        // Exactly at threshold is not below.
        let at = BotBrainSnapshot {
            vitals: Some(vitals(true, true, 20, 100)),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&healthy, &at), None);
    }

    #[test]
    fn leaf_contains_matches_a_substring_on_the_rising_edge() {
        let bp = Breakpoints {
            leaf_contains: "flee".to_owned(),
            ..Default::default()
        };
        let prev = BotBrainSnapshot {
            active_leaf: "engage".to_owned(),
            ..Default::default()
        };
        let cur = BotBrainSnapshot {
            active_leaf: "flee_to_safety".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            bp.evaluate(&prev, &cur).as_deref(),
            Some("leaf matches \"flee\"")
        );
        assert_eq!(bp.evaluate(&cur, &cur), None);
    }

    #[test]
    fn intention_change_reports_the_new_value() {
        let bp = Breakpoints {
            intention_changes: true,
            ..Default::default()
        };
        let with = |intention: &str| BotBrainSnapshot {
            bdi: Some(BdiView {
                intention: intention.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            bp.evaluate(&with("Patrol"), &with("Flee")).as_deref(),
            Some("intention → Flee")
        );
        assert_eq!(bp.evaluate(&with("Flee"), &with("Flee")), None);
    }

    #[test]
    fn target_change_fires_on_a_new_target() {
        let bp = Breakpoints {
            target_changes: true,
            ..Default::default()
        };
        let a = BotBrainSnapshot {
            current_target: 1,
            ..Default::default()
        };
        let b = BotBrainSnapshot {
            current_target: 2,
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&a, &b).as_deref(), Some("target changed"));
        assert_eq!(bp.evaluate(&a, &a), None);
    }

    #[test]
    fn first_enabled_match_wins_in_field_order() {
        // Both death and combat-leave are true on this frame; death is checked first.
        let bp = Breakpoints {
            on_death: true,
            on_leave_combat: true,
            ..Default::default()
        };
        let prev = BotBrainSnapshot {
            vitals: Some(vitals(true, true, 100, 100)),
            ..Default::default()
        };
        let cur = BotBrainSnapshot {
            vitals: Some(vitals(false, false, 0, 100)),
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&prev, &cur).as_deref(), Some("died"));
    }

    #[test]
    fn nothing_fires_when_no_condition_enabled() {
        let bp = Breakpoints::default();
        assert!(!bp.any_enabled());
        let prev = BotBrainSnapshot::default();
        let cur = BotBrainSnapshot {
            current_target: 99,
            ..Default::default()
        };
        assert_eq!(bp.evaluate(&prev, &cur), None);
    }
}
