//! Dungeon-encounter completion: the kill/cast credits that flip a boss-encounter bit in a
//! persistent raid's encounters-mask, and the encounter-id → (map, bit) lookup that
//! `CONDITION_COMPLETED_ENCOUNTER` reads.
//!
//! Vanilla has no `DungeonEncounter.dbc`; CMaNGOS classic ships the data server-side in
//! `instance_dungeon_encounters` (the encounter definitions: id, map, bit index) and
//! `instance_encounters` (the kill/cast credit that completes each). The mask itself is per-instance
//! state on the map task, persisted in `instance.encounters_mask`.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp (`LoadInstanceEncounters`),
//! `DungeonPersistentState::UpdateEncounterState` / `GetCompletedEncountersMask`.

use std::collections::HashMap;

use db::PgPool;

/// A boss encounter is completed by killing its credit creature. upstream: `EncounterCreditType`.
pub const CREDIT_KILL_CREATURE: u8 = 0;
/// A boss encounter is completed by a credit spell being cast. upstream: `EncounterCreditType`.
pub const CREDIT_CAST_SPELL: u8 = 1;
/// A boss encounter is completed by its instance script. upstream: `EncounterCreditType`.
pub const CREDIT_SCRIPT: u8 = 2;

/// Whether an `instance_encounters` credit survives load: a kill credit must name an existing
/// creature template, a cast credit a spell present in the spell store (upstream silently skips
/// the rest: "skip spells that aren't in dbc for now"), a script credit is always kept, and any
/// other credit type is rejected.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadInstanceEncounters`]
fn credit_is_valid(
    credit_type: u8,
    credit_entry: u32,
    spell_exists: &dyn Fn(u32) -> bool,
    creature_exists: &dyn Fn(u32) -> bool,
) -> bool {
    match credit_type {
        CREDIT_KILL_CREATURE => creature_exists(credit_entry),
        CREDIT_CAST_SPELL => spell_exists(credit_entry),
        CREDIT_SCRIPT => true,
        _ => false,
    }
}

/// One dungeon-encounter definition (`instance_dungeon_encounters`).
#[derive(Clone, Copy)]
struct Encounter {
    /// The map the encounter belongs to (the condition and credit both verify it).
    map_id: u32,
    /// The bit this encounter occupies in the completed-encounters mask.
    index: u8,
}

/// Every dungeon encounter, indexed both by its completion credit and by its own id.
#[derive(Default)]
pub struct EncounterStore {
    /// `(creditType, creditEntry)` → the encounters that credit completes.
    credits: HashMap<(u8, u32), Vec<Encounter>>,
    /// `instance_dungeon_encounters.id` → its definition (the `CONDITION_COMPLETED_ENCOUNTER` lookup).
    by_id: HashMap<u32, Encounter>,
}

