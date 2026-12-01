//! The spell damage and healing bonus steps, split the way upstream splits them: the caster's
//! DONE step (`SpellDamageBonusDone` / `SpellHealingBonusDone`) and then the target's TAKEN step
//! (`SpellDamageBonusTaken` / `SpellHealingBonusTaken`).
//!
//! The split is what puts the done-side spellmod in its place. `SPELLMOD_DAMAGE` (or
//! `SPELLMOD_DOT` for a periodic tick) scales `(base + DoneTotal) * DoneTotalMod` — the base value
//! plus the caster's own spell power — and nothing the target adds afterwards; `SPELLMOD_ALL_EFFECTS`
//! already scaled the bare effect value before either step (`CalculateSpellEffectValue`). Folding
//! both onto the finished done+taken total, as the port did, let Spiritual Healing scale the
//! healer's +healing and left Shadow Mastery off a Corruption tick's spell power.
//!
//! One pair serves every caller — the direct landing, the periodic fold at aura apply and the
//! `PROC_TRIGGER_DAMAGE` proc — so the three cannot drift.

use shared::ObjectGuid;

use super::item_helpers::item_fits_spell_requirements;
use super::weapon_skill::weapon_in_slot;
use super::{
    MapState, WeaponAttackType, all_amounts, apply_total_mult, creature_type_done_terms,
    damage_done_versus_mult, healing_taken_benefit, masked_amounts, percent_mult_product,
    ranged_ap_attacker_bonus, ranged_ap_versus, spell_power_delta, weapon_attack_type,
    weapon_damage_taken_flat, weapon_damage_taken_pct,
};
use crate::entities::Entity;
use crate::scripts::ScriptLocation;
use crate::spells;

/// `SPELL_AURA_MOD_DAMAGE_TAKEN` — the target's flat spell-damage-taken benefit.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_DAMAGE_TAKEN: u32 = 14;
/// `SPELL_AURA_MOD_HEALING_DONE` — the caster's flat +healing (115 `MOD_HEALING` is the taken side).
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_HEALING_DONE: u32 = 135;
/// `SPELL_AURA_MOD_DAMAGE_DONE` — the caster's flat damage done, by school mask.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_DAMAGE_DONE: u32 = 13;
/// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE` — the caster's percent damage done, by school mask.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
/// `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN` — the target's percent damage taken, by school mask.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
/// `SPELL_AURA_MOD_DAMAGE_DONE_CREATURE` — flat damage done against a creature-type mask.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h.
const MOD_DAMAGE_DONE_CREATURE: u32 = 59;
/// `SPELL_AURA_MOD_MELEE_ATTACK_POWER_VERSUS` — melee attack power against a creature-type mask.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h:237.
const MOD_MELEE_ATTACK_POWER_VERSUS: u32 = 102;
/// `SPELL_AURA_MELEE_ATTACK_POWER_ATTACKER_BONUS` — melee attack power for anyone hitting the
/// holder (Expose Weakness). upstream: classic/src/game/Spells/SpellAuraDefines.h:300.
const MELEE_ATTACK_POWER_ATTACKER_BONUS: u32 = 165;
/// `SPELL_ATTR_EX4_IGNORE_DAMAGE_TAKEN_MODIFIERS` (bit 8).
/// upstream: classic/src/game/Spells/SpellDefines.h:182.
const SPELL_ATTR_EX4_IGNORE_DAMAGE_TAKEN_MODIFIERS: u32 = 0x0000_0100;

impl MapState {
    /// The spell-power coefficient of `spell`'s effect `slot` after the caster's
    /// `SPELLMOD_SPELL_BONUS_DAMAGE`: the table coefficient when the spell carries one (a direct or
    /// a `FromAP` coefficient), else 1.0 for a creature caster that is not player-controlled and 0
    /// for anyone else.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellBonusWithCoeffs` (:6988-7027)
    fn bonus_coeff(&self, caster: ObjectGuid, spell: &spells::SpellTemplate, slot: usize) -> f32 {
        let table = spell.bonus_coefficient.get(slot).copied().unwrap_or(0.0);
        let from_ap = spell
            .bonus_coefficient_from_ap
            .get(slot)
            .copied()
            .unwrap_or(0.0);
        let coeff = if table > 0.0 || from_ap > 0.0 {
            table
        } else if matches!(self.sim.map.get(caster), Some(Entity::Creature(_)))
            && !self.player_controlled(caster)
        {
            // "does not apply to creatures": an NPC's uncoefficiented spell takes the whole
            // benefit. upstream: `if (IsCreature() && !IsPlayerControlled()) coeff = 1.0f;`
            1.0
        } else {
            0.0
        };
        self.modded_coeff(caster, spell, spells::SPELLMOD_SPELL_BONUS_DAMAGE, coeff)
    }

