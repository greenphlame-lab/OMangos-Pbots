//! The per-aura proc gate every data-driven proc lane shares: `Unit::IsTriggeredAtSpellProcEvent`
//! plus the cooldown bookkeeping `Unit::ProcDamageAndSpellFor` and `Unit::TriggerProccedSpell` do
//! around it.
//!
//! One gate, in upstream's order: the event flags, the `spell_proc_event` row's school / family /
//! outcome requirements, the kill-honor test, the self-proc guard, the equipment requirement, the
//! chance (flat, custom, or procs-per-minute on the UNHASTED attack time of the hand that struck,
//! then the holder's `SPELLMOD_CHANCE_OF_SUCCESS`), and the per-effect `Aura::CanProcFrom` test,
//! and only then the roll. The proc lanes (`PROC_TRIGGER_SPELL`/`_DAMAGE`, the haste and resistance
//! charge auras, and the plain charge-only auras) differ only in what they do once it passes.
//!
//! The procs-from-procs gate (`m_IsTriggeredSpell`) stays with each lane, which already knows
//! whether it runs inside a cascade.

use rand::Rng as _;
use shared::ObjectGuid;
use tokio::time::{Duration, Instant};

use super::{Entity, MapState, WeaponAttackType, weapon_attack_type, weapon_skill};
use crate::{entities, spells};

/// Every `PROC_FLAG_TAKE_*` bit: an event carrying any of them is the VICTIM side of
/// `ProcDamageAndSpell` (`ProcExecutionData::isVictim`).
/// upstream: classic/src/game/Spells/SpellMgr.h `ProcFlags`
const TAKE_SIDE_FLAGS: u32 = spells::PROC_FLAG_TAKE_MELEE_SWING
    | spells::PROC_FLAG_TAKE_MELEE_ABILITY
    | spells::PROC_FLAG_TAKE_RANGED_ATTACK
    | spells::PROC_FLAG_TAKE_RANGED_ABILITY
    | spells::PROC_FLAG_TAKE_HELPFUL_ABILITY
    | spells::PROC_FLAG_TAKE_HARMFUL_ABILITY
    | spells::PROC_FLAG_TAKE_HELPFUL_SPELL
    | spells::PROC_FLAG_TAKE_HARMFUL_SPELL
    | spells::PROC_FLAG_TAKE_HARMFUL_PERIODIC
    | spells::PROC_FLAG_TAKE_ANY_DAMAGE;

/// `SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE` (bit 0): a failed roll — or a failed handler — still
/// spends one of the aura's charges.
/// upstream: classic/src/game/Spells/SpellDefines.h (:30)
const SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE: u32 = 0x0000_0001;
/// `SPELL_ATTR_ALLOW_WHILE_SITTING` (bit 27): the aura may proc while its holder sits.
/// upstream: classic/src/game/Spells/SpellDefines.h (:57)
const SPELL_ATTR_ALLOW_WHILE_SITTING: u32 = 0x0800_0000;
/// `SPELL_ATTR_EX3_ONLY_PROC_OUTDOORS` (bit 21): Nature's Grasp roots no attacker indoors.
/// upstream: classic/src/game/Spells/SpellDefines.h (:159)
const SPELL_ATTR_EX3_ONLY_PROC_OUTDOORS: u32 = 0x0020_0000;
/// `SPELL_ATTR_EX3_ONLY_PROC_ON_CASTER` (bit 27): only the caster's own holder procs.
/// upstream: classic/src/game/Spells/SpellDefines.h (:165)
const SPELL_ATTR_EX3_ONLY_PROC_ON_CASTER: u32 = 0x0800_0000;

