//! The Eastern Kingdoms continent map script: cross-script shared state for map 0's scripted
//! world events. Only the data slots consumed by ported scripts are implemented; the
//! C++ original's other slots (the Stranglethorn Fever waves, the King Wrynn court NPCs, …) land
//! here as their gating engine pieces and scripts arrive.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/world_eastern_kingdoms.cpp`
//! [`world_map_eastern_kingdoms`].
//!
//! # What is ported
//!
//! - **Gurubashi Arena → Short John Mithril's stroll**: when game event 16 (the Gurubashi Arena
//!   Booty Run) starts, Short John Mithril (14508) walks his `creature_movement_template` path
//!   around the arena. upstream: `OnEventHappened` → `MoveWaypoint()`.
//! - **Stranglethorn Bloodscalp worldstate randomization** (`OnCreatureGroupDespawn`'s `9900`–`9903`
//!   arms): when a worldstate-gated Bloodscalp spawn group wipes out, its gate worldstate
//!   (`WORLD_STATE_CUSTOM_STV_GRP_0{1,2}` = 330001/330002) is re-rolled to a random 0/1 so a
//!   different wave becomes eligible next. The per-map worldstate `VariableManager` + live
//!   `spawn_group` worldstate-condition gating drive the eligibility. upstream:
//!   `OnCreatureGroupDespawn` → `GetVariableManager().SetVariable(id, urand(0, 1))`.
//!
//! # What is *not* ported (and why)
//!
//! - **Stranglethorn Fever waves** (`OnCreatureGroupDespawn`'s `STV_FEVER_GROUP_0{1,2,3}` arms +
//!   `HandleSTVFeverEvent`): data-blocked. The spawn-group rows 18011–18013 are absent from
//!   1.12 classic-db, and `vanilla.creature` has no `stringid` column, so the
//!   `GetCreatures("STV_WITCH_DOCTOR_UNBAGWA")` lookup the event drives off has no data to act on.
//! - **The `Initialize` worldstate seed** (the constructor's `SetVariable(.., urand(0, 1))`): the
//!   map-script surface has no constructor-time effect channel (effects only drain after a hook), so
//!   the *initial* 0/1 seed is not emitted; the worldstate variables default to 0 until the first
//!   group wipe re-rolls them. Faithful steady-state behaviour; only the very first roll differs.

use rand::Rng as _;
use shared::ObjectGuid;
use world_core::scripts::{ENCOUNTER_NOT_STARTED, MapEffect, MapScript};

use crate::world_scripts::scourge_invasion::NPC_NECROPOLIS_HEALTH;

/// Short John Mithril. upstream: `world_eastern_kingdoms.h` `NPC_SHORT_JOHN_MITHRIL`.
const NPC_SHORT_JOHN_MITHRIL: u32 = 14508;

/// The Gurubashi Arena Booty Run game event. upstream: `WorldState.h`
/// `GAME_EVENT_GURUBASHI_ARENA`.
const GAME_EVENT_GURUBASHI_ARENA: u16 = 16;

/// The worldstate the first Bloodscalp wave group is gated on. upstream: `WorldStateDefines.h`
/// `WORLD_STATE_CUSTOM_STV_GRP_01 = 330001`.
const WORLD_STATE_STV_GRP_01: i32 = 330_001;
/// The worldstate the second Bloodscalp wave group is gated on. upstream: `WorldStateDefines.h`
/// `WORLD_STATE_CUSTOM_STV_GRP_02 = 330002`.
const WORLD_STATE_STV_GRP_02: i32 = 330_002;

