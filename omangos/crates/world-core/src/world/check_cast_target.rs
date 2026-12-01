//! The arms of `Spell::CheckCast`'s unit-target block that every cast path shares — the player's
//! untriggered cast ([`super::cast_state::begin_cast`]) and a gameobject's
//! ([`MapState::gameobject_cast_refusal`]):
//!
//! * the "more powerful spell applied on target" refusal, `SPELL_FAILED_AURA_BOUNCED` — an aura
//!   that cannot stack with one the target already carries is refused when that aura is a similar
//!   and stronger one, or a higher rank of the incoming spell;
//! * the classic effect-0 dispel refusal, `SPELL_FAILED_NOTHING_TO_DISPEL` — a lone dispel needs
//!   an aura of its dispel type on the target.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-5027)

use shared::ObjectGuid;

use super::MapState;
use super::spell_math::{SimilarAuraHolder, similar_existing_stronger_masked};
use crate::spells::{self, SpellTemplate};

/// `SPELL_EFFECT_APPLY_AURA`, `PERSISTENT_AREA_AURA`, `APPLY_AREA_AURA_PARTY`,
/// `APPLY_AREA_AURA_PET`. upstream: classic/src/game/Spells/SpellMgr.h `IsAuraApplyEffect` (:77-88)
const AURA_APPLY_EFFECTS: [i32; 4] = [6, 27, 35, 119];
/// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`, `APPLY_AREA_AURA_PET`.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAreaAuraEffect` (:895-901)
const AREA_AURA_EFFECTS: [i32; 2] = [35, 119];
/// `SPELL_EFFECT_DISPEL`. upstream: classic/src/game/Spells/SpellEffectDefines.h
const EFFECT_DISPEL: i32 = 38;
/// `SPELL_AURA_SCHOOL_ABSORB`. upstream: classic/src/game/Spells/SpellAuraDefines.h
const AURA_SCHOOL_ABSORB: u32 = 69;
/// `SPELL_AURA_MOD_HEALING_DONE`. upstream: classic/src/game/Spells/SpellAuraDefines.h
const AURA_MOD_HEALING_DONE: u32 = 135;

/// `GetCheckCastEffectMask`: the effect slots either of whose target modes `CheckCast` vets for
/// attackability or assistability (`IsCheckCastTarget`).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `GetCheckCastEffectMask` (:984-991)
pub(super) fn check_cast_effect_mask(spell: &SpellTemplate) -> u8 {
    (0..spells::MAX_EFFECT_INDEX)
        .filter(|&index| {
            spells::is_check_cast_target(spell.implicit_target_a.get(index).copied().unwrap_or(0))
                || spells::is_check_cast_target(
                    spell.implicit_target_b.get(index).copied().unwrap_or(0),
                )
        })
        .fold(0, |mask, index| mask | (1 << index))
}

/// `GetCheckCastSelfEffectMask`: the effect slots whose A mode is `TARGET_UNIT_CASTER` — what
/// `CheckCast` checks the caster for when the cast names no unit.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `GetCheckCastSelfEffectMask` (:1002-1009)
pub(super) fn check_cast_self_effect_mask(spell: &SpellTemplate) -> u8 {
    (0..spells::MAX_EFFECT_INDEX)
        .filter(|&index| spell.implicit_target_a.get(index) == Some(&spells::TARGET_UNIT_CASTER))
        .fold(0, |mask, index| mask | (1 << index))
}

/// `IsAuraApplyEffects(entry, mask)`: every effect of `spell` in `mask` applies an aura, and `mask`
/// names at least one effect the spell carries.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAuraApplyEffects` (:90-109)
fn is_aura_apply_effects_masked(spell: &SpellTemplate, mask: u8) -> bool {
    let mut empty_mask = 0_u8;
    for (index, &effect) in spell.effect.iter().enumerate() {
        let current = 1_u8 << index;
        if effect != 0 {
            if mask & current != 0 && !AURA_APPLY_EFFECTS.contains(&effect) {
                return false;
            }
        } else {
            empty_mask |= current;
        }
    }
    mask & !empty_mask != 0
}

