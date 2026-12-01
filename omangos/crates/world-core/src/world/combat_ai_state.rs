//! Per-map creature combat-AI flags, extracted from [`MapState`](super::MapState).
//!
//! The script-driven combat-behaviour flags a map keeps per creature — scripted-combat suspension,
//! melee disabled, combat-movement disabled, combat-only stealth, and combat-only root. These are
//! *independent* booleans (a creature may hold any subset at once — a scripted creature can also
//! have melee disabled), so they are packed into one [`CombatAiFlags`] value per creature keyed in a
//! single map, rather than five parallel `HashSet`s. A creature has a map entry only while it holds
//! at least one flag; the entry is dropped the moment its last flag clears (no all-false leak). The
//! AI tick and script verbs that set/read them stay on `MapState`.

use std::collections::HashMap;
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

/// The independent combat-AI flags a single creature may hold (any subset at once). All
/// script-driven, none persisted.
// A fixed set of genuinely-independent per-creature flags packed into one Copy value — the exact
// case `struct_excessive_bools` is a false positive for (the lint targets bools that should be an
// enum/state-machine; these co-occur, so an enum cannot represent them — see the module doc).
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct CombatAiFlags {
    /// In a scripted combat sequence (`SetCombatScriptStatus(true)`): normal AI is suspended — no
    /// melee swing, no chase, no spell-list / `EventAI` actions — while the script drives the
    /// creature (Renataki vanishing). The script's own `update` still runs (it un-suspends).
    scripted: bool,
    /// Melee disabled (`SetMeleeEnabled(false)`): still chases but does not swing (a caster profile
    /// or a boss holding its strike during a phase).
    melee_disabled: bool,
    /// Combat movement disabled (`SetCombatMovement(false)`): swings when a foe is in reach but never
    /// chases (a rooted-by-design or stationary boss).
    movement_disabled: bool,
    /// Stealth only matters while in combat (`SetCombatOnlyStealth(true)`): a player that loses sight
    /// of the creature mid-fight (it vanished via a smoke bomb) keeps its hostile reference instead
    /// of dropping combat, so the creature stays engaged through the stealth. Set only by a script
    /// (no DB column even upstream — `m_combatOnlyStealth`). upstream:
    /// `Creature::IsCombatOnlyStealth` gating `Player::BeforeVisibilityDestroy`'s reference drop.
    only_stealth: bool,
    /// The subset of `ai_rooted` armed `combatOnly`: the root auto-clears when the creature leaves
    /// combat. upstream: `UnitAI::m_combatOnlyRoot`.
    only_rooted: bool,
}

/// A map's per-creature combat-AI flags (all script-driven, none persisted). Only creatures holding
/// at least one flag have an entry.
#[derive(Default)]
pub(crate) struct CombatAiState {
    flags: HashMap<ObjectGuid, CombatAiFlags>,
    /// When a charm AI took over from each creature's own, for the time its clocks stood still.
    /// upstream: `CharmInfo::m_ai`, which `Creature::AI` answers first.
    own_ai_held_since: HashMap<ObjectGuid, Instant>,
}

impl CombatAiState {
    /// The flags currently held by `guid` (all-clear when it has no entry).
    fn get(&self, guid: ObjectGuid) -> CombatAiFlags {
        self.flags.get(&guid).copied().unwrap_or_default()
    }

    /// Writes `f` back for `guid`, dropping the entry entirely once every flag is clear so the map
    /// never accumulates all-false entries (the membership-set invariant the five `HashSet`s had).
    fn store(&mut self, guid: ObjectGuid, f: CombatAiFlags) {
        if f == CombatAiFlags::default() {
            self.flags.remove(&guid);
        } else {
            self.flags.insert(guid, f);
        }
    }

    pub(crate) fn is_scripted(&self, guid: ObjectGuid) -> bool {
        self.get(guid).scripted
    }

    /// Sets or clears the scripted flag; returns its previous value (matching `HashSet`'s
    /// `insert`/`remove` "was it already there" return).
    pub(crate) fn set_scripted(&mut self, guid: ObjectGuid, on: bool) -> bool {
        let mut f = self.get(guid);
        let prev = f.scripted;
        f.scripted = on;
        self.store(guid, f);
        prev
    }

    pub(crate) fn is_melee_disabled(&self, guid: ObjectGuid) -> bool {
        self.get(guid).melee_disabled
    }

    pub(crate) fn set_melee_disabled(&mut self, guid: ObjectGuid, on: bool) -> bool {
        let mut f = self.get(guid);
        let prev = f.melee_disabled;
        f.melee_disabled = on;
        self.store(guid, f);
        prev
    }