/// upstream: `world_map_eastern_kingdoms` (`ScriptedMap` for map 0).
///
/// Holds only the actor guids a live behaviour consumes. The single stored slot is Short John
/// Mithril, walked around the Gurubashi Arena when its booty-run event opens.
#[derive(Default)]
pub struct WorldMapEasternKingdoms {
    /// Short John Mithril's guid, learned on spawn. upstream: the `m_npcEntryGuidStore` slot for
    /// `NPC_SHORT_JOHN_MITHRIL`.
    short_john_mithril: Option<ObjectGuid>,
    /// Every Scourge Invasion necropolis (its `NPC_NECROPOLIS_HEALTH` hub) created on the continent,
    /// for a Necrotic Shard to look for a living one near it. A dead or despawned necropolis stays
    /// listed — the shard's own `IsAlive` test is what skips it — see `UPSTREAM_BUGS.md` (A necropolis
    /// death never leaves the continent's necropolis list). upstream: the
    /// `m_npcEntryGuidCollection[NPC_NECROPOLIS_HEALTH]` push in `OnCreatureCreate`.
    necropoli: Vec<ObjectGuid>,
    /// Effects queued by the most recent hook, drained by [`take_effects`](MapScript::take_effects).
    pending: Vec<MapEffect>,
}

impl MapScript for WorldMapEasternKingdoms {
    // The EK continent map has no scripted data slots (upstream's `SetData`/`GetData` are no-ops):
    // its behaviour is driven entirely by the spawn/event hooks.
    fn set_data(&mut self, _kind: u32, _value: u32) {}

    fn get_data(&self, _kind: u32) -> u32 {
        ENCOUNTER_NOT_STARTED
    }

    fn on_creature_create(
        &mut self,
        entry: u32,
        guid: ObjectGuid,
        _position: world_core::entities::Position,
    ) {
        // Remember Short John Mithril, whose Gurubashi Arena stroll the event hook drives, and
        // collect the Scourge Invasion necropoli the Necrotic Shards check their camp against. The
        // C++ also stores the King Wrynn court NPCs (quest 6403), but no live behaviour here
        // consumes those guids, so — like the Kalimdor twin — we store only the slots a ported
        // script reaches. upstream: `OnCreatureCreate`.
        if entry == NPC_SHORT_JOHN_MITHRIL {
            self.short_john_mithril = Some(guid);
        }
        if entry == NPC_NECROPOLIS_HEALTH && !self.necropoli.contains(&guid) {
            self.necropoli.push(guid);
        }
    }

    fn select_guids(&self, kind: u32) -> Vec<ObjectGuid> {
        // upstream: `GetCreatureGuidVectorFromStorage(NPC_NECROPOLIS_HEALTH, …)`.
        if kind == NPC_NECROPOLIS_HEALTH {
            self.necropoli.clone()
        } else {
            Vec::new()
        }
    }

    fn on_event_happened(&mut self, event_id: u16, activate: bool, _resume: bool) {
        // The Gurubashi Arena Booty Run opens: send Short John Mithril walking his waypoint path
        // around the arena. upstream: `OnEventHappened` → `MoveWaypoint()`.
        if event_id == GAME_EVENT_GURUBASHI_ARENA
            && activate
            && let Some(guid) = self.short_john_mithril
        {
            self.pending.push(MapEffect::CreatureMoveWaypoint { guid });
        }
    }

    fn on_creature_group_despawn(&mut self, _group_id: u32, worldstate_condition: u32) {
        // A worldstate-gated Bloodscalp wave wiped out: re-roll its gate so a different wave is
        // eligible next. upstream: `OnCreatureGroupDespawn`'s `WorldStateCondition` switch
        // (9900/9901 → GRP_01, 9902/9903 → GRP_02) → `SetVariable(id, urand(0, 1))`. The Fever-wave
        // `GetGroupId()` arm is data-blocked (groups 18011–18013 absent), so only the worldstate
        // re-roll fires here.
        let id = match worldstate_condition {
            9900 | 9901 => WORLD_STATE_STV_GRP_01,
            9902 | 9903 => WORLD_STATE_STV_GRP_02,
            _ => return,
        };
        // upstream: `urand(0, 1)` — a fresh coin flip per wipe.
        let value = i32::from(rand::rng().random_bool(0.5));
        self.pending
            .push(MapEffect::SetWorldStateVariable { id, value });
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::{MapEffect, MapScript};

    use super::{
        GAME_EVENT_GURUBASHI_ARENA, NPC_SHORT_JOHN_MITHRIL, WORLD_STATE_STV_GRP_01,
        WORLD_STATE_STV_GRP_02, WorldMapEasternKingdoms,
    };

    /// Map 0 (Eastern Kingdoms), at the Gurubashi Arena. The position is incidental — the EK map
    /// script keys only off the entry — so an arena-ish coordinate suffices.
    fn arena_position() -> Position {
        Position {
            map: 0,
            zone: 33,
            x: -13245.0,
            y: 207.0,
            z: 31.0,
            orientation: 0.0,
        }
    }

    fn spawn_short_john(map: &mut WorldMapEasternKingdoms) -> ObjectGuid {
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_SHORT_JOHN_MITHRIL, 636);
        map.on_creature_create(NPC_SHORT_JOHN_MITHRIL, guid, arena_position());
        guid
    }