    /// The owner whose done bonuses a totem's spell takes in its place: a totem's owner while he is
    /// on the map, `None` for anything else — and for a Jewellery statue, which "isn't totem in
    /// fact" and keeps its own.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` (:7040-7045) /
    /// `Unit::SpellHealingBonusDone` (:7199-7202) — `IsTotem() && GetTotemType() != TOTEM_STATUE`,
    /// then `if (Unit* owner = GetOwner())`
    pub(super) fn totem_bonus_owner(&self, caster: ObjectGuid) -> Option<ObjectGuid> {
        if self.sim.summons.statues.contains(&caster) {
            return None;
        }
        self.sim
            .totem_owner
            .get(&caster)
            .copied()
            .filter(|&owner| self.sim.map.get(owner).is_some())
    }

    /// `Unit::SpellDamageBonusDone` for effect `slot` of `spell`: the caster's advertised spell
    /// damage (gated `MOD_DAMAGE_DONE` + the spirit share + a scripted done-location aura) under the
    /// effect's coefficient and level penalty, the attack-power rider and the by-creature-type flat,
    /// then the done percent chain (school percent, creature rank rate, versus percent), and last
    /// the caster's `SPELLMOD_DAMAGE` — `SPELLMOD_DOT` for a periodic tick. `consume` books a
    /// charged modifier against the cast (the direct landing's `finalUse`).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` (:7031-7109)
    // The argument list is upstream's own signature plus the spellmod's `finalUse`.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn spell_damage_bonus_done(
        &mut self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        pdamage: u32,
        dot: bool,
        consume: bool,
    ) -> u32 {
        // "Some spells don't benefit from done mods".
        if spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0 {
            return pdamage;
        }
        // "For totems get damage bonus from owner (statue isn't totem in fact)".
        if let Some(owner) = self.totem_bonus_owner(caster) {
            return self.spell_damage_bonus_done(owner, victim, spell, slot, pdamage, dot, consume);
        }
        let school_bit = 1_u32 << spell.school;
        let mut benefit = self
            .sim
            .aura
            .book
            .spell_damage_benefit_masked(caster, school_bit)
            + self.spell_damage_spirit_benefit(caster, school_bit);
        let (versus_flat, versus_mult) = creature_type_done_terms(
            self.sim.aura.book.of(caster),
            self.creature_type_mask(victim),
        );
        let mut mult = self.spell_damage_done_mult(caster, school_bit) * versus_mult;
        self.apply_scripted_done(
            ScriptLocation::SpellDamageDone,
            caster,
            victim,
            spell,
            &mut benefit,
            &mut mult,
        );
        let done_total = spell_power_delta(
            benefit,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        ) + self.spell_ap_bonus(caster, spell, slot)
            + i64::from(versus_flat);
        let additive = u32::try_from(i64::from(pdamage) + done_total).unwrap_or(0);
        let done = apply_total_mult(additive, mult);
        let op = if dot {
            spells::SPELLMOD_DOT
        } else {
            spells::SPELLMOD_DAMAGE
        };
        if consume {
            self.consume_spell_mods(caster, spell, op, i64::from(done));
        }
        self.modded_value(caster, spell, op, done)
    }

    /// `Unit::SpellDamageBonusTaken` for effect `slot` of `spell` landing on `victim`: the target's
    /// flat `MOD_DAMAGE_TAKEN` under the caster's coefficient and level penalty — once per `stack`
    /// of the holder (`TakenTotal * int32(stack)`; 1 for a direct landing) — then the target's
    /// `MOD_DAMAGE_PERCENT_TAKEN` chain.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusTaken` (:7112-7144)
    pub(super) fn spell_damage_bonus_taken(
        &self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        pdamage: u32,
        stack: u32,
    ) -> u32 {
        let school_bit = 1_u32 << spell.school;
        let benefit =
            self.sim
                .aura
                .book
                .modifier_total_masked(victim, MOD_DAMAGE_TAKEN, school_bit);
        let taken_total = spell_power_delta(
            benefit,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        );
        let additive =
            u32::try_from(i64::from(pdamage) + taken_total * i64::from(stack)).unwrap_or(0);
        apply_total_mult(
            additive,
            self.sim.aura.spell_damage_taken_mult(victim, school_bit),
        )
    }

    /// `Unit::SpellHealingBonusDone` for effect `slot` of `spell`: a `SPELL_DAMAGE_CLASS_NONE` heal
    /// takes nothing; otherwise the caster's +healing (`MOD_HEALING_DONE`, the spirit share, a
    /// scripted done-location aura) under the coefficient and level penalty, the healing-done
    /// percent, and last `SPELLMOD_DAMAGE` (`SPELLMOD_DOT` for a periodic tick).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHealingBonusDone` (:7193-7242)
    // The argument list is upstream's own signature plus the spellmod's `finalUse`.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn spell_healing_bonus_done(
        &mut self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        heal: u32,
        dot: bool,
        consume: bool,
    ) -> u32 {
        // "Some spells don't benefit from done mods".
        if spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0 {
            return heal;
        }
        // "For totems get healing bonus from owner (statue isn't totem in fact)".
        if let Some(owner) = self.totem_bonus_owner(caster) {
            return self.spell_healing_bonus_done(owner, victim, spell, slot, heal, dot, consume);
        }
        // "No heal amount for this class spells".
        if spell.dmg_class == spells::DAMAGE_CLASS_NONE {
            return heal;
        }
        let school_bit = 1_u32 << spell.school;
        let mut benefit =
            self.sim
                .aura
                .book
                .modifier_total_masked(caster, MOD_HEALING_DONE, school_bit)
                + self.healing_spirit_benefit(caster);
        let mut mult = self.sim.aura.healing_done_mult(caster);
        self.apply_scripted_done(
            ScriptLocation::SpellHealingDone,
            caster,
            victim,
            spell,
            &mut benefit,
            &mut mult,
        );
        let done_total = spell_power_delta(
            benefit,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        );
        let additive = u32::try_from(i64::from(heal) + done_total).unwrap_or(0);
        let done = apply_total_mult(additive, mult);
        let op = if dot {
            spells::SPELLMOD_DOT
        } else {
            spells::SPELLMOD_DAMAGE
        };
        if consume {
            self.consume_spell_mods(caster, spell, op, i64::from(done));
        }
        self.modded_value(caster, spell, op, done)
    }

    /// `Unit::SpellHealingBonusTaken` for effect `slot` of `spell` landing on `target`: the
    /// target's healing-taken percent, and — unless the heal is `SPELL_DAMAGE_CLASS_NONE` — its
    /// flat `MOD_HEALING` benefit (Amplify / Dampen Magic) and a scripted taken-location aura
    /// (Blessing of Light, Healing Way) under the caster's coefficient and level penalty.
    ///
    /// The flat term counts once per `stack` of the holder (`TakenTotal * int32(stack)`; 1 for a
    /// direct landing).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHealingBonusTaken` (:7248-7290)
    pub(super) fn spell_healing_bonus_taken(
        &mut self,
        caster: ObjectGuid,
        target: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        heal: u32,
        stack: u32,
    ) -> u32 {
        let mut mult = self.sim.aura.healing_taken_mult(target);
        if spell.dmg_class == spells::DAMAGE_CLASS_NONE {
            return apply_total_mult(heal, mult);
        }
        let school_bit = 1_u32 << spell.school;
        let mut benefit = healing_taken_benefit(self.sim.aura.book.of(target), school_bit);
        self.apply_scripted_healing_taken(caster, target, spell, &mut benefit, &mut mult);
        let taken_total = spell_power_delta(
            benefit,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        );
        let additive =
            u32::try_from(i64::from(heal) + taken_total * i64::from(stack)).unwrap_or(heal);
        apply_total_mult(additive, mult)
    }

    /// `Unit::MeleeDamageBonusDone` for a spell amount that is NOT weapon-damage based — a
    /// periodic tick (`damagetype == DOT`) or a `SPELL_EFFECT_SCHOOL_DAMAGE` spell — of a
    /// `MELEE`/`RANGED` damage-class spell: Rend, Rip, Rupture, Garrote, Rake.
    ///
    /// The done flat is the caster's `MOD_DAMAGE_DONE` by the spell's school (only an aura bound to
    /// no item or fitting the attack's weapon) plus `MOD_DAMAGE_DONE_CREATURE`; the attack-power
    /// bonus is the victim's attacker bonus plus the caster's by-creature-type attack power for the
    /// attack's hand. Both enter through `SpellBonusWithCoeffs`, so they count only under the
    /// effect's coefficients. The percent chain is `MOD_DAMAGE_PERCENT_DONE` by school (item-gated
    /// the same way), the off hand's `TOTAL_PCT`, and `MOD_DAMAGE_DONE_VERSUS`; the flat counts once
    /// per `stack`; and `SPELLMOD_DOT` (or `SPELLMOD_DAMAGE`) folds last, in float.
    ///
    /// No 1.12 aura registers at `SCRIPT_LOCATION_MELEE_DAMAGE_DONE`, so that consult has nothing
    /// to call.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone` (:7439-7604)
    // The argument list is upstream's own signature.
    #[expect(
        clippy::too_many_arguments,
        reason = "upstream's MeleeDamageBonusDone signature"
    )]
    pub(super) fn melee_spell_damage_bonus_done(
        &self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        pdamage: u32,
        dot: bool,
        stack: u32,
    ) -> u32 {
        if pdamage == 0
            || spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0
        {
            return pdamage;
        }
        let (done_flat, ap_bonus, done_mult) = self.melee_spell_done_terms(caster, victim, spell);
        // `SpellBonusWithCoeffs(spellInfo, effectIndex, 0, DoneFlat, APbonus, true)`.
        let mut done_total: i64 = 0;
        let ap_coeff = spell
            .bonus_coefficient_from_ap
            .get(slot)
            .copied()
            .unwrap_or(0.0);
        if ap_coeff > 0.0 {
            let attack_power = if spells::requires_ranged_ap(spell) {
                self.total_ranged_attack_power(caster)
            } else {
                self.total_melee_attack_power(caster)
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "upstream truncates `ap_bonus * (AP + ap_benefit)` once via int32(...)"
            )]
            let ap_part = (ap_coeff * (attack_power + ap_bonus as f32)) as i64;
            done_total += ap_part;
        }
        done_total += spell_power_delta(
            done_flat,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        );
        #[expect(
            clippy::cast_precision_loss,
            reason = "upstream's `float tmpDamage` over bounded damage values"
        )]
        let tmp = (f64::from(pdamage) + done_total as f64 * f64::from(stack)) * done_mult;
        let op = if dot {
            spells::SPELLMOD_DOT
        } else {
            spells::SPELLMOD_DAMAGE
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "upstream folds the spellmod into its float tmpDamage"
        )]
        let modded = self.modded_float(caster, spell, op, tmp as f32);
        if modded > 0.0 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a positive bounded damage value, truncated as `uint32(tmpDamage)`"
            )]
            let done = modded as u32;
            done
        } else {
            0
        }
    }

    /// `MeleeDamageBonusDone`'s aura terms for a non-weapon spell amount: the done flat
    /// (`MOD_DAMAGE_DONE` by school, item-gated, plus `MOD_DAMAGE_DONE_CREATURE`), the attack-power
    /// bonus (the victim's attacker bonus plus the caster's by-creature-type attack power, for the
    /// attack's hand), and the percent chain (`MOD_DAMAGE_PERCENT_DONE` by school, item-gated; the
    /// off hand's `TOTAL_PCT`; `MOD_DAMAGE_DONE_VERSUS`).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone` (:7457-7524)
    fn melee_spell_done_terms(
        &self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
    ) -> (i32, i32, f64) {
        let attack = weapon_attack_type(spell);
        let school_mask = 1_u32 << spell.school;
        let creature_type_mask = self.creature_type_mask(victim);
        // `GetWeaponForAttack(attType, nonbroken: true, useable: false)` — a player's only.
        let weapon = match self.sim.map.get(caster) {
            Some(Entity::Player(player)) => weapon_in_slot(player, attack)
                .filter(|item| item.max_durability == 0 || item.durability > 0),
            _ => None,
        };
        let caster_auras = self.sim.aura.book.of(caster);
        let victim_auras = self.sim.aura.book.of(victim);
        // "general, weapon independent OR used weapon fits aura requirements".
        let item_gated = |kind: u32| {
            caster_auras.iter().flat_map(move |aura| {
                let fits = self
                    .sim
                    .spell_store
                    .get(aura.spell)
                    .is_some_and(|template| {
                        template.equipped_item_class == -1
                            || weapon
                                .is_some_and(|item| item_fits_spell_requirements(item, template))
                    });
                aura.modifiers
                    .iter()
                    .filter(move |&&(each, misc, _)| {
                        fits && each == kind && misc.cast_unsigned() & school_mask != 0
                    })
                    .map(|&(.., amount)| amount)
            })
        };
        let done_flat = item_gated(MOD_DAMAGE_DONE).sum::<i32>()
            + masked_amounts(caster_auras, MOD_DAMAGE_DONE_CREATURE, creature_type_mask)
                .sum::<i32>();
        let ap_bonus = if attack == WeaponAttackType::Ranged {
            ranged_ap_attacker_bonus(victim_auras)
                + ranged_ap_versus(caster_auras, creature_type_mask)
        } else {
            all_amounts(victim_auras, MELEE_ATTACK_POWER_ATTACKER_BONUS).sum::<i32>()
                + masked_amounts(
                    caster_auras,
                    MOD_MELEE_ATTACK_POWER_VERSUS,
                    creature_type_mask,
                )
                .sum::<i32>()
        };
        let mut done_mult = percent_mult_product(item_gated(MOD_DAMAGE_PERCENT_DONE));
        if attack == WeaponAttackType::Off {
            done_mult *= self.weapon_damage_total_pct(caster, WeaponAttackType::Off);
        }
        done_mult *= damage_done_versus_mult(caster_auras, creature_type_mask);
        (done_flat, ap_bonus, done_mult)
    }

    /// `Unit::MeleeDamageBonusTaken` for a spell amount that is NOT weapon-damage based (a
    /// periodic tick or a `SCHOOL_DAMAGE` spell): the victim's melee- or ranged-taken flat and its
    /// `MOD_DAMAGE_TAKEN` by school under the caster's coefficients — both once per `stack` — then
    /// `MOD_DAMAGE_PERCENT_TAKEN` by school and the melee- or ranged-taken percent.
    ///
    /// No 1.12 aura registers at `SCRIPT_LOCATION_MELEE_DAMAGE_TAKEN`, so that consult has nothing
    /// to call.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusTaken` (:7611-7675)
    pub(super) fn melee_spell_damage_bonus_taken(
        &self,
        caster: ObjectGuid,
        victim: ObjectGuid,
        spell: &spells::SpellTemplate,
        slot: usize,
        pdamage: u32,
        stack: u32,
    ) -> u32 {
        if pdamage == 0 || spell.attributes_ex4 & SPELL_ATTR_EX4_IGNORE_DAMAGE_TAKEN_MODIFIERS != 0
        {
            return pdamage;
        }
        let ranged = weapon_attack_type(spell) == WeaponAttackType::Ranged;
        let school_mask = 1_u32 << spell.school;
        let victim_auras = self.sim.aura.book.of(victim);
        let taken_flat = weapon_damage_taken_flat(victim_auras, ranged);
        let benefit =
            self.sim
                .aura
                .book
                .modifier_total_masked(victim, MOD_DAMAGE_TAKEN, school_mask);
        let taken_mult = percent_mult_product(masked_amounts(
            victim_auras,
            MOD_DAMAGE_PERCENT_TAKEN,
            school_mask,
        )) * weapon_damage_taken_pct(victim_auras, ranged);
        // "scaling of non weapon based spells": the advertised benefit rides the caster's
        // coefficient and level penalty.
        let benefit = spell_power_delta(
            benefit,
            self.bonus_coeff(caster, spell, slot),
            spells::level_penalty(spell),
        );
        #[expect(
            clippy::cast_precision_loss,
            reason = "upstream's `float tmpDamage` over bounded damage values"
        )]
        let tmp = (f64::from(pdamage)
            + (i64::from(taken_flat) + benefit) as f64 * f64::from(stack))
            * taken_mult;
        if tmp > 0.0 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a positive bounded damage value, truncated as `uint32(tmpDamage)`"
            )]
            let taken = tmp as u32;
            taken
        } else {
            0
        }
    }
}