    pub(crate) fn is_movement_disabled(&self, guid: ObjectGuid) -> bool {
        self.get(guid).movement_disabled
    }

    pub(crate) fn set_movement_disabled(&mut self, guid: ObjectGuid, on: bool) -> bool {
        let mut f = self.get(guid);
        let prev = f.movement_disabled;
        f.movement_disabled = on;
        self.store(guid, f);
        prev
    }

    pub(crate) fn is_only_stealth(&self, guid: ObjectGuid) -> bool {
        self.get(guid).only_stealth
    }

    pub(crate) fn set_only_stealth(&mut self, guid: ObjectGuid, on: bool) -> bool {
        let mut f = self.get(guid);
        let prev = f.only_stealth;
        f.only_stealth = on;
        self.store(guid, f);
        prev
    }

    pub(crate) fn is_only_rooted(&self, guid: ObjectGuid) -> bool {
        self.get(guid).only_rooted
    }

    pub(crate) fn set_only_rooted(&mut self, guid: ObjectGuid, on: bool) -> bool {
        let mut f = self.get(guid);
        let prev = f.only_rooted;
        f.only_rooted = on;
        self.store(guid, f);
        prev
    }

    /// Forgets every flag for `guid` in one shot — for when a creature leaves the world for good
    /// (despawn). `combat_stop`/`clear_threat_for` already clear the four combat-scoped flags on
    /// despawn, but `only_stealth` is otherwise cleared only on respawn-init, so a creature that is
    /// *permanently* removed (a temp summon, a scripted despawn) would leave a lingering entry
    /// without this. (A respawning DB creature is reset by `init_creature_ai` instead.)
    pub(crate) fn forget(&mut self, guid: ObjectGuid) {
        self.flags.remove(&guid);
        self.own_ai_held_since.remove(&guid);
    }

    /// A charm AI took over from `guid`'s own at `now`.
    pub(crate) fn hold_own_ai(&mut self, guid: ObjectGuid, now: Instant) {
        self.own_ai_held_since.entry(guid).or_insert(now);
    }

    /// `guid`'s own AI is back at `now`: how long it was held, if it was.
    pub(crate) fn release_own_ai(&mut self, guid: ObjectGuid, now: Instant) -> Option<Duration> {
        self.own_ai_held_since
            .remove(&guid)
            .map(|since| now.saturating_duration_since(since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_flags_co_occur_and_the_entry_drops_when_the_last_clears() {
        let mut s = CombatAiState::default();
        let g = ObjectGuid::from_raw(1);

        // Independent flags co-occur on one creature; set returns the previous value.
        assert!(!s.set_scripted(g, true));
        assert!(!s.set_melee_disabled(g, true));
        assert!(s.is_scripted(g) && s.is_melee_disabled(g));
        assert_eq!(s.flags.len(), 1, "both flags share one entry");

        // Clearing one flag leaves the other and keeps the entry.
        assert!(s.set_scripted(g, false), "previous value was set");
        assert!(!s.is_scripted(g) && s.is_melee_disabled(g));
        assert_eq!(s.flags.len(), 1);

        // Clearing the last flag drops the entry — no all-false residue.
        assert!(s.set_melee_disabled(g, false));
        assert!(!s.is_melee_disabled(g));
        assert!(s.flags.is_empty(), "entry removed once every flag is clear");
    }

    #[test]
    fn forget_drops_the_whole_entry_including_a_lingering_only_stealth() {
        let mut s = CombatAiState::default();
        let g = ObjectGuid::from_raw(7);
        // only_stealth is the flag the combat-leave path does NOT clear, so on a permanent despawn
        // it would linger; forget() wipes the entry whatever flags are set.
        s.set_only_stealth(g, true);
        s.set_scripted(g, true);
        assert!(s.is_only_stealth(g) && s.is_scripted(g));
        s.forget(g);
        assert!(!s.is_only_stealth(g) && !s.is_scripted(g));
        assert!(
            s.flags.is_empty(),
            "despawn forgets the entry — no lingering only_stealth"
        );
    }

    #[test]
    fn flags_are_per_creature_and_default_is_all_clear() {
        let mut s = CombatAiState::default();
        let a = ObjectGuid::from_raw(10);
        let b = ObjectGuid::from_raw(20);
        s.set_only_rooted(a, true);
        assert!(s.is_only_rooted(a));
        assert!(!s.is_only_rooted(b), "an unset creature reads all-clear");
        assert!(!s.is_scripted(a), "unrelated flag stays clear");
    }
}