/// The periodic half of `IsSpellProcEventCanTriggeredBy`: a periodic tick (`mask` holding a
/// `*_HARMFUL_PERIODIC` bit the aura's `event_flags` share) procs a HoT-tagged event
/// (`PROC_EX_INTERNAL_HOT`) only on an aura carrying a HELPFUL spell/ability flag of that side —
/// on the DEAL side a periodic-only aura is instead admitted when the healing spell has a family —
/// and a damage tick only on a periodic-only aura or one carrying a HARMFUL spell/ability flag.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::IsSpellProcEventCanTriggeredBy`
/// (:856-891)
const fn periodic_proc_allowed(
    event_flags: u32,
    mask: u32,
    proc_ex: u32,
    trigger_family: u32,
) -> bool {
    let hot = proc_ex & spells::PROC_EX_INTERNAL_HOT != 0;
    let deal = spells::PROC_FLAG_DEAL_HARMFUL_PERIODIC;
    if mask & deal != 0 && event_flags & deal != 0 {
        if hot {
            if event_flags == deal {
                // "no aura with only PROC_FLAG_DONE_PERIODIC and spellFamilyName == 0 can proc
                // from a HOT" — the family read is the proccing spell's.
                if trigger_family == 0 {
                    return false;
                }
            } else if event_flags
                & (spells::PROC_FLAG_DEAL_HELPFUL_SPELL | spells::PROC_FLAG_DEAL_HELPFUL_ABILITY)
                == 0
            {
                return false;
            }
        } else if event_flags != deal
            && event_flags
                & (spells::PROC_FLAG_DEAL_HARMFUL_SPELL | spells::PROC_FLAG_DEAL_HARMFUL_ABILITY)
                == 0
        {
            return false;
        }
    }
    let take = spells::PROC_FLAG_TAKE_HARMFUL_PERIODIC;
    if mask & take != 0 && event_flags & take != 0 {
        if hot {
            if event_flags == take
                || event_flags
                    & (spells::PROC_FLAG_TAKE_HELPFUL_SPELL
                        | spells::PROC_FLAG_TAKE_HELPFUL_ABILITY)
                    == 0
            {
                return false;
            }
        } else if event_flags != take
            && event_flags
                & (spells::PROC_FLAG_TAKE_HARMFUL_SPELL | spells::PROC_FLAG_TAKE_HARMFUL_ABILITY)
                == 0
        {
            return false;
        }
    }
    true
}

/// `Unit::IsSitState`: sitting on the ground or on any of the four chair heights.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsSitState` (:10155-10162)
const fn is_sit_state(stand_state: u8) -> bool {
    // `UNIT_STAND_STATE_SIT` (1), `_SIT_CHAIR` (2) and `_SIT_LOW/MEDIUM/HIGH_CHAIR` (4-6).
    // upstream: classic/src/game/Entities/Unit.h `UnitStandStateType`
    matches!(stand_state, 1 | 2 | 4 | 5 | 6)
}

/// `ITEM_CLASS_WEAPON`. upstream: classic/src/game/Server/DBCEnums.h / ItemPrototype.h.
const ITEM_CLASS_WEAPON: i32 = 2;
/// `ITEM_CLASS_ARMOR`. upstream: ItemPrototype.h.
const ITEM_CLASS_ARMOR: i32 = 4;

/// Whether an aura of `kind` has its proc owned by a path other than the charge-only walk: the
/// dummy (4) and trigger (42/43) lanes, the spellmod ledger (107/108), the reflect roll (28/74),
/// and the remove-by-damage-chance break (7/26/60). Everything else — `HandleNULLProc`,
/// `HandleCantTrigger` and the small per-kind handlers (invisibility, casting-speed-not-stack,
/// school power cost, spell magnet, override-class-script among them) — is the charge-only walk's.
///
/// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `AuraProcHandler` (:31-226)
pub(super) const fn proc_owned_elsewhere(kind: u32) -> bool {
    matches!(kind, 4 | 7 | 26 | 28 | 42 | 43 | 60 | 74 | 107 | 108)
}

/// One proc event as the gate sees it: the side's flag mask, the outcome, the spell that caused it
/// (`0` for a white swing) and the amount it dealt or healed.
#[derive(Clone, Copy, Debug)]
pub(super) struct ProcEvent {
    /// The `PROC_FLAG_*` bits this side of the event raises.
    pub(super) mask: u32,
    /// The `PROC_EX_*` outcome bits.
    pub(super) proc_ex: u32,
    /// The triggering spell, `0` for a swing.
    pub(super) trigger_spell: u32,
    /// The damage or healing dealt (`ProcExecutionData::damage`).
    pub(super) damage: u32,
}

