//! `Spell::CheckCast(true)` for a TRIGGERED cast (`TRIGGERED_OLD_TRIGGERED`): what upstream's
//! `Spell::SpellStart` → `PreCastCheck` still vets before a proc, an aura's trigger, a script's or a
//! creature's triggered cast goes off. Every arm the reference holds behind `!m_IsTriggeredSpell`
//! (standing, shapeshift, stealth, combo points, line of sight, the low-level rank, mounted, range,
//! power, caster auras) and every arm a triggered spell's ignore flags skip (cooldown, global
//! cooldown) is absent; what is left runs in the reference's order, and a refusal is answered the
//! way `SendCastResult` answers it.
//!
//! [`execute_cast`](super::cast_state::execute_cast) asks [`MapState::triggered_check_cast_refusal`]
//! for every triggered cast, before `CheckItems`' equipped-item arm (which it already ran).
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:2997-3020),
//! `Spell::PreCastCheck` (:2981-2995), `Spell::CheckCast` (:4676-5137)

use shared::ObjectGuid;

use super::spell_math::aura_immune_to_spell;
use super::{Entity, MapState, select_attacking};
use crate::auras;
use crate::spells::{self, CastFailure as Reason, SpellTemplate};

/// `SPELL_ATTR_ALLOW_WHILE_MOUNTED`. upstream: classic/src/game/Spells/SpellDefines.h (:54)
const SPELL_ATTR_ALLOW_WHILE_MOUNTED: u32 = 0x0100_0000;
/// `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`. upstream: classic/src/game/Spells/SpellDefines.h (:53)
const SPELL_ATTR_ALLOW_CAST_WHILE_DEAD: u32 = 0x0080_0000;
/// `SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL` — `IsNonCombatSpell`.
/// upstream: classic/src/game/Spells/SpellDefines.h (:58), SpellMgr.h `IsNonCombatSpell`
const SPELL_ATTR_NOT_IN_COMBAT: u32 = 0x1000_0000;
/// `SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL`. upstream: classic/src/game/Spells/SpellDefines.h (:80)
const SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL: u32 = 0x0000_4000;
/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER`.
/// upstream: classic/src/game/Spells/SpellDefines.h (:146)
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;
/// `SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD`. upstream: classic/src/game/Spells/SpellDefines.h (:158)
const SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD: u32 = 0x0010_0000;
/// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`.
/// upstream: classic/src/game/Spells/SpellDefines.h (:166)
const SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS: u32 = 0x1000_0000;
/// `UNIT_FLAG_UNTARGETABLE`. upstream: classic/src/game/Entities/Unit.h (:482)
const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
/// `TARGET_UNIT_SCRIPT_NEAR_CASTER`: a unit target filled for the client and never checked.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithScriptUnitTarget`
const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
/// `TARGET_UNIT_PARTY`: the one group mode that asks for the caster's own subgroup.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h (:59)
pub(super) const TARGET_UNIT_PARTY: u32 = 35;
/// The `TARGET_PARTY` / `TARGET_GROUP` single and chain unit modes `CheckCast` holds to the
/// caster's group: `TARGET_UNIT_PARTY` (35), `TARGET_UNIT_FRIEND_AND_PARTY` (37),
/// `TARGET_UNIT_RAID` (57), `TARGET_UNIT_RAID_NEAR_CASTER` (58), `TARGET_UNIT_RAID_AND_CLASS` (61).
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable`
pub(super) const GROUP_CHECK_TARGETS: [u32; 5] = [35, 37, 57, 58, 61];
/// Ritual of Summoning Effect, the one spell that still reaches a taxi rider.
const RITUAL_OF_SUMMONING_EFFECT: u32 = 7720;
/// `SPELLFAMILY_WARLOCK`. upstream: classic/src/game/Spells/SpellDefines.h
const SPELLFAMILY_WARLOCK: u32 = 5;
/// Fire Shield's `SpellIconID`, the warlock spell refused on its own caster.
const FIRE_SHIELD_ICON: u32 = 16;

impl MapState {
    /// `Spell::CheckCast(strict)` for the triggered cast of `spell` by `caster` at `target` (the
    /// caster itself for a cast that names no other unit); `None` lets the cast go on. `by_aura`
    /// is `m_triggeredByAuraSpell`, which re-arms the non-combat refusal. `strict` is `true` when
    /// the cast starts (`PreCastCheck`) and `false` when a delayed one lands (`Spell::cast`): the
    /// only-on-player arm is strict-only, and the open-lock and skinning arms add their completion
    /// refusals when not strict.
    ///
    /// * the unit caster: a dead player casts only a spell castable while dead, an aura-triggered
    ///   non-combat spell refuses a caster in combat, the indoors / outdoors pair, a moving player
    ///   starts no auto-repeat or standing-cancelled spell, and the Loatheb / Nefarian override
    ///   scripts lock their families' heals, dispels and forms;
    /// * the unit-target block, skipped for a script-filled target: a channel tracking a totem is
    ///   immune; another unit is no taxi rider, is tapped by the player caster or nobody, is not a
    ///   hostile cast at a player-controlled unit the player caster cannot see, is a player for an
    ///   only-on-player spell, and fits the creature-type mask; the caster itself refuses Fire
    ///   Shield; then untargetable, the positive-spell immunity, the
    ///   facing pair, peaceful targets, Spirit of Redemption, `AURA_BOUNCED`, the lone dispel
    ///   (`DONT_REPORT`) and `MaxTargetLevel`;
    /// * each effect's A mode: the caster's pet must exist, live and be in sight; a harmful,
    ///   helpful, party or raid mode needs a unit the casting object may attack or assist, or a
    ///   member of the caster's group;
    /// * the location rows, answering `DONT_REPORT` for a triggered cast;
    /// * the spell focus near the caster;
    /// * nothing more for a channel-only cast (`item_target` is the cast's item target, `cast_item`
    ///   the item it is cast from, `m_CastItem`, whose key opens a lock);
    /// * the effect and aura switches and the no-active-pets arm
    ///   ([`Self::effect_switch_and_pets_refusal`]), a pet-tame refusal answering `DONT_REPORT` after
    ///   its `SMSG_PET_TAME_FAILURE`;
    /// * `OnCheckCast(strict)`: the core's per-spell arms and the spell's own script
    ///   ([`Self::on_check_cast_refusal`]).
    ///
    /// The port's triggered cast always hands a target: a cast with no unit target is handed its
    /// caster. Whether the cast NAMES a unit is its `SpellCastTargets` mask
    /// ([`CastState::target_mask`](super::cast_state::CastState::target_mask)): any unit other
    /// than the caster is named, and so is the caster itself for a cast its caller marked as
    /// `CastSpell(this, …)` (`TARGET_FLAG_UNIT`); a cast marked `CastSpell(nullptr, …)` (a zero
    /// mask) names nothing. A cast that names nothing but whose effects target the caster
    /// (`GetCheckCastSelfEffectMask`) is upstream's "selfTargeting" cast, checked at the caster;
    /// any other names no unit at all, and its target block is skipped (Poison Cloud, an
    /// exclude-caster area spell an NPC casts with no target, must not be refused as a self-cast).
    ///
    /// A player's selfTargeting cast marked `CastSpell(nullptr, …)` whose effect 1 is
    /// `TARGET_UNIT_ENEMY` is re-aimed at his selection ([`Self::selection_retarget`]): `target` is
    /// rewritten to it and the cast's mask names it from then on.
    ///
    /// A cast at its caster whose caller left the mask unknown keeps the reading it had before the
    /// callers were marked: the target block treats it as `CastSpell(nullptr, …)`, while the
    /// check-targets loop and the effect switch still see the caster.
    ///
    /// Two arms dereference an absent unit caster upstream (an object's cast at a pet or group
    /// mode): here they refuse — `UPSTREAM_BUGS.md` (A gameobject's untriggered cast checks a pet or
    /// group target through its absent unit caster).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4676-5137, :6002)
    #[expect(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        reason = "CheckCast's triggered arms, in the reference's order, over the `Spell`'s own inputs"
    )]
    pub(super) fn triggered_check_cast_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        target: &mut ObjectGuid,
        by_aura: bool,
        item_target: Option<ObjectGuid>,
        cast_item: Option<ObjectGuid>,
        channel_only: bool,
        strict: bool,
    ) -> Option<Reason> {
        let unit_caster = caster.is_unit();
        if unit_caster && let Some(reason) = self.triggered_caster_refusal(caster, spell, by_aura) {
            return Some(reason);
        }
        // `m_targets.getUnitTarget()`: the cast names `target` when it is another unit, or when
        // its block carries `TARGET_FLAG_UNIT` (`CastSpell(this, …)`).
        let marked = self.sim.cast.target_mask;
        let named = *target != caster
            || marked.is_some_and(|mask| mask & wire::server::spell_cast::TARGET_FLAG_UNIT != 0);
        // `Unit* target = m_targets.getUnitTarget()`, or the caster for a selfTargeting cast.
        let self_mask = super::check_cast_target::check_cast_self_effect_mask(spell);
        let self_targeting = !named && self_mask != 0;
        let affected_mask = if self_targeting {
            self_mask
        } else {
            super::check_cast_target::check_cast_effect_mask(spell)
        };
        let unit_target = target.is_unit() && self.sim.map.get(*target).is_some();
        // Upstream's local `target`: the named unit, or the caster of a selfTargeting cast. A cast
        // that names nothing and targets nobody's self has none, and its block is skipped, as
        // upstream's `if (target)` does.
        let mut checked_target = unit_target && (named || self_targeting);
        // A player's selfTargeting cast with a `TARGET_UNIT_ENEMY` effect 1 is re-aimed at his
        // selection, and from then on names it — only for a block whose mask is known to be
        // `TARGET_FLAG_SELF` (a caller-marked `CastSpell(nullptr, …)`). upstream: :4876-4891
        let mut retargeted = false;
        let mut named = named;
        let mut unit_target = unit_target;
        if checked_target
            && self_targeting
            && marked == Some(0)
            && !super::cast_state::spell_with_script_unit_target(spell)
            && let Some(retarget) = self.selection_retarget(caster, spell)
        {
            let selection = match retarget {
                Ok(selection) => selection,
                Err(reason) => return Some(reason),
            };
            *target = selection;
            retargeted = true;
            named = true;
            unit_target = true;
            checked_target = true;
            self.sim.cast.target_mask = Some(wire::server::spell_cast::TARGET_FLAG_UNIT);
        }
        let target = *target;
        if checked_target
            && let Some(reason) = self.triggered_target_refusal(
                caster,
                spell,
                target,
                self_targeting,
                retargeted,
                affected_mask,
                strict,
            )
        {
            return Some(reason);
        }
        // A cast whose caller left the mask unknown keeps the caster for the loop and the switch
        // below (see the doc comment); a marked one reads upstream's `target` and
        // `m_targets.getUnitTarget()`.
        let (loop_target, switch_unit) = if marked.is_some() {
            (checked_target, unit_target && named)
        } else {
            (unit_target, checked_target)
        };
        // "check targets" (:5046-5094).
        for (index, (&effect, &mode)) in spell
            .effect
            .iter()
            .zip(&spell.implicit_target_a)
            .enumerate()
        {
            if effect == 0 {
                continue;
            }
            if mode == spells::TARGET_UNIT_CASTER_PET {
                let pet = self
                    .sim
                    .controlled
                    .active_pet_of(caster)
                    .or_else(|| self.sim.controlled.advertised_charm_of(caster));
                let Some(pet) = pet.filter(|_| unit_caster) else {
                    return Some(Reason::NO_PET);
                };
                if self.unit_is_dead(pet) {
                    return Some(Reason::TARGETS_DEAD);
                }
                // `IsIgnoreLosSpellEffect` for a caster-pet A mode: radius 28, or `IsIgnoreLosSpell`.
                if spell.radius_index.get(index) != Some(&28)
                    && !select_attacking::is_ignore_los_spell(spell)
                    && !self.within_los_loaded(caster, pet, true)
                {
                    return Some(Reason::LINE_OF_SIGHT);
                }
                continue;
            }
            if !spells::is_check_cast_target(mode) {
                continue;
            }
            if !loop_target {
                return Some(Reason::BAD_TARGETS);
            }
            if spells::is_harmful_target(mode) && !self.can_attack_spell(caster, target, false) {
                return Some(Reason::BAD_TARGETS);
            }
            if spells::is_helpful_target(mode) && !self.can_assist_spell(caster, target) {
                return Some(Reason::BAD_TARGETS);
            }
            if GROUP_CHECK_TARGETS.contains(&mode)
                && (!unit_caster
                    || !self.can_assist_spell(caster, target)
                    || !self.unit_in_group(caster, target, mode == TARGET_UNIT_PARTY))
            {
                return Some(Reason::BAD_TARGETS);
            }
        }
        // The location rows: a triggered cast is answered `DONT_REPORT`. upstream: :5096-5107
        let at = self.sim.map.get(caster).map(Entity::position)?;
        // A player's area is the one its heartbeat last resolved from the same terrain query.
        let tracked_area = match self.sim.map.get(caster) {
            Some(Entity::Player(player)) => Some(player.area_update_id),
            _ => None,
        };
        let area = if self.sim.spell_store.spell_areas(spell.id).is_empty() {
            0
        } else if let Some(area) = tracked_area {
            area
        } else {
            super::area_at_parts(
                self.nav.as_mut(),
                &mut self.sim.height,
                &self.sim.dbc,
                self.sim.map_id,
                at.x,
                at.y,
                at.z,
            )
            .unwrap_or(0)
        };
        let beneficiary = unit_caster.then(|| self.controlling_player(caster));
        if self
            .spell_allowed_in_location_error(
                spell.id,
                at.zone,
                area,
                beneficiary.filter(|player| player.is_player()),
            )
            .is_some()
        {
            return Some(Reason::DONT_REPORT);
        }
        // The spell focus near the caster. upstream: :5126-5137
        if spell.requires_spell_focus != 0
            && !self.spell_focus_near(caster, spell.requires_spell_focus)
        {
            return Some(Reason::REQUIRES_SPELL_FOCUS);
        }
        // A channel-only cast "needs to go through" with no effect to execute: `CheckCast` answers
        // it here, before the effect and aura switches and the script. upstream: :5163-5167
        if channel_only {
            return None;
        }
        // The effect and aura switches and the no-active-pets arm, which no triggered flag skips.
        // upstream: :5185-5999
        let targets = super::check_cast_effects::EffectTargets {
            unit: switch_unit.then_some(target),
            named: target,
            item: item_target,
            // `m_CastItem`: a triggered `CastSpell(…, item)` carries it too, so the open-lock arm's
            // key way opens for it. upstream: `Spell::CanOpenLock` (`m_CastItem`)
            cast_item,
            strict,
        };
        match self.effect_switch_and_pets_refusal(caster, spell, targets, true) {
            Some(super::check_cast_effects::EffectRefusal::Reason(reason)) => return Some(reason),
            Some(super::check_cast_effects::EffectRefusal::PetTameFailure(byte)) => {
                super::check_cast_effects::send_pet_tame_failure(self, caster, byte);
                return Some(Reason::DONT_REPORT);
            }
            // The summon arm's verdict is the registry's: `execute_cast` holds the cast on it
            // instead of reporting this stand-in refusal.
            Some(super::check_cast_effects::EffectRefusal::AwaitSummonVerdict(summonee)) => {
                self.sim.cast.awaiting_summon_verdict = Some(summonee);
                return Some(Reason::DONT_REPORT);
            }
            None => {}
        }
        // The core's per-spell arms and the spell's own script.
        // upstream: `Spell::OnCheckCast` (:6002, :7914-7944)
        self.on_check_cast_refusal(caster, spell, target, strict)
    }

    /// The unit caster's arms of a triggered `CheckCast`, in the reference's order.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4692-4799)
    fn triggered_caster_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        by_aura: bool,
    ) -> Option<Reason> {
        if caster.is_player()
            && self.unit_is_dead(caster)
            && spell.attributes & SPELL_ATTR_ALLOW_CAST_WHILE_DEAD == 0
            && !spells::is_passive(spell)
        {
            return Some(Reason::CASTER_DEAD);
        }
        // `(!m_IsTriggeredSpell || m_triggeredByAuraSpell) && IsNonCombatSpell && IsInCombat`.
        if by_aura
            && spell.attributes & SPELL_ATTR_NOT_IN_COMBAT != 0
            && self.sim.unit_in_combat(caster.raw())
        {
            return Some(Reason::AFFECTING_COMBAT);
        }
        if caster.is_player() {
            if let Some(reason) = super::cast_state::indoors_refusal(self, caster, spell) {
                return Some(reason);
            }
            if super::cast_state::moving_refusal(self, caster, spell) {
                return Some(Reason::MOVING);
            }
            if let Some(reason) = super::cast_state::override_script_refusal(self, caster, spell) {
                return Some(reason);
            }
        }
        None
    }

    /// The unit-target block of [`Self::triggered_check_cast_refusal`].
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4818-5031)
    #[expect(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        reason = "CheckCast's unit-target block for a triggered cast, in the reference's order, over the locals it reads"
    )]
    fn triggered_target_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        target: ObjectGuid,
        self_targeting: bool,
        retargeted: bool,
        affected_mask: u8,
        strict: bool,
    ) -> Option<Reason> {
        // `IsSpellWithScriptUnitTarget`: the slot is filled for the client and not checked.
        if spell
            .effect
            .iter()
            .zip(&spell.implicit_target_a)
            .any(|(&effect, &mode)| effect != 0 && mode == TARGET_UNIT_SCRIPT_NEAR_CASTER)
        {
            return None;
        }
        let ignore_restrictions =
            spell.attributes_ex3 & SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS != 0;
        if spell.attributes_ex & SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL != 0 && self.is_totem(target)
        {
            return Some(Reason::IMMUNE);
        }
        // Read before the selection retarget: a re-aimed cast is still upstream's
        // `m_caster == target` branch.
        let non_caster_target = !retargeted
            && target != caster
            && !spells::is_spell_with_caster_source_targets_only(spell);
        if non_caster_target {
            if !ignore_restrictions
                && spell.attributes & SPELL_ATTR_ALLOW_WHILE_MOUNTED == 0
                && spell.id != RITUAL_OF_SUMMONING_EFFECT
                && self.on_taxi_flight(target)
            {
                return Some(Reason::BAD_TARGETS);
            }
            if caster.is_player() {
                if self.tapped_by_someone_else(spell, caster, target) {
                    return Some(Reason::CANT_CAST_ON_TAPPED);
                }
                // "targeting players that are invisible to the caster": a player-controlled unit
                // the player cannot see takes no cast that is not positive toward it.
                let player_controlled =
                    target.is_player() || self.controlling_player(target) != target;
                if player_controlled && self.hidden_from(target, caster) {
                    let hostile = self.spell_attack_admits(caster, target, false);
                    let store = &self.sim.spell_store;
                    if !spells::is_positive_effect_mask_toward(
                        spell,
                        affected_mask,
                        &|id| store.get(id),
                        hostile,
                    ) {
                        return Some(Reason::BAD_TARGETS);
                    }
                }
            }
            // A strict-only arm. upstream: :4873
            if strict
                && spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0
                && !target.is_player()
                && !spells::is_area_of_effect_spell(spell)
            {
                return Some(Reason::BAD_TARGETS);
            }
        } else if (target == caster || retargeted)
            && spell.family_name == SPELLFAMILY_WARLOCK
            && spell.icon_id == FIRE_SHIELD_ICON
        {
            return Some(Reason::BAD_TARGETS);
        }
        // `!selfTargeting && (m_targetMask == TARGET_FLAG_SELF || m_trueCaster == target) &&
        // SPELL_ATTR_EX_EXCLUDE_CASTER`: a cast that names its own caster. (A zero mask names no
        // unit, so the block runs on it only for a selfTargeting cast, which the arm spares.)
        if !self_targeting
            && target == caster
            && spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0
        {
            return Some(Reason::BAD_TARGETS);
        }
        let flags = self.sim.map.get(target).map_or(0, Entity::unit_flags);
        if !self_targeting && !ignore_restrictions && flags & UNIT_FLAG_UNTARGETABLE != 0 {
            return Some(Reason::BAD_TARGETS);
        }
        if non_caster_target && !self.check_target_creature_type(target, spell) {
            return Some(if target.is_player() {
                Reason::TARGET_IS_PLAYER
            } else {
                Reason::BAD_TARGETS
            });
        }
        if !ignore_restrictions
            && affected_mask != 0
            && spells::is_positive_spell(spell)
            && aura_immune_to_spell(spell, self.sim.aura.book.of(target), true, &|id| {
                self.sim.spell_store.get(id)
            })
        {
            return Some(Reason::TARGET_AURASTATE);
        }
        if target != caster
            && spells::requires_facing_targets_back(spell)
            && !self.is_facing_targets_back(caster, target)
        {
            return Some(Reason::NOT_BEHIND);
        }
        if target != caster
            && spell.attributes == super::cast_state::FACING_FRONT_ATTRIBUTES
            && !self.is_facing_targets_front(caster, target)
        {
            return Some(Reason::NOT_INFRONT);
        }
        if non_caster_target
            && spell.attributes_ex & spells::SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS != 0
            && self.sim.unit_in_combat(target.raw())
        {
            return Some(Reason::TARGET_AFFECTING_COMBAT);
        }
        if self
            .sim
            .aura
            .book
            .has_kind(target, auras::AURA_SPIRIT_OF_REDEMPTION)
            && spell.attributes_ex3 & SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD == 0
        {
            return Some(Reason::BAD_TARGETS);
        }
        let unit_caster = caster.is_unit().then_some(caster);
        if !self_targeting
            && self.aura_bounced(caster, unit_caster, spell, target, affected_mask, None)
        {
            return Some(Reason::AURA_BOUNCED);
        }
        // "Don't report triggered spells".
        if self.nothing_to_dispel(spell, target) {
            return Some(Reason::DONT_REPORT);
        }
        if spell.max_target_level != 0
            && u32::from(self.sim.unit_level(target)) > spell.max_target_level
        {
            return Some(Reason::HIGHLEVEL);
        }
        None
    }

    /// `Spell::CheckCast`'s player arm for a cast at its caster whose block names no unit
    /// (`m_targetMask == TARGET_FLAG_SELF`) of a spell whose effect 1 is `TARGET_UNIT_ENEMY`: "if
    /// 0 spell effect empty - client not send target data (need use selection)". The cast is
    /// re-aimed at the player's selection (`setUnitTarget`, so the block names it from now on);
    /// with no unit selected it is `SPELL_FAILED_BAD_TARGETS`. `None` when the arm does not apply.
    /// The caller runs it only where upstream reaches it: inside the target block (no
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER` fill-in), for a selfTargeting cast at its own caster.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4876-4891)
    pub(super) fn selection_retarget(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
    ) -> Option<Result<ObjectGuid, Reason>> {
        if !matches!(self.sim.map.get(caster), Some(Entity::Player(_)))
            || spell.implicit_target_a.get(1) != Some(&spells::TARGET_UNIT_ENEMY)
        {
            return None;
        }
        // `GetMap()->GetUnit(GetSelectionGuid())`: a player or creature on this map.
        let selection = self.sim.selections.get(&caster).copied().filter(|&unit| {
            matches!(
                self.sim.map.get(unit),
                Some(Entity::Player(_) | Entity::Creature(_))
            )
        });
        Some(selection.ok_or(Reason::BAD_TARGETS))
    }

    /// `Unit::IsInGroup(other, party)`: a unit is in group with itself; otherwise both must be
    /// player-controlled and their controlling players share a group — and, for `party`, a
    /// subgroup.
    /// upstream: classic/src/game/Entities/Relations.cpp `Unit::IsInGroup` (:714-739)
    pub(super) fn unit_in_group(&self, unit: ObjectGuid, other: ObjectGuid, party: bool) -> bool {
        if unit == other {
            return true;
        }
        let this_player = self.controlling_player(unit);
        let other_player = self.controlling_player(other);
        if !this_player.is_player() || !other_player.is_player() {
            return false;
        }
        this_player == other_player
            || if party {
                self.in_same_party(this_player, other_player)
            } else {
                self.in_same_group(this_player, other_player)
            }
    }
}
