//! Onyxia's Lair instance script (map 249). The instance-side minion bookkeeping for the Onyxia
//! encounter:
//!
//! - **Onyxian Warders** killed before the fight are tracked and *respawned* when Onyxia engages
//!   (so a raid cannot clear the guards then pull on an empty floor), and *despawned* again when the
//!   fight ends or wipes;
//! - a **whelp spawner** gameobject (placed during the air phase) summons an Onyxian Whelp at its
//!   position.
//!
//! The fight that drives these slots — `boss_onyxia` — calls `SetData(TYPE_ONYXIA, …)`. Onyxia's
//! own encounter state is not persisted (the upstream script saves nothing).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/onyxias_lair/`
//! [`instance_onyxias_lair`].

use shared::ObjectGuid;
use world_core::scripts::{
    ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, MapEffect,
    MapScript,
};

/// The Onyxia encounter slot. upstream: `TYPE_ONYXIA`. (`DATA_LIFTOFF` = 4, the air-phase signal,
/// arrives here from the boss AI but needs no special handling instance-side.)
pub const TYPE_ONYXIA: u32 = 0;

/// The Onyxian Whelp summoned by a spawner. upstream: `NPC_ONYXIA_WHELP`.
const NPC_ONYXIA_WHELP: u32 = 11262;
/// The Onyxian Warders respawned for the fight. upstream: `NPC_ONYXIAN_WARDER`.
const NPC_ONYXIAN_WARDER: u32 = 12129;
/// The whelp-spawner gameobject placed during the air phase. upstream: `GO_WHELP_SPAWNER`.
const GO_WHELP_SPAWNER: u32 = 176_510;

/// A summoned whelp lives one minute out of combat. upstream: the `MINUTE * IN_MILLISECONDS`
/// `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` argument.
const WHELP_DESPAWN_MS: u32 = 60_000;