impl ProcEvent {
    /// `ProcExecutionData::isVictim`: whether this side of the event is the one being struck.
    pub(super) const fn is_victim(&self) -> bool {
        self.mask & TAKE_SIDE_FLAGS != 0
    }
}

/// `Unit::SpellProcEventTriggerCheck`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProcCheck {
    /// `SPELL_PROC_TRIGGER_FAILED` — a requirement refused the event.
    Failed,
    /// `SPELL_PROC_TRIGGER_ROLL_FAILED` — every requirement passed but the chance roll did not.
    RollFailed,
    /// `SPELL_PROC_TRIGGER_OK`, with the effect slots whose `canProc` survived (bit `i` = effect
    /// `i`) — the slots the handler then runs for.
    Ok(u8),
}

impl MapState {
    /// The weapon attack type of one proc event — `ProcSystemArguments::attType`: a spell's own
    /// `GetWeaponAttackType`, and for a white swing the hand the event names (the off-hand swing
    /// bit, or a ranged auto attack).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (`m_attackType =
    /// GetWeaponAttackType(m_spellInfo)`) + classic/src/game/Entities/Unit.cpp
    /// `Unit::AttackerStateUpdate` (the swing's own `attType`)
    pub(super) fn proc_event_attack_type(&self, event: &ProcEvent) -> WeaponAttackType {
        if let Some(spell) = self.sim.spell_store.get(event.trigger_spell) {
            return weapon_attack_type(spell);
        }
        if event.mask & spells::PROC_FLAG_OFF_HAND_WEAPON_SWING != 0 {
            WeaponAttackType::Off
        } else if event.mask
            & (spells::PROC_FLAG_DEAL_RANGED_ATTACK | spells::PROC_FLAG_TAKE_RANGED_ATTACK)
            != 0
        {
            WeaponAttackType::Ranged
        } else {
            WeaponAttackType::Base
        }
    }

    /// `Unit::GetAttackTime(attType)`: the base attack time of one hand with every haste and slow
    /// divided back out, i.e. the weapon's own delay (or the form, unarmed or creature base time).
    /// This is what the procs-per-minute chance scales by, so haste raises a PPM proc's procs per
    /// minute rather than lowering its chance per hit.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `Unit::GetAttackTime` (:1353 —
    /// `UNIT_FIELD_BASEATTACKTIME / m_modAttackSpeedPct`) over
    /// classic/src/game/Entities/Unit.cpp `Unit::ApplyAttackTimePercentMod` (:10474-10491)
    pub(super) fn unhasted_attack_time_ms(&self, unit: ObjectGuid, att: WeaponAttackType) -> u64 {
        match att {
            WeaponAttackType::Ranged => self.base_ranged_attack_time_ms(unit),
            WeaponAttackType::Base => self.base_melee_attack_time_ms(unit, false),
            WeaponAttackType::Off => self.base_melee_attack_time_ms(unit, true),
        }
    }

    /// Whether the holder's equipment lets `template` proc on an attacker-side event of `att`:
    /// a weapon-class aura needs a usable, unbroken weapon of a listed subclass in the striking
    /// hand's slot, an armor-class aura a listed shield in the off hand. Victim-side events,
    /// non-player holders and `NO_PROC_EQUIP_REQUIREMENT` auras skip the test.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp
    /// `Unit::IsTriggeredAtSpellProcEvent` (:547-580)
    fn proc_equipment_allows(
        &self,
        holder: ObjectGuid,
        template: &spells::SpellTemplate,
        att: WeaponAttackType,
    ) -> bool {
        if template.attributes_ex3 & spells::SPELL_ATTR_EX3_NO_PROC_EQUIP_REQUIREMENT != 0 {
            return true;
        }
        let Some(Entity::Player(player)) = self.sim.map.get(holder) else {
            return true;
        };
        let fits = |item: Option<&entities::OwnedItem>, class: i32| {
            item.is_some_and(|item| {
                let broken = item.max_durability > 0 && item.durability == 0;
                !broken
                    && i32::from(item.item_class) == class
                    && 1_u32
                        .checked_shl(u32::from(item.item_subclass))
                        .is_some_and(|bit| bit & template.equipped_item_subclass_mask != 0)
            })
        };
        match template.equipped_item_class {
            ITEM_CLASS_WEAPON => {
                // `CanUseEquippedWeapon(attType)`: a no-weapon shapeshift blocks every slot, a
                // disarm only the main hand.
                let form = player.shapeshift_form;
                if weapon_skill::form_overrides_attack_speed(form)
                    || (att == WeaponAttackType::Base && self.sim.aura.is_disarmed(holder))
                {
                    return false;
                }
                let item = match att {
                    WeaponAttackType::Base => player.main_hand(),
                    WeaponAttackType::Off => player.off_hand(),
                    WeaponAttackType::Ranged => player.ranged_weapon(),
                };
                fits(item, ITEM_CLASS_WEAPON)
            }
            ITEM_CLASS_ARMOR => fits(player.off_hand(), ITEM_CLASS_ARMOR),
            _ => true,
        }
    }