impl MapState {
    /// `Spell::CheckCast`'s "Check if more powerful spell applied on target" arm: whether casting
    /// `spell` at `target` is refused `SPELL_FAILED_AURA_BOUNCED`. Only a spell whose
    /// `affected_mask` effects all apply auras, that is neither an area-of-effect spell nor carries
    /// an area aura, is weighed. Each aura the target holds that the incoming spell cannot stack
    /// with — `IsSpellStackableWithSpellForDifferentCasters` against another caster's holder,
    /// `IsSpellStackableWithSpell` against the true caster's own, both asked with no target — then
    /// refuses the cast when it carries a similar effect stronger than the incoming spell's maximum
    /// value (`IsSimilarExistingAuraStronger`), or when it is a higher rank of the incoming spell.
    ///
    /// `true_caster` owns the cast; `unit_caster` is its unit caster, absent for a gameobject:
    /// upstream's similar-strength test answers "not stronger" with no unit caster, so an object's
    /// cast is refused only by a higher rank. The incoming amounts are the unit caster's
    /// `CalculateSpellEffectValue(maximum)` through `Aura::CalculateAuraEffectValue` and the aura
    /// script's `OnAuraValueCalculate`, computed for the affected slots only.
    ///
    /// The selfTargeting case (a cast with no unit, checked against its caster) never reaches
    /// here: callers skip it, as upstream's `!selfTargeting` does.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-4994)
    pub(super) fn aura_bounced(
        &mut self,
        true_caster: ObjectGuid,
        unit_caster: Option<ObjectGuid>,
        spell: &SpellTemplate,
        target: ObjectGuid,
        affected_mask: u8,
        cast_item: Option<ObjectGuid>,
    ) -> bool {
        if !is_aura_apply_effects_masked(spell, affected_mask)
            || spells::is_area_of_effect_spell(spell)
            || spell
                .effect
                .iter()
                .any(|effect| AREA_AURA_EFFECTS.contains(effect))
        {
            return false;
        }
        let store = std::sync::Arc::clone(&self.sim.spell_store);
        // The holders the incoming spell cannot stack with, each with its per-slot amounts and
        // whether it is a higher rank of the incoming spell.
        let conflicting: Vec<(u32, [i32; spells::MAX_EFFECT_INDEX], bool)> = self
            .sim
            .aura
            .book
            .of(target)
            .iter()
            .filter_map(|holder| {
                let existing = store.get(holder.spell)?;
                let another_rank = store.is_spell_another_rank_of_spell(spell.id, existing.id);
                let stackable = if holder.caster == true_caster {
                    store.is_spell_stackable_with_spell(spell, existing, false)
                } else {
                    store.is_spell_stackable_with_spell_for_different_casters(
                        spell,
                        existing,
                        another_rank,
                        false,
                    )
                };
                if stackable {
                    return None;
                }
                let higher_rank =
                    another_rank && store.is_spell_higher_rank_of_spell(existing.id, spell.id);
                Some((
                    existing.id,
                    super::aura_state::holder_effect_amounts(existing, holder),
                    higher_rank,
                ))
            })
            .collect();
        if conflicting.is_empty() {
            return false;
        }
        let incoming = unit_caster
            .map(|caster| self.check_cast_aura_amounts(caster, spell, affected_mask, cast_item));
        conflicting
            .into_iter()
            .any(|(existing_id, existing_amounts, higher_rank)| {
                let stronger = match (incoming, store.get(existing_id)) {
                    (Some(amounts), Some(existing)) => similar_existing_stronger_masked(
                        &SimilarAuraHolder { spell, amounts },
                        &SimilarAuraHolder {
                            spell: existing,
                            amounts: existing_amounts,
                        },
                        u32::from(affected_mask),
                    ),
                    _ => false,
                };
                stronger || higher_rank
            })
    }