impl EncounterStore {
    /// An empty store: nothing ever completes, no encounter is known.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Adds one encounter (`id`, at mask bit `index` on `map_id`) completed by the credit
    /// `(credit_type, credit_entry)` — a fixture's stand-in for one joined `load` row.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_credit(
        mut self,
        id: u32,
        map_id: u32,
        index: u8,
        credit_type: u8,
        credit_entry: u32,
    ) -> Self {
        let encounter = Encounter { map_id, index };
        self.by_id.insert(id, encounter);
        self.credits
            .entry((credit_type, credit_entry))
            .or_default()
            .push(encounter);
        self
    }

    /// Loads `instance_encounters` joined to `instance_dungeon_encounters`. A row whose encounter
    /// index does not fit a 32-bit mask is skipped (vanilla's max index is well under 32), and a
    /// credit that fails [`credit_is_valid`] (a missing creature or spell, an unknown credit type)
    /// is not registered. `spell_exists` answers whether a spell id is in the spell store.
    ///
    /// upstream: `ObjectMgr::LoadInstanceEncounters`.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    pub async fn load(
        pool: &PgPool,
        spell_exists: &(dyn Fn(u32) -> bool + Sync),
    ) -> Result<Self, sqlx::Error> {
        let creature_entries = crate::conditions::creature_template_entries(pool).await?;
        let creature_exists = |entry: u32| creature_entries.contains(&entry);
        let mut store = Self::default();
        for row in sqlx::query!(
            "SELECT ide.id, ide.mapid, ide.encounterindex, ie.credittype, ie.creditentry \
             FROM vanilla.instance_encounters ie \
             JOIN vanilla.instance_dungeon_encounters ide ON ide.id = ie.entry"
        )
        .fetch_all(pool)
        .await?
        {
            let (Ok(id), Ok(map_id), Ok(index)) = (
                u32::try_from(row.id),
                u32::try_from(row.mapid),
                u8::try_from(row.encounterindex),
            ) else {
                continue;
            };
            if index >= 32 {
                continue;
            }
            let encounter = Encounter { map_id, index };
            store.by_id.entry(id).or_insert(encounter);
            let (Ok(credit_type), Ok(credit_entry)) =
                (u8::try_from(row.credittype), u32::try_from(row.creditentry))
            else {
                continue;
            };
            store.add_credit(
                encounter,
                credit_type,
                credit_entry,
                spell_exists,
                &creature_exists,
            );
        }
        Ok(store)
    }

    /// Registers one encounter's completion credit, unless [`credit_is_valid`] rejects it.
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadInstanceEncounters`]
    fn add_credit(
        &mut self,
        encounter: Encounter,
        credit_type: u8,
        credit_entry: u32,
        spell_exists: &dyn Fn(u32) -> bool,
        creature_exists: &dyn Fn(u32) -> bool,
    ) {
        if !credit_is_valid(credit_type, credit_entry, spell_exists, creature_exists) {
            return;
        }
        self.credits
            .entry((credit_type, credit_entry))
            .or_default()
            .push(encounter);
    }

    /// The mask bits a kill/cast credit completes on `map_id` (0 if none). Joined with the running
    /// mask, this flips the freshly-completed encounters on a boss death.
    /// upstream: `DungeonPersistentState::UpdateEncounterState`.
    #[must_use]
    pub fn completed_bits(&self, credit_type: u8, credit_entry: u32, map_id: u32) -> u32 {
        self.credits
            .get(&(credit_type, credit_entry))
            .map_or(0, |list| {
                list.iter()
                    .filter(|enc| enc.map_id == map_id)
                    .fold(0, |mask, enc| mask | (1 << enc.index))
            })
    }

    /// The mask bit for an encounter id on `map_id`, or `None` when the id is unknown or defined on a
    /// different map (`CONDITION_COMPLETED_ENCOUNTER` then fails, as upstream logs and rejects).
    /// upstream: the condition's `DungeonEncounterEntry` lookup + `mapId == map->GetId()` guard.
    #[must_use]
    pub fn bit_for_id(&self, id: u32, map_id: u32) -> Option<u32> {
        self.by_id
            .get(&id)
            .filter(|enc| enc.map_id == map_id)
            .map(|enc| 1 << enc.index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> EncounterStore {
        // AQ40 (map 531): Twin Emperors (id 715, bit 6) killed by creature 15275.
        let twins = Encounter {
            map_id: 531,
            index: 6,
        };
        let mut store = EncounterStore::default();
        store.by_id.insert(715, twins);
        store
            .credits
            .insert((CREDIT_KILL_CREATURE, 15275), vec![twins]);
        store
    }

    #[test]
    fn a_kill_credit_yields_its_encounter_bit_on_the_right_map() {
        // Arrange
        let store = store();

        // Act / Assert: the credit lights bit 6 on map 531, nothing on another map.
        assert_eq!(
            store.completed_bits(CREDIT_KILL_CREATURE, 15275, 531),
            1 << 6
        );
        assert_eq!(store.completed_bits(CREDIT_KILL_CREATURE, 15275, 409), 0);
        assert_eq!(store.completed_bits(CREDIT_CAST_SPELL, 15275, 531), 0);
    }

    #[test]
    fn a_credit_naming_a_missing_spell_or_creature_or_an_unknown_type_is_not_registered() {
        // Arrange: spell 100 and creature 15275 exist; spell 200 and creature 9 do not.
        let enc = Encounter {
            map_id: 531,
            index: 3,
        };
        let spell_exists = |id: u32| id == 100;
        let creature_exists = |id: u32| id == 15275;
        let mut store = EncounterStore::default();

        // Act
        for (credit_type, entry) in [
            (CREDIT_CAST_SPELL, 100),
            (CREDIT_CAST_SPELL, 200),
            (CREDIT_KILL_CREATURE, 15275),
            (CREDIT_KILL_CREATURE, 9),
            (CREDIT_SCRIPT, 77),
            (7, 77),
        ] {
            store.add_credit(enc, credit_type, entry, &spell_exists, &creature_exists);
        }

        // Assert: only the existing spell, the existing creature and the script credit land.
        assert_eq!(store.completed_bits(CREDIT_CAST_SPELL, 100, 531), 1 << 3);
        assert_eq!(store.completed_bits(CREDIT_CAST_SPELL, 200, 531), 0);
        assert_eq!(
            store.completed_bits(CREDIT_KILL_CREATURE, 15275, 531),
            1 << 3
        );
        assert_eq!(store.completed_bits(CREDIT_KILL_CREATURE, 9, 531), 0);
        assert_eq!(store.completed_bits(CREDIT_SCRIPT, 77, 531), 1 << 3);
        assert_eq!(store.completed_bits(7, 77, 531), 0);
        assert_eq!(store.credits.len(), 3);
    }

    #[test]
    fn an_encounter_id_maps_to_its_bit_only_on_its_own_map() {
        // Arrange
        let store = store();

        // Act / Assert
        assert_eq!(store.bit_for_id(715, 531), Some(1 << 6));
        assert_eq!(store.bit_for_id(715, 409), None);
        assert_eq!(store.bit_for_id(999, 531), None);
    }
}
