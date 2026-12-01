//! `SPELL_EFFECT_APPLY_AREA_AURA_PET` (119): the area aura a pet holds on itself and pushes onto
//! its MASTER — Master Demonologist's warlock half, Soul Link, Spirit Bond.
//!
//! The pet casts the spell on itself (`Pet::CastPetAura`), so the pet is the aura's caster and
//! holder. `AreaAura::Update` then runs on that caster copy every aura update: it resolves the
//! caster's master (`GetMaster()`, else the caster itself) and, when the master is a different unit
//! in range that the caster may assist, gives the master its own copy at the rank the master's
//! level admits. Every non-caster copy is policed on the same beat and stripped once the caster is
//! gone or isolated, has lost the aura, is out of range or no longer friendly, or is no longer the
//! holder's pet.
//!
//! upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:410-628)

use shared::ObjectGuid;

use super::aura_state;
use super::geometry::horizontal_distance;
use super::{Entity, MapState};
use crate::spells;

/// `SPELL_EFFECT_APPLY_AREA_AURA_PET`. upstream: SharedDefines.h `SpellEffects`.
const EFFECT_APPLY_AREA_AURA_PET: i32 = 119;

/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER` — an area aura that skips non-player targets.
/// upstream: classic/src/game/Spells/SpellDefines.h (:146)
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;

/// The effect-mask bits of `spell`'s `APPLY_AREA_AURA_PET` slots, `0` when it has none.
fn pet_area_mask(spell: &spells::SpellTemplate) -> u8 {
    spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, &kind)| kind == EFFECT_APPLY_AREA_AURA_PET)
        .fold(0, |mask, (slot, _)| mask | (1_u8 << slot))
}

impl MapState {
    /// The unit an `AREA_AURA_PET` aura cast by `caster` reaches: `caster->GetMaster()` — the owner
    /// of a pet, guardian or totem, the charmer of a charmed unit — when that is another unit.
    fn pet_area_aura_master(&self, caster: ObjectGuid) -> Option<ObjectGuid> {
        let master = self.party_beneficiary(caster);
        (master != caster).then_some(master)
    }

    /// The `AREA_AURA_PET` arm of `AreaAura::Update` for `caster`'s copy of `spell`: the master
    /// gets the aura when it is in range and assistable, at its own level's rank, unless it already
    /// carries that rank (area auras never stack in the generic case).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:417-421, :479-484,
    /// :487-579)
    pub(super) fn collect_pet_area_aura(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        combo: u8,
    ) {
        let mask = pet_area_mask(spell);
        let Some(first_slot) = (0..3).find(|slot| mask & (1 << slot) != 0) else {
            return;
        };
        // `if (!caster->hasUnitState(UNIT_STAT_ISOLATED))`.
        if self.sim.aura.isolated.contains(&caster) {
            return;
        }
        let Some(master) = self.pet_area_aura_master(caster) else {
            return;
        };
        let Some(caster_at) = self.sim.map.get(caster).map(Entity::position) else {
            return;
        };
        let Some(master_at) = self.sim.map.get(master).map(Entity::position) else {
            return;
        };
        let radius = self.effect_radius(
            spell.id,
            spell.radius_index.get(first_slot).copied().unwrap_or(0),
            caster,
            master,
            first_slot,
        );
        // `caster->IsWithinDistInMap(owner, m_radius) && caster->CanAssistSpell(owner, …)`.
        if horizontal_distance(&caster_at, &master_at) > radius
            || !self.can_assist_spell(caster, master)
        {
            return;
        }
        // `SelectAuraRankForLevel(GetSpellProto(), target->GetLevel())`.
        let level = u32::from(self.sim.unit_level(master));
        let auto_downrank = self.sim.config.server.auto_downrank;
        let Some(actual) =
            self.sim
                .spell_store
                .select_aura_rank_for_level(spell, level, auto_downrank)
        else {
            return;
        };
        let Some(template) = self.sim.spell_store.get(actual).cloned() else {
            return;
        };
        // `default: apply = false` — any holder of that rank already on the master blocks it.
        if self
            .sim
            .aura
            .book
            .of(master)
            .iter()
            .any(|aura| aura.spell == actual)
        {
            return;
        }
        if template.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0 && !master.is_player() {
            return;
        }
        aura_state::apply_area_aura_copy(
            self,
            caster,
            master,
            spell.id,
            &template,
            combo,
            pet_area_mask(&template),
        );
        if self
            .sim
            .aura
            .book
            .of(master)
            .iter()
            .any(|aura| aura.spell == actual && aura.caster == caster)
        {
            self.sim
                .aura
                .pet_area_copies
                .insert((master, caster, actual), spell.id);
        }
    }

    /// One `AreaAura::Update` beat for every `AREA_AURA_PET` aura on the map: each master's copy is
    /// re-checked (and stripped when its rules lapse), then every caster that has a master pushes
    /// its own copies onto that master afresh.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:410-628)
    pub(super) fn update_pet_area_auras(&mut self) {
        // The "aura at non-caster" arm.
        let copies: Vec<((ObjectGuid, ObjectGuid, u32), u32)> = self
            .sim
            .aura
            .pet_area_copies
            .iter()
            .map(|(&key, &original)| (key, original))
            .collect();
        for ((holder, caster, applied), original) in copies {
            let held = self
                .sim
                .aura
                .book
                .of(holder)
                .iter()
                .any(|aura| aura.spell == applied && aura.caster == caster);
            if held && !self.pet_area_copy_lapsed(holder, caster, original) {
                continue;
            }
            if held {
                aura_state::remove_caster_aura(self, holder, applied, caster);
            }
            self.sim
                .aura
                .pet_area_copies
                .remove(&(holder, caster, applied));
        }
        // The caster arm: every unit with a master that holds its own `AREA_AURA_PET` aura.
        let mut casters = self.sim.controlled.units();
        casters.extend(self.sim.guardian_owner.keys().copied());
        casters.extend(self.sim.totem_owner.keys().copied());
        casters.sort_unstable_by_key(|guid| guid.raw());
        casters.dedup();
        for caster in casters {
            let own: Vec<spells::SpellTemplate> = self
                .sim
                .aura
                .book
                .of(caster)
                .iter()
                .filter(|aura| aura.caster == caster)
                .filter_map(|aura| self.sim.spell_store.get(aura.spell))
                .filter(|spell| pet_area_mask(spell) != 0)
                .cloned()
                .collect();
            for spell in own {
                self.collect_pet_area_aura(caster, &spell, 0);
            }
        }
    }

    /// Whether the master's copy (`holder`, cast by `caster` from its `original` rank) must go:
    /// the caster is gone or isolated, no longer holds the aura, is out of range or no longer
    /// friendly to the holder, or the holder is no longer the caster's master.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:591-626)
    fn pet_area_copy_lapsed(
        &mut self,
        holder: ObjectGuid,
        caster: ObjectGuid,
        original: u32,
    ) -> bool {
        let Some(caster_at) = self.sim.map.get(caster).map(Entity::position) else {
            return true;
        };
        let Some(holder_at) = self.sim.map.get(holder).map(Entity::position) else {
            return true;
        };
        if self.sim.aura.isolated.contains(&caster)
            || !self
                .sim
                .aura
                .book
                .of(caster)
                .iter()
                .any(|aura| aura.spell == original && aura.caster == caster)
        {
            return true;
        }
        let Some(spell) = self.sim.spell_store.get(original).cloned() else {
            return true;
        };
        let slot = (0..3)
            .find(|slot| pet_area_mask(&spell) & (1 << slot) != 0)
            .unwrap_or(0);
        let radius = self.effect_radius(
            spell.id,
            spell.radius_index.get(slot).copied().unwrap_or(0),
            caster,
            holder,
            slot,
        );
        horizontal_distance(&caster_at, &holder_at) > radius
            // `needHostilityCheck` is always true off the party arm.
            || !self.can_assist_spell(caster, holder)
            // `target->GetObjectGuid() != caster->GetMasterGuid()`.
            || self.pet_area_aura_master(caster) != Some(holder)
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::TestMap;
    use super::*;
    use crate::pets;

    /// The `SpellRadius.dbc` index every live `APPLY_AREA_AURA_PET` spell carries.
    const RADIUS_INDEX: u32 = 12;

    /// Master Demonologist's Voidwalker rank, 23844 as the live `spell_template` carries it:
    /// effect 119, aura 87 (`SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN`), target 1 (caster), radius 12.
    fn master_demonologist() -> spells::SpellTemplate {
        /// `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN`.
        const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 23_844;
        spell.effect = [EFFECT_APPLY_AREA_AURA_PET, 0, 0];
        spell.apply_aura = [MOD_DAMAGE_PERCENT_TAKEN, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.base_points = [-16, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.misc_value = [127, 0, 0];
        spell.radius_index = [RADIUS_INDEX, 0, 0];
        spell
    }

    /// `owner`'s summoned demon `pet`, wearing its owner's faction as `Pet::SummonPet` gives it.
    fn summon(fixture: &mut TestMap, owner: ObjectGuid, pet: ObjectGuid) {
        let faction = fixture.map().player_faction(owner);
        if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(pet) {
            creature.faction = faction;
        }
        let now = tokio::time::Instant::now();
        fixture.map().sim.controlled.insert(
            pet,
            pets::Controlled {
                owner,
                command: pets::COMMAND_FOLLOW,
                react: pets::REACT_DEFENSIVE,
                spells: Vec::new(),
                autocast: Vec::new(),
                teach: Vec::new(),
                spells_disabled_until: now,
                next_follow_at: now,
                next_happiness_at: now,
                next_loyalty_at: now,
                next_focus_at: now,
                last_attack_command_at: None,
                stay_pos: None,
                mode_flags: pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 1,
                    name: "Voidwalker".to_owned(),
                    level: 60,
                    created_by_spell: 697,
                }),
            },
        );
    }

    /// The pet casting its pet aura on itself (`Pet::CastPetAura`).
    fn cast_on_self(fixture: &mut TestMap, pet: ObjectGuid, spell: &spells::SpellTemplate) {
        aura_state::apply_spell_auras(fixture.map(), pet, pet, spell, 0, spells::ALL_EFFECTS);
    }

    fn caster_of(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> Option<ObjectGuid> {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(unit)
            .iter()
            .find(|aura| aura.spell == spell)
            .map(|aura| aura.caster)
    }

    /// The Voidwalker casts Master Demonologist on itself; the aura beat gives the warlock (its
    /// master) a copy cast by the Voidwalker. The copy goes again once the Voidwalker loses its
    /// own aura.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:479-484, :591-603)
    #[tokio::test]
    async fn a_pets_area_aura_reaches_its_master_and_leaves_with_it() {
        let spell = master_demonologist();
        let mut fixture = TestMap::new()
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, 100.0));
        let warlock = fixture.spawn_player(|_| {});
        let voidwalker = fixture.spawn_creature(|_| {});
        summon(&mut fixture, warlock, voidwalker);
        cast_on_self(&mut fixture, voidwalker, &spell);
        assert_eq!(
            caster_of(&mut fixture, voidwalker, spell.id),
            Some(voidwalker)
        );

        fixture.map().update_pet_area_auras();
        assert_eq!(
            caster_of(&mut fixture, warlock, spell.id),
            Some(voidwalker),
            "the warlock (the Voidwalker's master) holds the Voidwalker's aura"
        );

        aura_state::remove_aura(fixture.map(), voidwalker, spell.id);
        fixture.map().update_pet_area_auras();
        assert_eq!(
            caster_of(&mut fixture, warlock, spell.id),
            None,
            "the copy goes once the caster no longer holds the aura"
        );
    }

    /// The cast itself reaches the master (the effect-119 arm), not a pet of the pet's own.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:419-421)
    #[tokio::test]
    async fn the_pet_area_aura_cast_lands_on_the_master() {
        let spell = master_demonologist();
        let mut fixture = TestMap::new()
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, 100.0));
        let warlock = fixture.spawn_player(|_| {});
        let voidwalker = fixture.spawn_creature(|_| {});
        summon(&mut fixture, warlock, voidwalker);
        cast_on_self(&mut fixture, voidwalker, &spell);

        fixture.map().apply_world_effects(
            voidwalker,
            &spell,
            voidwalker,
            0,
            None,
            spells::ALL_EFFECTS,
        );

        assert_eq!(caster_of(&mut fixture, warlock, spell.id), Some(voidwalker));
    }

    /// The master's copy needs `CanAssistSpell(owner)` and the radius: an uninteractible master
    /// gets nothing, and neither does one 500 yd away; a master that walks out of range loses the
    /// copy it had.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:481, :598-599)
    #[tokio::test]
    async fn a_pets_area_aura_skips_a_master_it_cannot_assist_or_reach() {
        /// `UNIT_FLAG_UNINTERACTIBLE`.
        const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
        let spell = master_demonologist();
        let mut fixture = TestMap::new()
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, 100.0));
        let shielded = fixture.spawn_player(|p| p.unit_flags |= UNIT_FLAG_UNINTERACTIBLE);
        let far = fixture.spawn_player(|p| p.position.x += 500.0);
        let walker = fixture.spawn_player(|_| {});
        let pets: Vec<ObjectGuid> = (0..3).map(|_| fixture.spawn_creature(|_| {})).collect();
        for (&owner, &pet) in [shielded, far, walker].iter().zip(&pets) {
            summon(&mut fixture, owner, pet);
            cast_on_self(&mut fixture, pet, &spell);
        }

        fixture.map().update_pet_area_auras();

        assert_eq!(
            caster_of(&mut fixture, shielded, spell.id),
            None,
            "not assistable"
        );
        assert_eq!(
            caster_of(&mut fixture, far, spell.id),
            None,
            "out of the 100 yd radius"
        );
        assert!(caster_of(&mut fixture, walker, spell.id).is_some());

        if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(walker) {
            player.position.x += 500.0;
        }
        fixture.map().update_pet_area_auras();
        assert_eq!(
            caster_of(&mut fixture, walker, spell.id),
            None,
            "a master who walks out of range loses the copy"
        );
    }
}
