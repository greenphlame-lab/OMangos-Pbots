//! `WorldObject::IsSpellReady` over the map's own state: the readiness of a spell to a unit's
//! cooldowns, with no item in play — the half a reader holding only [`MapData`] (a bot's pet cast
//! check) can ask. The item-cast arms, which need the caster's inventory, stay on
//! [`MapState::spell_ready`](super::MapState::spell_ready), which hands them in here.
//!
//! upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2702-2746)

use shared::ObjectGuid;
use tokio::time::Instant;

use super::MapData;
use crate::spells;

impl MapData {
    /// `WorldObject::IsSpellReady(spellEntry)` with no item prototype: whether `unit`'s cooldowns
    /// let it cast `spell` now — no category-made global cooldown running, the spell's own
    /// recovery over, its category's shared recovery over, and, for a silence-preventable spell,
    /// no interrupt lockout on its school.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2702-2746)
    pub(crate) fn spell_ready_core(
        &self,
        unit: ObjectGuid,
        spell: &spells::SpellTemplate,
        now: Instant,
    ) -> bool {
        self.spell_ready_as(unit, spell, None, spell.category, now)
    }

    /// The body of `IsSpellReady`, in upstream's order. `item_entry` is the item prototype a cast
    /// is made with (`None`: no item), which a running spell recovery holds only when that same
    /// item made the record; `category` is the category read, the spell's own or the one the item
    /// slot names.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2702-2746)
    pub(super) fn spell_ready_as(
        &self,
        unit: ObjectGuid,
        spell: &spells::SpellTemplate,
        item_entry: Option<u32>,
        category: u32,
        now: Instant,
    ) -> bool {
        let cooldowns = &self.cooldown_state;
        if cooldowns
            .global
            .get(&unit)
            .is_some_and(|&until| now < until)
        {
            return false;
        }
        if cooldowns
            .spell
            .get(&(unit, spell.id))
            .is_some_and(|&until| now < until)
            && item_entry.is_none_or(|entry| {
                cooldowns
                    .spell_item
                    .get(&(unit, spell.id))
                    .copied()
                    .unwrap_or(0)
                    == entry
            })
        {
            return false;
        }
        if category != 0
            && cooldowns
                .category
                .get(&(unit, category))
                .is_some_and(|&until| now < until)
        {
            return false;
        }
        !(spell.prevention_type == spells::SPELL_PREVENTION_TYPE_SILENCE
            && self.school_locked_out(unit, spell.school, now))
    }

    /// Whether `unit`'s `school` is currently locked out of casting. upstream:
    /// `WorldObject::CheckLockout`.
    pub(super) fn school_locked_out(&self, unit: ObjectGuid, school: u8, now: Instant) -> bool {
        self.school_lockout
            .get(&(unit, school))
            .is_some_and(|&until| now < until)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::super::harness::TestMap;
    use crate::spells::{self, SpellTemplate};

    /// The item-free core answers each of `IsSpellReady`'s arms exactly as the full
    /// `MapState::spell_ready` does for a cast with no item: a category-made global cooldown, the
    /// spell's own recovery, its category's recovery, and a silence-preventable spell's school
    /// lockout each make it not ready, and nothing running leaves it ready.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2702-2746)
    #[tokio::test]
    async fn the_item_free_core_reads_every_cooldown_arm_as_the_full_check_does() {
        const SPELL: u32 = 133;
        const CATEGORY: u32 = 7;
        const SCHOOL: u8 = 4;
        let mut fireball = SpellTemplate::test_zeroed();
        fireball.id = SPELL;
        fireball.category = CATEGORY;
        fireball.school = SCHOOL;
        fireball.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
        let mut fixture = TestMap::new().with_spells([fireball.clone()]);
        let mage = fixture.spawn_player(|_| {});
        let now = Instant::now();
        let later = now + Duration::from_secs(5);
        let agree = |fixture: &mut TestMap| {
            let core = fixture.map().sim.spell_ready_core(mage, &fireball, now);
            let full = fixture.map().spell_ready(mage, &fireball, None, now);
            assert_eq!(core, full, "the core and the full check agree");
            core
        };

        assert!(agree(&mut fixture), "nothing running: ready");

        fixture.map().sim.cooldown_state.global.insert(mage, later);
        assert!(!agree(&mut fixture), "a category-made global cooldown");
        fixture.map().sim.cooldown_state.global.clear();

        fixture
            .map()
            .sim
            .cooldown_state
            .spell
            .insert((mage, SPELL), later);
        assert!(!agree(&mut fixture), "the spell's own recovery");
        fixture.map().sim.cooldown_state.spell.clear();

        fixture
            .map()
            .sim
            .cooldown_state
            .category
            .insert((mage, CATEGORY), later);
        assert!(!agree(&mut fixture), "the category's recovery");
        fixture.map().sim.cooldown_state.category.clear();

        fixture
            .map()
            .sim
            .school_lockout
            .insert((mage, SCHOOL), later);
        assert!(!agree(&mut fixture), "the school's lockout");
    }
}