/// upstream: `instance_onyxias_lair` (`InstanceData` for map 249).
#[derive(Default)]
pub struct InstanceOnyxiasLair {
    /// The Onyxia slot state. upstream: `m_uiEncounter`.
    encounter: u32,
    /// Warders killed pre-pull, respawned for the fight and despawned after. upstream:
    /// `m_lWarderGUIDList`.
    dead_warders: Vec<ObjectGuid>,
    /// Effects queued for the map to apply. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

/// The air-phase signal Onyxia's own AI writes into the encounter slot. Every value at or above it
/// means the fight is under way just as surely as `IN_PROGRESS` does, which is why upstream's
/// in-progress test is a `>=` and not an equality. upstream: `DATA_LIFTOFF` (`onyxias_lair.h`).
const DATA_LIFTOFF: u32 = 4;

impl MapScript for InstanceOnyxiasLair {
    /// upstream: `instance_onyxias_lair::IsEncounterInProgress` —
    /// `m_uiEncounter == IN_PROGRESS || m_uiEncounter >= DATA_LIFTOFF`.
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter == ENCOUNTER_IN_PROGRESS || self.encounter >= DATA_LIFTOFF
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        if kind != TYPE_ONYXIA {
            return;
        }
        self.encounter = value;
        match value {
            // upstream: the fight starting brings the killed warders back.
            ENCOUNTER_IN_PROGRESS => {
                for &warder in &self.dead_warders {
                    self.pending.push(MapEffect::RespawnCreature(warder));
                }
            }
            // upstream: a wipe or kill despawns the warders that were respawned for the fight.
            ENCOUNTER_FAIL | ENCOUNTER_DONE => {
                for &warder in &self.dead_warders {
                    self.pending.push(MapEffect::ForcedDespawnCreature(warder));
                }
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        if kind == TYPE_ONYXIA {
            self.encounter
        } else {
            ENCOUNTER_NOT_STARTED
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath — remember each dead warder so the pull can respawn it.
        if entry == NPC_ONYXIAN_WARDER {
            self.dead_warders.push(guid);
        }
    }

    fn on_object_create(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnObjectCreate — the spawner conjures a whelp at its position (the trigger does
        // the summoning upstream; the placement is identical).
        if entry == GO_WHELP_SPAWNER {
            self.pending.push(MapEffect::SummonCreatureAtObject {
                object: guid,
                entry: NPC_ONYXIA_WHELP,
                despawn_ms: WHELP_DESPAWN_MS,
            });
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }

    fn persisted_state(&self) -> Option<Vec<u32>> {
        Some(vec![self.encounter])
    }

    fn restore_state(&mut self, slots: &[u32]) {
        self.encounter = slots.first().copied().unwrap_or(ENCOUNTER_NOT_STARTED);
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, MapEffect, MapScript,
        decode_instance_data, encode_instance_data,
    };

    use super::{GO_WHELP_SPAWNER, InstanceOnyxiasLair, NPC_ONYXIAN_WARDER, TYPE_ONYXIA};

    fn warder_guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_ONYXIAN_WARDER, counter)
    }

    #[test]
    fn killed_warders_respawn_on_pull_and_despawn_on_kill() {
        // Arrange: two warders killed before the pull.
        let mut instance = InstanceOnyxiasLair::default();
        let (a, b) = (warder_guid(1), warder_guid(2));
        instance.on_creature_death(NPC_ONYXIAN_WARDER, a);
        instance.on_creature_death(NPC_ONYXIAN_WARDER, b);

        // Act: Onyxia engages, then dies.
        instance.set_data(TYPE_ONYXIA, ENCOUNTER_IN_PROGRESS);
        let on_pull = instance.take_effects();
        instance.set_data(TYPE_ONYXIA, ENCOUNTER_DONE);
        let on_kill = instance.take_effects();

        // Assert
        assert_eq!(
            on_pull,
            vec![MapEffect::RespawnCreature(a), MapEffect::RespawnCreature(b),]
        );
        assert_eq!(
            on_kill,
            vec![
                MapEffect::ForcedDespawnCreature(a),
                MapEffect::ForcedDespawnCreature(b),
            ]
        );
    }

    #[test]
    fn whelp_spawner_summons_a_whelp_at_its_position() {
        // Arrange
        let mut instance = InstanceOnyxiasLair::default();
        let spawner =
            ObjectGuid::from_high_entry_counter(HighGuid::GameObject, GO_WHELP_SPAWNER, 9);

        // Act
        instance.on_object_create(GO_WHELP_SPAWNER, spawner);

        // Assert
        assert!(matches!(
            instance.take_effects().as_slice(),
            [MapEffect::SummonCreatureAtObject { object, entry, .. }]
                if *object == spawner && *entry == super::NPC_ONYXIA_WHELP
        ));
    }

    #[test]
    fn liftoff_value_is_recorded_without_special_handling() {
        // Arrange / Act: DATA_LIFTOFF (4) arrives from the boss AI.
        let mut instance = InstanceOnyxiasLair::default();
        instance.set_data(TYPE_ONYXIA, 4);

        // Assert
        assert_eq!(instance.get_data(TYPE_ONYXIA), 4);
    }

    /// The slot Rust persists (a superset — the upstream script saves nothing) must not bring a
    /// running fight back: the save/load round trip coerces `IN_PROGRESS` to `NOT_STARTED` in
    /// `decode_instance_data`, which is what feeds every `restore_state`. upstream: an unsaved
    /// `instance_onyxias_lair` always starts at `Initialize`'s `m_uiEncounter = NOT_STARTED`.
    #[test]
    fn a_crash_mid_fight_restores_the_slot_as_not_started() {
        // Arrange — Onyxia is engaged when the server stops.
        let mut instance = InstanceOnyxiasLair::default();
        instance.set_data(TYPE_ONYXIA, ENCOUNTER_IN_PROGRESS);
        let saved = encode_instance_data(
            &instance
                .persisted_state()
                .expect("onyxia's lair persists its encounter slot"),
        );

        // Act — the instance is recreated from `instance.data` after the restart.
        let mut restored = InstanceOnyxiasLair::default();
        restored.restore_state(&decode_instance_data(&saved));

        // Assert — the fight is startable again.
        assert_eq!(restored.get_data(TYPE_ONYXIA), ENCOUNTER_NOT_STARTED);
    }
}