    /// The amounts `CheckCast` weighs an incoming aura with, slot by slot over `affected_mask`
    /// (`0` elsewhere, never read): the unit caster's maximum effect value (its combo points, its
    /// spell rank level, a custom base point, `SPELLMOD_ALL_EFFECTS`), then
    /// `Aura::CalculateAuraEffectValue` — a school absorb's healing-power rider, the speed, haste
    /// and attack-power spellmods (none of them spent: this is a check, not the cast) — then the
    /// spell's aura script.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4964-4979) over
    /// classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue` (:2916-2985)
    /// and classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6051-6100)
    fn check_cast_aura_amounts(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        affected_mask: u8,
        cast_item: Option<ObjectGuid>,
    ) -> [i32; spells::MAX_EFFECT_INDEX] {
        let combo = if caster.is_player() {
            self.sim.combo.get(&caster).map_or(0, |&(_, points)| points)
        } else {
            0
        };
        let level = self.spell_rank_level(caster);
        let custom = self
            .sim
            .pending_custom_base_points
            .get(&(caster, spell.id))
            .copied()
            .unwrap_or([None; 3]);
        let mut amounts = [0_i32; spells::MAX_EFFECT_INDEX];
        for (index, amount) in amounts.iter_mut().enumerate() {
            if affected_mask & (1 << index) == 0 {
                continue;
            }
            let base = spells::maximum_effect_value(
                spell,
                index,
                combo,
                level,
                custom.get(index).copied().flatten(),
            );
            let mut value = self.creature_scaled_value(
                caster,
                spell,
                index,
                self.all_effects_value(caster, spell, base),
            );
            let kind = spell.apply_aura.get(index).copied().unwrap_or(0);
            let coefficient = spell.bonus_coefficient.get(index).copied().unwrap_or(0.0);
            if kind == AURA_SCHOOL_ABSORB && coefficient > 0.0 {
                // `SpellBaseHealingBonusDone(GetSpellSchoolMask(spellProto)) *
                // effectBonusCoefficient * CalculateLevelPenalty`, truncated once.
                let school_bit = 1_u32 << spell.school;
                let benefit = self.sim.aura.book.modifier_total_masked(
                    caster,
                    AURA_MOD_HEALING_DONE,
                    school_bit,
                ) + self.healing_spirit_benefit(caster);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_precision_loss,
                    reason = "upstream truncates the float benefit once via (int32)"
                )]
                let bonus = (benefit as f32 * coefficient * spells::level_penalty(spell)) as i32;
                value = value.saturating_add(bonus);
            } else if let Some(op) = super::aura_state::aura_value_spellmod(kind) {
                let modded = self.apply_spell_mods(caster, spell, op, i64::from(value));
                value = i32::try_from(modded).unwrap_or(value);
            }
            let mut bits = value.cast_unsigned();
            self.apply_scripted_aura_amount(caster, spell.id, index, cast_item, &mut bits);
            *amount = bits.cast_signed();
        }
        amounts
    }

    /// `Spell::CheckCast`'s classic-only dispel arm: a spell whose ONLY effect is an effect-0
    /// `SPELL_EFFECT_DISPEL` needs an aura of its dispel type on `target`. Abolish Poison (dispel on
    /// effect 1) and Shield Slam (a dispel beside damage) are castable with nothing to dispel.
    /// The caller answers `SPELL_FAILED_NOTHING_TO_DISPEL`, or `SPELL_FAILED_DONT_REPORT` for a
    /// triggered cast.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4996-5027)
    pub(super) fn nothing_to_dispel(&self, spell: &SpellTemplate, target: ObjectGuid) -> bool {
        if spell.effect != [EFFECT_DISPEL, 0, 0] {
            return false;
        }
        let dispel_type = spell.misc_value[0].cast_unsigned();
        !self.sim.aura.book.of(target).iter().any(|aura| {
            self.sim
                .spell_store
                .get(aura.spell)
                .is_some_and(|proto| proto.dispel == dispel_type)
        })
    }
}