    #[test]
    fn arena_event_walks_short_john_along_his_path() {
        // Arrange
        let mut map = WorldMapEasternKingdoms::default();
        let guid = spawn_short_john(&mut map);

        // Act
        map.on_event_happened(GAME_EVENT_GURUBASHI_ARENA, true, false);

        // Assert
        assert_eq!(
            map.take_effects(),
            vec![MapEffect::CreatureMoveWaypoint { guid }]
        );
    }

    #[test]
    fn arena_event_deactivating_does_not_move_short_john() {
        // Arrange
        let mut map = WorldMapEasternKingdoms::default();
        spawn_short_john(&mut map);

        // Act: the event ending must not re-walk him.
        map.on_event_happened(GAME_EVENT_GURUBASHI_ARENA, false, false);

        // Assert
        assert!(map.take_effects().is_empty());
    }

    #[test]
    fn unknown_event_is_ignored() {
        // Arrange
        let mut map = WorldMapEasternKingdoms::default();
        spawn_short_john(&mut map);

        // Act
        map.on_event_happened(GAME_EVENT_GURUBASHI_ARENA + 1, true, false);

        // Assert
        assert!(map.take_effects().is_empty());
    }

    #[test]
    fn arena_event_without_short_john_present_is_a_no_op() {
        // Arrange: the event fires before (or after) Short John Mithril is on the map.
        let mut map = WorldMapEasternKingdoms::default();

        // Act
        map.on_event_happened(GAME_EVENT_GURUBASHI_ARENA, true, false);

        // Assert
        assert!(map.take_effects().is_empty());
    }

    /// Extracts the single worldstate-write a despawn re-roll queued, asserting its id and that the
    /// rolled value is a faithful coin flip (0 or 1).
    fn rerolled_worldstate(map: &mut WorldMapEasternKingdoms) -> (i32, i32) {
        match map.take_effects().as_slice() {
            [MapEffect::SetWorldStateVariable { id, value }] => {
                assert!(*value == 0 || *value == 1, "urand(0, 1) must be 0 or 1");
                (*id, *value)
            }
            other => panic!("expected exactly one SetWorldStateVariable, got {other:?}"),
        }
    }

    #[test]
    fn first_bloodscalp_group_wipe_rerolls_grp_01() {
        // Arrange
        let mut map = WorldMapEasternKingdoms::default();

        // Act: a group gated on condition 9900 (or 9901) wipes out.
        map.on_creature_group_despawn(42, 9900);

        // Assert
        let (id, _value) = rerolled_worldstate(&mut map);
        assert_eq!(id, WORLD_STATE_STV_GRP_01);
    }

    #[test]
    fn second_bloodscalp_group_wipe_rerolls_grp_02() {
        // Arrange
        let mut map = WorldMapEasternKingdoms::default();

        // Act: a group gated on condition 9903 wipes out.
        map.on_creature_group_despawn(7, 9903);

        // Assert
        let (id, _value) = rerolled_worldstate(&mut map);
        assert_eq!(id, WORLD_STATE_STV_GRP_02);
    }

    #[test]
    fn ungated_group_wipe_rerolls_nothing() {
        // Arrange / Act: a group with a condition the script does not key off wipes out.
        let mut map = WorldMapEasternKingdoms::default();
        map.on_creature_group_despawn(99, 0);

        // Assert
        assert!(map.take_effects().is_empty());
    }
}