    /// `Unit::IsTriggeredAtSpellProcEvent` for the holder's aura `aura_spell`, considering the
    /// effect slots in `effects` (bit `i` = effect `i`) for the per-effect `CanProcFrom` test.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp
    /// `Unit::IsTriggeredAtSpellProcEvent` (:512-694) over classic/src/game/Spells/SpellMgr.cpp
    /// `SpellMgr::IsSpellProcEventCanTriggeredBy` (:843-934)
    #[expect(
        clippy::too_many_lines,
        reason = "upstream's gate order, one requirement per block"
    )]
    pub(super) fn proc_trigger_check(
        &self,
        holder: ObjectGuid,
        other: ObjectGuid,
        aura_spell: u32,
        charged: bool,
        effects: u8,
        event: &ProcEvent,
    ) -> ProcCheck {
        let Some(template) = self.sim.spell_store.get(aura_spell) else {
            return ProcCheck::Failed;
        };
        let row = self.sim.spell_store.proc_event(aura_spell).copied();
        let event_flags = match row {
            Some(row) if row.proc_flags != 0 => row.proc_flags,
            _ => template.proc_flags,
        };
        if event_flags == 0 || event_flags & event.mask == 0 {
            return ProcCheck::Failed;
        }
        let trigger = self.sim.spell_store.get(event.trigger_spell);
        // "Always trigger for this": a heartbeat, kill or trap-activation aura skips the row's
        // school, family and outcome tests — they all describe a hit, and a heartbeat, a kill or a
        // sprung trap carries none.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::IsSpellProcEventCanTriggeredBy`
        // (:852-854, `PROC_FLAG_HEARTBEAT | PROC_FLAG_KILL | PROC_FLAG_ON_TRAP_ACTIVATION`)
        let always = event_flags
            & (spells::PROC_FLAG_HEARTBEAT
                | spells::PROC_FLAG_KILL
                | spells::PROC_FLAG_ON_TRAP_ACTIVATION)
            != 0;
        // A trap's activation reaching an aura keyed on it (Entrapment).
        let trap_activation = event_flags & event.mask & spells::PROC_FLAG_ON_TRAP_ACTIVATION != 0;
        if !always
            && !periodic_proc_allowed(
                event_flags,
                event.mask,
                event.proc_ex,
                trigger.map_or(0, |trigger| trigger.family_name),
            )
        {
            return ProcCheck::Failed;
        }
        if !always {
            if let Some(row) = row {
                let school_ok = |mask: u32| row.school_mask == 0 || row.school_mask & mask != 0;
                match trigger {
                    None => {
                        if !school_ok(0x01) {
                            return ProcCheck::Failed;
                        }
                    }
                    Some(trigger) => {
                        if !school_ok(1_u32 << trigger.school)
                            || (row.spell_family_name != 0
                                && row.spell_family_name != trigger.family_name)
                        {
                            return ProcCheck::Failed;
                        }
                    }
                }
            }
            let event_ex = row.map_or(0, |row| row.proc_ex);
            if !spells::proc_event_can_trigger_outcome(event_ex, event.proc_ex) {
                return ProcCheck::Failed;
            }
        }
        if event_flags & spells::PROC_FLAG_KILL != 0
            && holder.is_player()
            && !self.is_honor_or_xp_target(holder, other)
        {
            return ProcCheck::Failed;
        }
        // "Aura added by spell can't trigger from self", except a periodic-taken aura.
        if event.trigger_spell != 0
            && event.trigger_spell == aura_spell
            && event_flags & spells::PROC_FLAG_TAKE_HARMFUL_PERIODIC == 0
        {
            return ProcCheck::Failed;
        }
        let is_victim = event.is_victim();
        let att = self.proc_event_attack_type(event);
        if !is_victim && !self.proc_equipment_allows(holder, template, att) {
            return ProcCheck::Failed;
        }
        // `SPELL_ATTR_EX3_ONLY_PROC_OUTDOORS` is answered by the `&mut` callers (the indoor query
        // needs the nav map), ahead of this gate — see [`Self::proc_indoors_refused`].
        if template.attributes_ex3 & SPELL_ATTR_EX3_ONLY_PROC_ON_CASTER != 0
            && !self
                .sim
                .aura
                .book
                .of(holder)
                .iter()
                .any(|aura| aura.spell == aura_spell && aura.caster == holder)
        {
            return ProcCheck::Failed;
        }
        let sitting = match self.sim.map.get(holder) {
            Some(Entity::Player(player)) => is_sit_state(player.stand_state),
            Some(Entity::Creature(creature)) => is_sit_state(creature.stand_state),
            _ => false,
        };
        if sitting && template.attributes & SPELL_ATTR_ALLOW_WHILE_SITTING == 0 {
            return ProcCheck::Failed;
        }
        let mut chance = f32::from(u16::try_from(template.proc_chance).unwrap_or(u16::MAX));
        if let Some(row) = row
            && row.custom_chance != 0.0
        {
            chance = row.custom_chance;
        }
        if !is_victim
            && let Some(row) = row
            && row.ppm_rate != 0.0
        {
            let speed =
                u32::try_from(self.unhasted_attack_time_ms(holder, att)).unwrap_or(u32::MAX);
            chance = spells::ppm_proc_chance(speed, row.ppm_rate);
        }
        chance = self.modded_chance_of_success(holder, template, chance);
        // A trap's activation is the event itself, whatever the trap spell did to its victim: the
        // stun, the burn's first application and the ice field deal no damage, and `CanProcFrom`'s
        // "only for active (damage/healing present) and hit/crit" test would refuse Entrapment on
        // every one of them. UPSTREAM_BUGS.md (Entrapment never procs off a sprung trap)
        let can_proc = if trap_activation {
            (0..template.apply_aura.len())
                .filter(|&index| {
                    effects & (1_u8 << index) != 0
                        && template.apply_aura.get(index).copied().unwrap_or(0) != 0
                })
                .fold(0_u8, |mask, index| mask | (1_u8 << index))
        } else {
            self.can_proc_effects(aura_spell, template, row, charged, effects, event)
        };
        if can_proc == 0 {
            return ProcCheck::Failed;
        }
        if rand::rng().random_range(0.0..100.0) < chance {
            ProcCheck::Ok(can_proc)
        } else {
            ProcCheck::RollFailed
        }
    }

    /// The per-effect `canProc` mask of `IsTriggeredAtSpellProcEvent`: of the considered slots
    /// (`effects`) that carry an aura effect, those that may proc off this event. An event with no
    /// spell keeps them all; a spell event runs each slot through the row's per-effect family mask
    /// (with its cast-end rule) or, without one, through `Aura::CanProcFrom`.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp
    /// `Unit::IsTriggeredAtSpellProcEvent` (:633-674)
    fn can_proc_effects(
        &self,
        aura_spell: u32,
        template: &spells::SpellTemplate,
        row: Option<spells::SpellProcEvent>,
        charged: bool,
        effects: u8,
        event: &ProcEvent,
    ) -> u8 {
        let present = (0..template.apply_aura.len()).filter(|&index| {
            effects & (1_u8 << index) != 0
                && template.apply_aura.get(index).copied().unwrap_or(0) != 0
        });
        let Some(trigger) = self.sim.spell_store.get(event.trigger_spell) else {
            return present.fold(0_u8, |mask, index| mask | (1_u8 << index));
        };
        let damaging = event.damage != 0;
        present
            .filter(|&index| {
                let class_mask = self.sim.spell_store.affect_mask(aura_spell, index);
                let cast_end_modifier =
                    spells::is_cast_end_proc_modifier_aura(template, index, trigger);
                match row {
                    Some(row) => {
                        let family_mask = row.spell_family_mask.get(index).copied().unwrap_or(0);
                        if family_mask != 0 {
                            if trigger.family_flags & family_mask == 0 {
                                return false;
                            }
                            if cast_end_modifier {
                                !(charged
                                    && event.proc_ex != spells::PROC_EX_CAST_END
                                    && row.proc_ex == 0)
                            } else {
                                !(row.proc_ex == 0 && event.proc_ex == spells::PROC_EX_CAST_END)
                            }
                        } else {
                            spells::aura_can_proc_from(
                                class_mask,
                                cast_end_modifier,
                                charged,
                                trigger.family_flags,
                                row.proc_ex,
                                event.proc_ex,
                                damaging,
                                row.school_mask == 0,
                            )
                        }
                    }
                    None => spells::aura_can_proc_from(
                        class_mask,
                        cast_end_modifier,
                        charged,
                        trigger.family_flags,
                        0,
                        event.proc_ex,
                        damaging,
                        true,
                    ),
                }
            })
            .fold(0_u8, |mask, index| mask | (1_u8 << index))
    }

    /// [`Self::proc_trigger_check`] plus the roll-failure half of the walk's bookkeeping: a failed
    /// roll arms the `spell_proc_event` cooldown of a `PROC_COOLDOWN_ON_FAILURE` aura, so the
    /// remaining targets of the same cast are refused.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcDamageAndSpellFor`
    /// (:429-436)
    pub(super) fn checked_proc(
        &mut self,
        holder: ObjectGuid,
        other: ObjectGuid,
        aura_spell: u32,
        effects: u8,
        event: &ProcEvent,
        now: Instant,
    ) -> ProcCheck {
        let charged = self
            .sim
            .aura
            .book
            .of(holder)
            .iter()
            .any(|aura| aura.spell == aura_spell && aura.charges > 0);
        if self.proc_indoors_refused(holder, aura_spell) {
            return ProcCheck::Failed;
        }
        let check = self.proc_trigger_check(holder, other, aura_spell, charged, effects, event);
        if check == ProcCheck::RollFailed {
            if self.proc_cooldown_on_failure(aura_spell) {
                self.arm_proc_cooldown(holder, aura_spell, now);
            }
            self.burn_charge_on_failed_roll(holder, aura_spell);
        }
        check
    }

    /// `SPELL_ATTR_EX3_ONLY_PROC_OUTDOORS` against the holder's spot: refused when the holder
    /// stands inside an indoor WMO group. Fail-open without nav data, like the mount strip.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp
    /// `Unit::IsTriggeredAtSpellProcEvent` (:582-583, `!GetTerrain()->IsOutdoors(...)`)
    pub(super) fn proc_indoors_refused(&mut self, holder: ObjectGuid, aura_spell: u32) -> bool {
        let outdoors_only = self
            .sim
            .spell_store
            .get(aura_spell)
            .is_some_and(|template| {
                template.attributes_ex3 & SPELL_ATTR_EX3_ONLY_PROC_OUTDOORS != 0
            });
        if !outdoors_only {
            return false;
        }
        let Some(pos) = self.sim.map.get(holder).map(Entity::position) else {
            return false;
        };
        self.nav
            .as_mut()
            .and_then(|nav| nav.is_indoors((pos.x, pos.y, pos.z)))
            .unwrap_or(false)
    }

    /// The `holdersForDeletion` half of the walk: a `PROC_FAILURE_BURNS_CHARGE` aura whose roll
    /// failed spends a charge anyway, the holder fading with its last.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcDamageAndSpellFor`
    /// (:425-427, :444-446)
    fn burn_charge_on_failed_roll(&mut self, holder: ObjectGuid, aura_spell: u32) {
        let burns = self
            .sim
            .spell_store
            .get(aura_spell)
            .is_some_and(|template| {
                template.attributes & SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE != 0
            });
        if burns && self.sim.aura.book.consume_charge(holder, aura_spell) {
            super::aura_state::remove_aura(self, holder, aura_spell);
        }
    }

    /// Whether `aura_spell` carries `SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE`.
    pub(super) fn proc_cooldown_on_failure(&self, aura_spell: u32) -> bool {
        self.sim.spell_store.get(aura_spell).is_some_and(|t| {
            t.attributes_ex2 & spells::SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE != 0
        })
    }

    /// `SpellAuraHolder::SetProcCooldown` with the aura's `spell_proc_event` cooldown (a row with
    /// no cooldown arms nothing).
    pub(super) fn arm_proc_cooldown(&mut self, holder: ObjectGuid, aura_spell: u32, now: Instant) {
        let cooldown = self
            .sim
            .spell_store
            .proc_event(aura_spell)
            .map_or(0, |row| row.cooldown);
        if cooldown > 0 {
            self.sim.cooldown_state.proc.insert(
                (holder, aura_spell),
                now + Duration::from_millis(u64::from(cooldown)),
            );
        }
    }

    /// The walk's tail for one aura whose handlers have run: the cooldown is armed when the proc
    /// succeeded (or the aura arms it on failure too) and a handler took part, and a charged aura
    /// spends one charge on a full success, the holder fading with its last.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcDamageAndSpellFor`
    /// (:500-510)
    pub(super) fn finish_aura_proc(
        &mut self,
        holder: ObjectGuid,
        aura_spell: u32,
        success: bool,
        any_aura_proc: bool,
        now: Instant,
    ) {
        if !any_aura_proc {
            return;
        }
        if success || self.proc_cooldown_on_failure(aura_spell) {
            self.arm_proc_cooldown(holder, aura_spell, now);
        }
        // "drain soul vanilla — third effect fails when not have talent but charge should drop".
        let burns = self
            .sim
            .spell_store
            .get(aura_spell)
            .is_some_and(|template| {
                template.attributes & SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE != 0
            });
        if (success || burns) && self.sim.aura.book.consume_charge(holder, aura_spell) {
            super::aura_state::remove_aura(self, holder, aura_spell);
        }
    }

    /// The gate plus its cooldown bookkeeping, for one aura of one proc lane. Answers whether the
    /// lane should run the aura's proc.
    ///
    /// * A failed roll arms the `spell_proc_event` cooldown when the aura carries
    ///   `PROC_COOLDOWN_ON_FAILURE`, so the remaining targets of the same cast are refused.
    /// * `checks_ready` is set by the lanes whose handler goes through `TriggerProccedSpell` /
    ///   `HandleProcTriggerDamageAuraProc`: an aura still inside its cooldown FAILS there (no
    ///   charge), and the cooldown is re-armed only for a `PROC_COOLDOWN_ON_FAILURE` aura. The
    ///   charge-only handlers never consult the cooldown.
    /// * A proc that goes ahead arms the cooldown.
    ///
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcDamageAndSpellFor`
    /// (:429-436, :500-501) + `Unit::TriggerProccedSpell` (:707)
    // The argument list is the proc event plus the lane's own two facts.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn pass_proc_gate(
        &mut self,
        holder: ObjectGuid,
        other: ObjectGuid,
        aura_spell: u32,
        charged: bool,
        effects: u8,
        event: &ProcEvent,
        checks_ready: bool,
        now: Instant,
    ) -> bool {
        if self.proc_indoors_refused(holder, aura_spell) {
            return false;
        }
        let check = self.proc_trigger_check(holder, other, aura_spell, charged, effects, event);
        let on_failure = self.proc_cooldown_on_failure(aura_spell);
        match check {
            ProcCheck::Failed => false,
            ProcCheck::RollFailed => {
                if on_failure {
                    self.arm_proc_cooldown(holder, aura_spell, now);
                }
                self.burn_charge_on_failed_roll(holder, aura_spell);
                false
            }
            ProcCheck::Ok(_) => {
                let cooling = self
                    .sim
                    .cooldown_state
                    .proc
                    .get(&(holder, aura_spell))
                    .is_some_and(|&ready| now < ready);
                if checks_ready && cooling {
                    if on_failure {
                        self.arm_proc_cooldown(holder, aura_spell, now);
                    }
                    return false;
                }
                self.arm_proc_cooldown(holder, aura_spell, now);
                true
            }
        }
    }
}
